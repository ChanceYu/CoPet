use super::helpers::{
    manager_with_fake_agent_names, manager_with_fake_agents, normalize_stdout,
    platform_helper_rel_path, read_json, with_cleared_copilot_home, with_copilot_home,
    with_empty_copilot_home,
};
use copet_lib::agents::AgentManager;
use serde_json::Value;
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

const EVENTS: &[&str] = &[
    "userPromptSubmitted",
    "preToolUse",
    "postToolUse",
    "agentStop",
    "errorOccurred",
];

#[test]
fn copilot_install_writes_cross_platform_user_hook_file_without_invalid_events() {
    with_cleared_copilot_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let manager = manager_with_fake_agents(&root, &home);

        let result = manager.install("copilot").unwrap();
        let hooks = read_json(home.join(".copilot/hooks/copet.json"));

        assert!(result.adapter.installed);
        assert!(result.adapter.healthy);
        assert_eq!(result.adapter.id, "copilot");
        assert_eq!(result.adapter.display_name, "Copilot CLI");
        assert_eq!(hooks["version"], 1);
        assert!(
            hooks["hooks"].get("permissionRequest").is_none(),
            "Copilot v1 schema does not have permissionRequest"
        );
        for event in EVENTS {
            let hook = single_event_hook(&hooks, event);
            assert_eq!(hook["type"], "command");
            assert_eq!(hook["timeoutSec"], 3);
            let bash = hook["bash"].as_str().unwrap();
            let pwsh = hook["powershell"].as_str().unwrap();
            assert!(bash.contains("copet-hook.sh"));
            assert!(bash.contains(&format!(" copilot {event}")));
            assert!(pwsh.contains("copet-hook.ps1"));
            assert!(pwsh.contains(&format!(" copilot {event}")));
        }
    });
}

#[test]
fn copilot_home_overrides_and_empty_falls_back() {
    with_copilot_home(|copilot_home| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let manager = manager_with_fake_agents(&root, &home);

        manager.install("copilot").unwrap();

        assert!(copilot_home.join("hooks/copet.json").exists());
        assert!(!home.join(".copilot/hooks/copet.json").exists());
    });

    with_empty_copilot_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let manager = manager_with_fake_agents(&root, &home);

        manager.install("copilot").unwrap();

        assert!(home.join(".copilot/hooks/copet.json").exists());
    });
}

#[test]
fn copilot_uninstall_removes_only_copet_hook_file_and_metadata() {
    with_cleared_copilot_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let manager = manager_with_fake_agents(&root, &home);
        let hooks_dir = home.join(".copilot/hooks");
        let user_hook = hooks_dir.join("user-owned.json");

        manager.install("copilot").unwrap();
        fs::write(&user_hook, r#"{"version":1,"hooks":{}}"#).unwrap();

        let result = manager.uninstall("copilot").unwrap();

        assert!(!result.adapter.installed);
        assert!(!hooks_dir.join("copet.json").exists());
        assert!(user_hook.exists());
        assert!(!root.join("adapters/copilot.json").exists());
    });
}

#[test]
fn copilot_agent_stop_bash_command_outputs_empty_json_when_helper_is_missing() {
    with_cleared_copilot_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let manager = manager_with_fake_agents(&root, &home);

        manager.install("copilot").unwrap();
        fs::remove_file(root.join(platform_helper_rel_path())).unwrap();

        let hooks = read_json(home.join(".copilot/hooks/copet.json"));
        let output = copilot_platform_hook_command(&single_event_hook(&hooks, "agentStop"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap()
            .wait_with_output()
            .unwrap();

        assert!(output.status.success());
        assert_eq!(normalize_stdout(&output.stdout), "{}\n");
    });
}

