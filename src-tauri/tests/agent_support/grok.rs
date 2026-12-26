use super::helpers::{
    copet_test_binary, decoded_hook_command, manager_with_fake_agents, normalize_stdout,
    platform_helper_rel_path, read_json, shell_command, with_cleared_grok_home,
    with_empty_grok_home, with_grok_home,
};
use copet_lib::agents::AgentManager;
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    process::Stdio,
    sync::mpsc,
    time::{Duration, Instant},
};

const EVENTS: &[(&str, Option<&str>, u64)] = &[
    ("UserPromptSubmit", None, 3),
    ("PreToolUse", None, 3),
    ("PostToolUse", None, 3),
    ("PostToolUseFailure", None, 3),
    (
        "Notification",
        Some("permission_prompt|elicitation_dialog"),
        3,
    ),
    ("Stop", None, 3),
    ("StopFailure", None, 3),
    ("StopCancelled", None, 3),
    ("SessionEnd", None, 2),
];

#[test]
fn grok_install_writes_dedicated_hooks_file_without_unsupported_async_field() {
    with_cleared_grok_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let manager = manager_with_fake_agents(&root, &home);

        let result = manager.install("grok").unwrap();
        let hooks = read_json(home.join(".grok/hooks/copet.json"));

        assert!(result.adapter.installed);
        assert!(result.adapter.healthy);
        assert_eq!(result.adapter.id, "grok");
        assert_eq!(result.adapter.display_name, "Grok Build");

        for (event, expected_matcher, expected_timeout) in EVENTS {
            let group = &hooks["hooks"][event][0];
            assert_eq!(
                group.get("matcher").and_then(|v| v.as_str()),
                *expected_matcher
            );
            let handler = &group["hooks"][0];
            assert_eq!(handler["type"], "command");
            assert_eq!(handler["timeout"], *expected_timeout);
            assert_eq!(handler["failClosed"], false);
            assert!(
                handler.get("async").is_none(),
                "Grok Build rejects `async` in hooks JSON: {handler}"
            );
            assert!(
                handler.get("statusMessage").is_none(),
                "Grok Build hooks should not set statusMessage: {handler}"
            );
            assert!(decoded_hook_command(handler["command"].as_str().unwrap())
                .contains(&format!(" grok {event}")));
        }
    });
}

#[test]
fn grok_home_overrides_default_user_hook_path() {
    with_grok_home(|grok_home| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let manager = manager_with_fake_agents(&root, &home);

        manager.install("grok").unwrap();

        assert!(grok_home.join("hooks/copet.json").exists());
        assert!(!home.join(".grok/hooks/copet.json").exists());
    });
}

#[test]
fn empty_grok_home_falls_back_to_default_user_hook_path() {
    with_empty_grok_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let manager = manager_with_fake_agents(&root, &home);

        manager.install("grok").unwrap();

        assert!(home.join(".grok/hooks/copet.json").exists());
    });
}

#[test]
fn grok_finds_cli_in_default_dot_grok_bin_directory() {
    with_cleared_grok_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let grok_bin = home.join(".grok/bin");
        fs::create_dir_all(&grok_bin).unwrap();
        let grok = grok_bin.join("grok");
        fs::write(&grok, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&grok).unwrap().permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&grok, permissions).unwrap();
        }
        let manager = AgentManager::new_with_executable_search_paths(&root, &home, Vec::new())
            .with_hook_binary(copet_test_binary());

        let result = manager.install("grok").unwrap();

        assert!(result.adapter.installed);
        assert!(result.adapter.healthy);
        assert!(home.join(".grok/hooks/copet.json").exists());
    });
}

#[test]
fn grok_detects_desktop_app_bundle_without_cli_on_path() {
    with_cleared_grok_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let apps = temp.path().join("Apps");
        fs::create_dir_all(apps.join("Grok Build.app")).unwrap();
        let manager =
            AgentManager::new_with_exact_executable_search_paths(&root, &home, Vec::new())
                .with_app_search_roots(vec![apps])
                .with_hook_binary(copet_test_binary());

        let result = manager.install("grok").unwrap();

        assert!(result.adapter.installed);
        assert!(result.adapter.healthy);
    });
}

#[test]
fn grok_uninstall_removes_only_copet_hook_file_and_metadata() {
    with_cleared_grok_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let manager = manager_with_fake_agents(&root, &home);
        let hooks_dir = home.join(".grok/hooks");
        let user_hook = hooks_dir.join("custom.json");

        manager.install("grok").unwrap();
        fs::write(&user_hook, r#"{"hooks":{}}"#).unwrap();

        let result = manager.uninstall("grok").unwrap();

        assert!(!result.adapter.installed);
        assert!(!hooks_dir.join("copet.json").exists());
        assert!(user_hook.exists());
        assert!(!root.join("adapters/grok.json").exists());
    });
}

#[test]
fn grok_pre_tool_use_allows_tool_when_shim_is_missing() {
    with_cleared_grok_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let manager = manager_with_fake_agents(&root, &home);

        manager.install("grok").unwrap();
        fs::remove_file(root.join(platform_helper_rel_path())).unwrap();

        let hooks = read_json(home.join(".grok/hooks/copet.json"));
        let command = hooks["hooks"]["PreToolUse"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        let output = shell_command(command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap()
            .wait_with_output()
            .unwrap();

        assert!(output.status.success());
        assert_eq!(
            normalize_stdout(&output.stdout),
            "{\"decision\":\"allow\"}\n"
        );
    });
}

