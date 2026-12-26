use super::helpers::{
    copet_test_binary, direct_helper_command, manager_with_fake_agents, normalize_stdout, read_json,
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

#[test]
fn claude_install_merges_async_v2_hooks_and_uninstall_preserves_user_hooks() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let settings = home.join(".claude/settings.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    fs::write(
        &settings,
        r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"echo user"}]}]}}"#,
    )
    .unwrap();
    let manager = manager_with_fake_agents(&root, &home);

    let result = manager.install("claude-code").unwrap();
    assert!(result.adapter.installed);
    assert!(result.adapter.healthy);

    let installed = read_json(&settings);
    let pre_tool_groups = installed["hooks"]["PreToolUse"].as_array().unwrap();
    assert_eq!(pre_tool_groups[0]["hooks"][0]["command"], "echo user");
    assert_eq!(pre_tool_groups[1]["hooks"][0]["async"], true);
    assert!(pre_tool_groups[1]["hooks"][0]
        .get("statusMessage")
        .is_none());
    assert_eq!(
        installed["hooks"]["Notification"][0]["matcher"],
        "permission_prompt|elicitation_dialog"
    );
    for sync_event in ["Stop", "StopFailure", "Interrupt"] {
        assert!(
            installed["hooks"][sync_event][0]["hooks"][0]
                .get("async")
                .is_none(),
            "{sync_event} must run synchronously so one-shot CLI runs deliver before exit"
        );
    }
    assert!(installed["hooks"]["PostToolBatch"].is_array());
    assert!(installed["hooks"]["PostToolUseFailure"].is_array());
    assert!(installed["hooks"]["StopFailure"].is_array());
    assert!(installed["hooks"]["Elicitation"].is_array());
    assert!(root.join("adapters/claude-code.json").exists());
    assert!(root.join("backups/claude-code").exists());

    manager.uninstall("claude-code").unwrap();
    let uninstalled = fs::read_to_string(&settings).unwrap();
    assert!(uninstalled.contains("echo user"));
    assert!(!uninstalled.contains("copet-hook"));
    assert!(!uninstalled.contains("-EncodedCommand "));
    assert!(!root.join("adapters/claude-code.json").exists());
}

#[test]
fn claude_detects_desktop_app_bundle_without_cli_on_path() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let apps = temp.path().join("Apps");
    fs::create_dir_all(apps.join("Claude.app")).unwrap();
    let manager = AgentManager::new_with_exact_executable_search_paths(&root, &home, Vec::new())
        .with_app_search_roots(vec![apps])
        .with_hook_binary(copet_test_binary());

    let result = manager.install("claude-code").unwrap();

    assert!(result.adapter.installed);
    assert!(result.adapter.healthy);
}

#[test]
fn claude_install_rejects_non_object_hooks_without_panicking() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let settings = home.join(".claude/settings.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    fs::write(&settings, r#"{"hooks":"not an object"}"#).unwrap();
    let manager = manager_with_fake_agents(&root, &home);

    let error = manager.install("claude-code").unwrap_err().to_string();

    assert!(error.contains("invalid JSON"));
}

#[test]
fn claude_inspect_ignores_copet_text_outside_hook_commands() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let settings = home.join(".claude/settings.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    fs::write(
        &settings,
        r#"{"notes":"copet-hook.sh claude-code PreToolUse"}"#,
    )
    .unwrap();
    let manager = manager_with_fake_agents(&root, &home);

    let summary = manager.inspect("claude-code").unwrap();

    assert!(!summary.installed);
}

#[test]
fn claude_helper_ignores_cursor_and_grok_compatibility_hook_payloads() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let runtime = temp.path().join("runtime");
    let manager = manager_with_fake_agents(&root, &home);

    manager.install("claude-code").unwrap();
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
        let deadline = Instant::now() + Duration::from_millis(600);
        loop {
            match listener.accept() {
                Ok((mut stream, _addr)) => {
                    stream.set_nonblocking(false).unwrap();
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

    // 1. Cursor compatibility payload (`cursor_version` field)
    let mut child = direct_helper_command(&root, &["claude-code", "UserPromptSubmit"])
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
            br#"{"conversation_id":"c1","hook_event_name":"beforeSubmitPrompt","cursor_version":"3.6.21","prompt":"explain vuejs"}"#,
        )
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(normalize_stdout(&output.stdout), "{}\n");

    // 2. Grok Build externalCompat invocation (`GROK_HOOK_EVENT` env var)
    let mut grok_child = direct_helper_command(&root, &["claude-code", "UserPromptSubmit"])
        .env("COPET_RUNTIME_DIR", &runtime)
        .env("GROK_HOOK_EVENT", "UserPromptSubmit")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    grok_child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(br#"{"prompt":"hello from grok"}"#)
        .unwrap();
    let grok_output = grok_child.wait_with_output().unwrap();
    assert!(grok_output.status.success());
    assert_eq!(normalize_stdout(&grok_output.stdout), "{}\n");

    let request = receiver.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(
        request.is_none(),
        "Compatibility payloads should not emit duplicate Claude Code events: {request:?}"
    );
}