#[test]
fn copilot_pre_tool_command_parses_stringified_and_object_tool_args() {
    with_cleared_copilot_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let runtime = temp.path().join("runtime");
        let manager = manager_with_fake_agents(&root, &home);

        manager.install("copilot").unwrap();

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

        let hooks = read_json(home.join(".copilot/hooks/copet.json"));
        let mut child = copilot_platform_hook_command(&single_event_hook(&hooks, "preToolUse"))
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
                br#"{"sessionId":"s1","timestamp":1,"cwd":"/repo","toolName":"bash","toolArgs":"{\"command\":\"pnpm test:rust\"}"}"#,
            )
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        assert_eq!(normalize_stdout(&output.stdout), "{}\n");

        let request = receiver
            .recv_timeout(Duration::from_secs(4))
            .unwrap()
            .expect("runtime server should receive the Copilot hook event");
        assert!(request.contains(r#""agent":"copilot""#));
        assert!(request.contains(r#""kind":"tool.before""#));
        assert!(request.contains(r#""tool":"bash""#));
        assert!(request.contains(r#""toolInput":{"command":"pnpm test:rust"}"#));
    });
}

#[test]
fn forged_or_mismatched_copilot_helper_mentions_are_not_installed() {
    with_cleared_copilot_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let hooks = home.join(".copilot/hooks/copet.json");
        fs::create_dir_all(hooks.parent().unwrap()).unwrap();

        fs::write(
            &hooks,
            serde_json::to_vec_pretty(&serde_json::json!({
                "version": 1,
                "hooks": {
                    "agentStop": [{
                        "type": "command",
                        "bash": "if [ -f '/tmp/not-helper' ]; then '/tmp/copet-hook.sh' copilot agentStop; else echo \"{}\"; fi",
                        "timeoutSec": 3
                    }]
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let manager = AgentManager::new(temp.path().join(".copet"), home);

        let summary = manager.inspect("copilot").unwrap();
        assert!(!summary.installed);
        assert!(!summary.healthy);
    });
}

#[test]
fn stale_copilot_v1_config_is_reported_unhealthy() {
    with_cleared_copilot_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let hooks = home.join(".copilot/hooks/copet.json");
        fs::create_dir_all(hooks.parent().unwrap()).unwrap();

        fs::write(
            &hooks,
            serde_json::to_vec_pretty(&serde_json::json!({
                "version": 1,
                "hooks": {
                    "agentStop": [{
                        "type": "command",
                        "bash": "if [ -f '/tmp/copet-hook.sh' ]; then '/tmp/copet-hook.sh' copilot session.stop; else echo \"{}\"; fi",
                        "timeoutSec": 1
                    }]
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let manager = AgentManager::new(temp.path().join(".copet"), home);

        let summary = manager.inspect("copilot").unwrap();
        assert!(summary.installed);
        assert!(!summary.healthy);
    });
}

#[test]
fn copilot_install_detection_tolerates_special_characters_in_helper_path() {
    for root_dir_name in ["co;pet", "co; then pet", "co; else pet", "co'pet"] {
        with_cleared_copilot_home(|| {
            let temp = tempfile::tempdir().unwrap();
            let home = temp.path().join("home");
            let root = temp.path().join(root_dir_name);
            let manager = manager_with_fake_agents(&root, &home);

            manager.install("copilot").unwrap();
            let summary = manager.inspect("copilot").unwrap();

            assert!(summary.installed);
            assert!(summary.healthy);
        });
    }
}

#[test]
fn copilot_install_rejects_invalid_existing_hook_file_and_missing_cli() {
    with_cleared_copilot_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let hooks = home.join(".copilot/hooks/copet.json");
        fs::create_dir_all(hooks.parent().unwrap()).unwrap();
        fs::write(&hooks, "{not valid json").unwrap();
        let manager = manager_with_fake_agents(&root, &home);

        let error = manager.install("copilot").unwrap_err().to_string();
        assert!(error.contains("invalid JSON"));

        let temp2 = tempfile::tempdir().unwrap();
        let missing_manager = AgentManager::new_with_exact_executable_search_paths(
            temp2.path().join(".copet"),
            temp2.path().join("home"),
            Vec::new(),
        );
        let missing_err = missing_manager.install("copilot").unwrap_err().to_string();
        assert!(missing_err.contains("Copilot CLI"));
        assert!(missing_err.contains("not installed"));
    });

    with_cleared_copilot_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let manager = manager_with_fake_agent_names(&root, &home, &["copilot"]);
        assert!(manager.install("copilot").unwrap().adapter.installed);
    });
}

fn single_event_hook<'a>(hooks: &'a Value, event: &str) -> &'a Value {
    let entries = hooks["hooks"][event].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{event} should have one CoPet hook");
    &entries[0]
}

fn copilot_platform_hook_command(hook_entry: &Value) -> Command {
    #[cfg(windows)]
    {
        let script = hook_entry["powershell"].as_str().unwrap();
        let mut cmd = Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ]);
        cmd
    }
    #[cfg(not(windows))]
    {
        let script = hook_entry["bash"].as_str().unwrap();
        let mut cmd = Command::new("bash");
        cmd.args(["-c", script]);
        cmd
    }
}