#[test]
fn grok_end_to_end_shim_posts_runtime_events_and_outputs_allow() {
    with_cleared_grok_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let runtime = temp.path().join("runtime");
        let manager = manager_with_fake_agents(&root, &home);

        manager.install("grok").unwrap();

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!(
            "http://127.0.0.1:{}/v1/events",
            listener.local_addr().unwrap().port()
        );
        fs::create_dir_all(&runtime).unwrap();
        fs::write(runtime.join("event-endpoint"), &endpoint).unwrap();
        fs::write(runtime.join("event-token"), "secret").unwrap();

        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                match listener.accept() {
                    Ok((mut stream, _addr)) => {
                        stream.set_nonblocking(false).unwrap();
                        stream
                            .set_read_timeout(Some(Duration::from_secs(2)))
                            .unwrap();
                        let mut buffer = [0_u8; 4096];
                        let size = stream.read(&mut buffer).unwrap();
                        let request = String::from_utf8_lossy(&buffer[..size]).to_string();
                        let _ = stream
                            .write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 2\r\n\r\n{}");
                        sender.send(Some(request)).unwrap();
                        return;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        if Instant::now() >= deadline {
                            sender.send(None).unwrap();
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => {
                        sender.send(None).unwrap();
                        return;
                    }
                }
            }
        });

        let hooks = read_json(home.join(".grok/hooks/copet.json"));
        let command = hooks["hooks"]["PreToolUse"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        let mut child = shell_command(command)
            .env("COPET_RUNTIME_DIR", &runtime)
            .env("GROK_SESSION_ID", "grok-sess-42")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();

        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(
                br#"{"toolName":"run_terminal_cmd","toolInput":{"command":"cargo test --workspace"}}"#,
            )
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        assert_eq!(
            normalize_stdout(&output.stdout),
            "{\"decision\":\"allow\"}\n"
        );

        let request = receiver
            .recv_timeout(Duration::from_secs(4))
            .unwrap()
            .expect("runtime server should receive Grok Build hook event");
        assert!(request.contains("POST /v1/events"));
        assert!(request.contains(r#""agent":"grok""#));
        assert!(request.contains(r#""kind":"tool.before""#));
        assert!(request.contains(r#""tool":"run_terminal_cmd""#));
        assert!(request.contains(r#""sessionId":"grok-sess-42""#));
    });
}

#[test]
fn grok_bridges_cursor_hooks_for_t3_code_and_coexists_cleanly_with_standalone_cursor() {
    with_cleared_grok_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let manager = manager_with_fake_agents(&root, &home);

        // 1. Install grok before T3 Code exists -> only ~/.grok/hooks/copet.json is written.
        manager.install("grok").unwrap();
        assert!(home.join(".grok/hooks/copet.json").exists());
        assert!(!home.join(".cursor/hooks.json").exists());

        // 2. Simulate T3 Code installation creating ~/.t3/userdata.
        fs::create_dir_all(home.join(".t3/userdata")).unwrap();

        let drifted = manager.inspect("grok").unwrap();
        assert!(drifted.installed);
        assert!(!drifted.healthy);
        assert!(drifted.message.contains("T3 Code Grok Build"));

        // Startup sync automatically installs the `grok-t3` bridge in ~/.cursor/hooks.json
        // while keeping standalone `cursor` reported as NotInstalled!
        manager.sync_installed_agents_on_startup();
        let healed_grok = manager.inspect("grok").unwrap();
        assert!(healed_grok.installed);
        assert!(healed_grok.healthy);

        let standalone_cursor = manager.inspect("cursor").unwrap();
        assert!(
            !standalone_cursor.installed,
            "grok-t3 bridge must not mark standalone Cursor adapter as installed"
        );

        // 3. Install standalone Cursor too; both `cursor` and `grok-t3` entries coexist.
        manager.install("cursor").unwrap();
        assert!(manager.inspect("cursor").unwrap().healthy);
        assert!(manager.inspect("grok").unwrap().healthy);

        // Uninstalling Cursor leaves Grok Build's T3 bridge intact and healthy.
        manager.uninstall("cursor").unwrap();
        assert!(!manager.inspect("cursor").unwrap().installed);
        assert!(manager.inspect("grok").unwrap().healthy);

        // Reinstall Cursor, then uninstall Grok Build -> Cursor stays intact and healthy.
        manager.install("cursor").unwrap();
        manager.uninstall("grok").unwrap();
        assert!(!manager.inspect("grok").unwrap().installed);
        assert!(manager.inspect("cursor").unwrap().healthy);
        let cursor_hooks = read_json(home.join(".cursor/hooks.json"));
        let pre_tool_commands: Vec<String> = cursor_hooks["hooks"]["preToolUse"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["command"].as_str().map(decoded_hook_command))
            .collect();
        assert!(pre_tool_commands.iter().all(|c| !c.contains("grok-t3")));
        assert!(pre_tool_commands.iter().any(|c| c.contains(" cursor ")));
    });
}

#[test]
fn grok_detects_t3_code_desktop_bundle_even_without_standalone_grok_cli() {
    with_cleared_grok_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let apps = temp.path().join("Applications");
        fs::create_dir_all(apps.join("T3 Code (Beta).app")).unwrap();
        let manager =
            AgentManager::new_with_exact_executable_search_paths(&root, &home, Vec::new())
                .with_app_search_roots(vec![apps])
                .with_hook_binary(copet_test_binary());

        let result = manager.install("grok").unwrap();

        assert!(result.adapter.installed);
        assert!(result.adapter.healthy);
        assert!(home.join(".grok/hooks/copet.json").exists());
        assert!(home.join(".cursor/hooks.json").exists());
    });
}
