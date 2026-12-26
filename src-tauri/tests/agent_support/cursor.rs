use super::helpers::{
    copet_test_binary, decoded_hook_command, manager_with_fake_agent_names,
    manager_with_fake_agents, normalize_stdout, platform_helper_name, platform_helper_rel_path,
    read_json, shell_command,
};
use copet_lib::agents::AgentManager;
use serde_json::json;
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    process::Stdio,
    sync::mpsc,
    time::{Duration, Instant},
};

const EVENTS: &[&str] = &[
    "beforeSubmitPrompt",
    "preToolUse",
    "postToolUse",
    "postToolUseFailure",
    "stop",
    "sessionEnd",
];

#[test]
fn cursor_install_merges_user_hooks_with_fail_open_v2_entries() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let hooks_path = home.join(".cursor/hooks.json");
    fs::create_dir_all(hooks_path.parent().unwrap()).unwrap();
    fs::write(
        &hooks_path,
        serde_json::to_vec_pretty(&json!({
            "version": 1,
            "hooks": {
                "preToolUse": [{ "command": "./user-hook.sh", "timeout": 5 }]
            },
            "userSetting": true
        }))
        .unwrap(),
    )
    .unwrap();
    let manager = manager_with_fake_agents(&root, &home);

    let result = manager.install("cursor").unwrap();
    let hooks = read_json(&hooks_path);

    assert!(result.adapter.installed);
    assert!(result.adapter.healthy);
    assert_eq!(result.adapter.id, "cursor");
    assert_eq!(result.adapter.display_name, "Cursor");
    assert_eq!(hooks["version"], 1);
    assert_eq!(hooks["userSetting"], true);
    assert!(hooks["hooks"]["preToolUse"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["command"] == "./user-hook.sh"));
    for event in EVENTS {
        let entries = hooks["hooks"][event].as_array().unwrap();
        assert!(
            entries.iter().any(|entry| {
                entry["type"] == "command"
                    && entry["timeout"] == 3
                    && entry["failClosed"] == false
                    && entry["command"].as_str().is_some_and(|command| {
                        let decoded = decoded_hook_command(command);
                        decoded.contains(platform_helper_name())
                            && decoded.contains(&format!(" cursor {event}"))
                    })
            }),
            "{event} missing CoPet hook"
        );
    }
}

#[test]
fn cursor_detects_desktop_app_bundle_without_cli_on_path() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let apps = temp.path().join("Apps");
    fs::create_dir_all(apps.join("Cursor.app")).unwrap();
    let manager = AgentManager::new_with_exact_executable_search_paths(&root, &home, Vec::new())
        .with_app_search_roots(vec![apps])
        .with_hook_binary(copet_test_binary());

    let result = manager.install("cursor").unwrap();

    assert!(result.adapter.installed);
    assert!(result.adapter.healthy);
}

#[test]
fn cursor_install_is_idempotent_and_repair_keeps_one_copet_entry_per_event() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let manager = manager_with_fake_agents(&root, &home);

    manager.install("cursor").unwrap();
    manager.install("cursor").unwrap();
    manager.repair("cursor").unwrap();

    let hooks = read_json(home.join(".cursor/hooks.json"));
    for event in EVENTS {
        let count = hooks["hooks"][event]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| {
                entry["command"].as_str().is_some_and(|command| {
                    let decoded = decoded_hook_command(command);
                    decoded.contains(platform_helper_name())
                        && decoded.contains(&format!(" cursor {event}"))
                })
            })
            .count();
        assert_eq!(count, 1, "{event} should have exactly one CoPet hook");
    }
}

#[test]
fn cursor_install_accepts_cursor_agent_executable() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let manager = manager_with_fake_agent_names(&root, &home, &["cursor-agent"]);

    let result = manager.install("cursor").unwrap();

    assert!(result.adapter.installed);
    assert!(result.adapter.healthy);
    assert!(home.join(".cursor/hooks.json").exists());
}

#[test]
fn cursor_install_detection_handles_shell_significant_helper_paths() {
    assert_cursor_install_detection_for_root_dir_name("semi;quote'root");
    assert_cursor_install_detection_for_root_dir_name("semi; then root");
    assert_cursor_install_detection_for_root_dir_name("semi; else root");
}

fn assert_cursor_install_detection_for_root_dir_name(root_dir_name: &str) {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(root_dir_name);
    let manager = manager_with_fake_agents(&root, &home);

    let installed = manager.install("cursor").unwrap();
    assert!(installed.adapter.installed);
    assert!(installed.adapter.healthy);

    let inspected = manager.inspect("cursor").unwrap();
    assert!(inspected.installed);
    assert!(inspected.healthy);

    let uninstalled = manager.uninstall("cursor").unwrap();
    assert!(!uninstalled.adapter.installed);

    let hooks = read_json(home.join(".cursor/hooks.json"));
    assert!(!hooks.to_string().contains("copet-hook"));
    assert!(!hooks.to_string().contains("-EncodedCommand "));
}

#[test]
fn cursor_stale_helper_path_is_reported_unhealthy_and_repair_fixes_it() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let stale_root = temp.path().join("stale-copet-root");
    let current_root = temp.path().join("current-copet-root");
    let stale_manager = manager_with_fake_agents(&stale_root, &home);
    let current_manager = manager_with_fake_agents(&current_root, &home);

    stale_manager.install("cursor").unwrap();

    let stale_summary = current_manager.inspect("cursor").unwrap();
    assert!(stale_summary.installed);
    assert!(!stale_summary.healthy);

    let repaired = current_manager.repair("cursor").unwrap();
    assert!(repaired.adapter.installed);
    assert!(repaired.adapter.healthy);

    let hooks = read_json(home.join(".cursor/hooks.json"));
    let decoded_commands: Vec<String> = hooks["hooks"]["preToolUse"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry["command"].as_str().map(decoded_hook_command))
        .collect();
    assert!(decoded_commands.iter().any(|cmd| cmd.contains(
        &current_root
            .join(platform_helper_rel_path())
            .to_string_lossy()
            .to_string()
    )));
    assert!(decoded_commands.iter().all(|cmd| !cmd.contains(
        &stale_root
            .join(platform_helper_rel_path())
            .to_string_lossy()
            .to_string()
    )));
}

#[test]
fn cursor_uninstall_preserves_forged_mentions_and_unmanaged_events() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let hooks_path = home.join(".cursor/hooks.json");
    fs::create_dir_all(hooks_path.parent().unwrap()).unwrap();
    fs::write(
        &hooks_path,
        serde_json::to_vec_pretty(&json!({
            "version": 1,
            "hooks": {
                "preToolUse": [
                    { "command": "echo copet-hook.sh cursor preToolUse" }
                ],
                "unmanagedEvent": [
                    { "command": "if [ -f '/tmp/copet-hook.sh' ]; then '/tmp/copet-hook.sh' cursor preToolUse; else echo '{}'; fi" }
                ]
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let manager = manager_with_fake_agents(&root, &home);

    let before = manager.inspect("cursor").unwrap();
    assert!(!before.installed);

    manager.install("cursor").unwrap();
    manager.uninstall("cursor").unwrap();
    let hooks = read_json(&hooks_path);

    assert_eq!(
        hooks["hooks"]["preToolUse"][0]["command"],
        "echo copet-hook.sh cursor preToolUse"
    );
    assert_eq!(
        hooks["hooks"]["unmanagedEvent"][0]["command"],
        "if [ -f '/tmp/copet-hook.sh' ]; then '/tmp/copet-hook.sh' cursor preToolUse; else echo '{}'; fi"
    );
}

#[test]
fn cursor_install_rejects_invalid_hooks_shapes_without_panicking() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let hooks_path = home.join(".cursor/hooks.json");
    fs::create_dir_all(hooks_path.parent().unwrap()).unwrap();
    fs::write(
        &hooks_path,
        serde_json::to_vec_pretty(&json!({ "version": 1, "hooks": [] })).unwrap(),
    )
    .unwrap();
    let manager = manager_with_fake_agents(&root, &home);
    assert!(manager
        .install("cursor")
        .unwrap_err()
        .to_string()
        .contains("invalid JSON"));

    fs::write(
        &hooks_path,
        serde_json::to_vec_pretty(&json!({
            "version": 1,
            "hooks": { "preToolUse": { "command": "./user-hook.sh" } }
        }))
        .unwrap(),
    )
    .unwrap();
    assert!(manager
        .install("cursor")
        .unwrap_err()
        .to_string()
        .contains("invalid JSON"));
}

#[test]
fn cursor_before_submit_prompt_outputs_continue_when_helper_is_missing() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let manager = manager_with_fake_agents(&root, &home);

    manager.install("cursor").unwrap();
    fs::remove_file(root.join(platform_helper_rel_path())).unwrap();

    let hooks = read_json(home.join(".cursor/hooks.json"));
    let command = copet_command(&hooks, "beforeSubmitPrompt");
    let output = shell_command(command)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
        .wait_with_output()
        .unwrap();

    assert!(output.status.success());
    assert_eq!(normalize_stdout(&output.stdout), "{\"continue\":true}\n");
}

#[test]
fn cursor_post_tool_use_failure_posts_non_terminal_tool_failure() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let runtime = temp.path().join("runtime");
    let manager = manager_with_fake_agents(&root, &home);

    manager.install("cursor").unwrap();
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
                    let _ =
                        stream.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 2\r\n\r\n{}");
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

    let hooks = read_json(home.join(".cursor/hooks.json"));
    let command = copet_command(&hooks, "postToolUseFailure");
    let mut child = shell_command(command)
        .env("COPET_RUNTIME_DIR", &runtime)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();

    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(
            br#"{"conversation_id":"c1","hook_event_name":"postToolUseFailure","tool_name":"Shell","tool_input":{"command":"pnpm test"},"error":"exit code 1"}"#,
        )
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(normalize_stdout(&output.stdout), "{}\n");

    let request = receiver
        .recv_timeout(Duration::from_secs(4))
        .unwrap()
        .expect("runtime server should receive the Cursor hook event");
    assert!(request.contains(r#""agent":"cursor""#));
    assert!(request.contains(r#""kind":"tool.failure""#));
    assert!(request.contains(r#""tool":"Shell""#));
}

fn copet_command<'a>(hooks: &'a serde_json::Value, event: &str) -> &'a str {
    hooks["hooks"][event]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|entry| {
            entry["command"]
                .as_str()
                .filter(|command| decoded_hook_command(command).contains(platform_helper_name()))
        })
        .unwrap()
}
