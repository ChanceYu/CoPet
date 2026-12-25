use super::helpers::{
    copet_test_binary, manager_with_fake_agent_names, manager_with_fake_agents, read_json,
};
use copet_lib::agents::AgentManager;
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    process::{Command, Stdio},
    sync::{mpsc, Mutex},
    time::{Duration, Instant},
};

static PROXY_ENV_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn antigravity_install_writes_v2_global_hooks_entry() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let manager = manager_with_fake_agents(&root, &home);

    let result = manager.install("antigravity").unwrap();
    let hooks = read_json(home.join(".gemini/config/hooks.json"));
    let copet = &hooks["copet-antigravity"];

    assert!(result.adapter.installed);
    assert!(result.adapter.healthy);
    assert_eq!(result.adapter.id, "antigravity");
    assert_eq!(result.adapter.display_name, "Antigravity");
    assert_eq!(
        result.adapter.config_path,
        home.join(".gemini/config/hooks.json").display().to_string()
    );
    assert_eq!(copet["enabled"], true);
    assert!(copet.get("PostInvocation").is_none());
    assert!(copet["PreInvocation"][0]["command"]
        .as_str()
        .unwrap()
        .contains("antigravity PreInvocation"));
    assert_eq!(copet["PreToolUse"][0]["matcher"].as_str().unwrap(), "*");
    assert_eq!(copet["PostToolUse"][0]["matcher"].as_str().unwrap(), "*");
    assert!(copet["PreToolUse"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap()
        .contains("antigravity PreToolUse"));
    assert!(copet["PostToolUse"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap()
        .contains("antigravity PostToolUse"));
    assert!(copet["Stop"][0]["command"]
        .as_str()
        .unwrap()
        .contains("antigravity Stop"));
}

#[test]
fn antigravity_detects_desktop_app_bundle_without_cli_on_path() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let apps = temp.path().join("Applications");
    fs::create_dir_all(apps.join("Antigravity.app")).unwrap();
    let manager = AgentManager::new_with_exact_executable_search_paths(&root, &home, Vec::new())
        .with_app_search_roots(vec![apps])
        .with_hook_binary(copet_test_binary());

    let result = manager.install("antigravity").unwrap();

    assert!(result.adapter.installed);
    assert!(result.adapter.healthy);
}

#[test]
fn antigravity_install_preserves_user_owned_global_hooks() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let hooks_path = home.join(".gemini/config/hooks.json");
    fs::create_dir_all(hooks_path.parent().unwrap()).unwrap();
    fs::write(
        &hooks_path,
        r#"{
  "user-linter": {
    "PostToolUse": [{
      "matcher": "run_command",
      "hooks": [{
        "type": "command",
        "command": "./scripts/lint.sh",
        "timeout": 10
      }]
    }]
  }
}"#,
    )
    .unwrap();
    let manager = manager_with_fake_agents(&root, &home);

    manager.install("antigravity").unwrap();

    let hooks = read_json(&hooks_path);
    assert!(hooks.get("copet-antigravity").is_some());
    assert_eq!(
        hooks["user-linter"]["PostToolUse"][0]["hooks"][0]["command"],
        "./scripts/lint.sh"
    );
}

#[test]
fn antigravity_uninstall_removes_only_copet_entry() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let manager = manager_with_fake_agents(&root, &home);
    manager.install("antigravity").unwrap();
    let hooks_path = home.join(".gemini/config/hooks.json");
    let mut hooks = read_json(&hooks_path);
    hooks.as_object_mut().unwrap().insert(
        "user-reminder".to_string(),
        serde_json::json!({
            "PreInvocation": [{
                "type": "command",
                "command": "./scripts/reminder.sh"
            }]
        }),
    );
    fs::write(&hooks_path, serde_json::to_vec_pretty(&hooks).unwrap()).unwrap();

    let result = manager.uninstall("antigravity").unwrap();

    assert!(!result.adapter.installed);
    let hooks = read_json(&hooks_path);
    assert!(hooks.get("copet-antigravity").is_none());
    assert_eq!(
        hooks["user-reminder"]["PreInvocation"][0]["command"],
        "./scripts/reminder.sh"
    );
}

#[test]
fn antigravity_partial_or_legacy_entry_is_reported_as_installed_unhealthy_and_repairable() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let hooks_path = home.join(".gemini/config/hooks.json");
    fs::create_dir_all(hooks_path.parent().unwrap()).unwrap();
    fs::write(
        &hooks_path,
        r#"{
  "copet-antigravity": {
    "PreToolUse": [{
      "matcher": "*",
      "hooks": [{
        "type": "command",
        "command": "if [ -f '/tmp/copet-hook.sh' ]; then '/tmp/copet-hook.sh' antigravity tool.before; else echo \"{}\"; fi",
        "timeout": 1
      }]
    }]
  }
}"#,
    )
    .unwrap();
    let manager = manager_with_fake_agents(&root, &home);

    let summary = manager.inspect("antigravity").unwrap();
    assert!(summary.installed);
    assert!(!summary.healthy);

    let repaired = manager.repair("antigravity").unwrap();
    assert!(repaired.adapter.installed);
    assert!(repaired.adapter.healthy);
}

#[test]
fn antigravity_disabled_entry_reports_unhealthy() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let manager = manager_with_fake_agents(&root, &home);
    manager.install("antigravity").unwrap();

    let hooks_path = home.join(".gemini/config/hooks.json");
    let mut hooks = read_json(&hooks_path);
    hooks["copet-antigravity"]["enabled"] = serde_json::json!(false);
    fs::write(&hooks_path, serde_json::to_vec_pretty(&hooks).unwrap()).unwrap();

    let summary = manager.inspect("antigravity").unwrap();
    assert!(summary.installed);
    assert!(!summary.healthy);
    assert!(summary.message.contains("disabled"));
}

#[test]
fn antigravity_marker_from_unrelated_adapter_or_forged_helper_is_not_installed() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let hooks_path = home.join(".gemini/config/hooks.json");
    fs::create_dir_all(hooks_path.parent().unwrap()).unwrap();
    fs::write(
        &hooks_path,
        r##"{
  "copet-antigravity": {
    "PreToolUse": [{
      "matcher": "*",
      "hooks": [{
        "type": "command",
        "command": "if [ -f '/tmp/copet-hook.sh' ]; then '/tmp/not-copet-hook.sh' antigravity PreToolUse; else echo \"{}\"; fi",
        "timeout": 3
      }]
    }],
    "Stop": [{
      "type": "command",
      "command": "if [ -f '/tmp/copet-hook.sh' ]; then '/tmp/copet-hook.sh' codex Stop; else echo \"{}\"; fi",
      "timeout": 3
    }]
  }
}"##,
    )
    .unwrap();
    let manager = AgentManager::new(temp.path().join(".copet"), home);

    let summary = manager.inspect("antigravity").unwrap();

    assert!(!summary.installed);
    assert!(!summary.healthy);
}

#[test]
fn antigravity_stop_and_pre_tool_commands_allow_when_helper_is_missing() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let manager = manager_with_fake_agents(&root, &home);

    manager.install("antigravity").unwrap();
    fs::remove_file(root.join("hooks/copet-hook.sh")).unwrap();

    let hooks = read_json(home.join(".gemini/config/hooks.json"));
    for command in [
        hooks["copet-antigravity"]["Stop"][0]["command"]
            .as_str()
            .unwrap(),
        hooks["copet-antigravity"]["PreToolUse"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap(),
    ] {
        let output = Command::new("sh")
            .args(["-c", command])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap()
            .wait_with_output()
            .unwrap();

        assert!(output.status.success());
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "{\"decision\":\"allow\"}\n"
        );
    }
}

#[test]
fn antigravity_shim_extracts_tool_call_details_from_official_payload() {
    let _guard = PROXY_ENV_LOCK.lock().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let runtime = temp.path().join("runtime");
    let manager = manager_with_fake_agents(&root, &home);

    manager.install("antigravity").unwrap();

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

    let helper = root.join("hooks/copet-hook.sh");
    let mut child = Command::new(helper)
        .args(["antigravity", "PreToolUse"])
        .env("COPET_RUNTIME_DIR", &runtime)
        .env("HTTP_PROXY", "http://127.0.0.1:9")
        .env("HTTPS_PROXY", "http://127.0.0.1:9")
        .env("http_proxy", "http://127.0.0.1:9")
        .env("https_proxy", "http://127.0.0.1:9")
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();

    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(
            br#"{
  "toolCall": {
    "args": {
      "CommandLine": "pnpm test:frontend \"src/tests/settings-workflows.spec.ts\"",
      "Cwd": "/repo"
    },
    "name": "run_command"
  },
  "stepIdx": 19,
  "conversationId": "ec33ebf9-0cba-4100-8142-c61503f6c587",
  "workspacePaths": ["/repo"]
}"#,
        )
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "{\"decision\":\"allow\"}\n"
    );

    let request = receiver
        .recv_timeout(Duration::from_secs(4))
        .unwrap()
        .expect("runtime server should receive the Antigravity hook event");
    assert!(request.contains("POST /v1/events"));
    assert!(request.contains("Authorization: Bearer secret"));
    assert!(request.contains(r#""agent":"antigravity""#));
    assert!(request.contains(r#""kind":"tool.before""#));
    assert!(request.contains(r#""tool":"run_command""#));
    assert!(request.contains(r#"pnpm test:frontend \"src/tests/settings-workflows.spec.ts\""#));
}

#[test]
fn antigravity_helper_allows_stop_when_runtime_is_unavailable() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let manager = manager_with_fake_agents(&root, &home);

    manager.install("antigravity").unwrap();

    let helper = root.join("hooks/copet-hook.sh");
    let output = Command::new(helper)
        .args(["antigravity", "Stop"])
        .env("COPET_RUNTIME_DIR", temp.path().join("missing-runtime"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
        .wait_with_output()
        .unwrap();

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "{\"decision\":\"allow\"}\n"
    );
}

#[test]
fn antigravity_install_requires_antigravity_executable_or_desktop_bundle() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let manager = manager_with_fake_agent_names(&root, &home, &["codex"]);

    let error = manager.install("antigravity").unwrap_err();

    assert_eq!(
        error.to_string(),
        "Antigravity is not installed or not available on PATH"
    );
}

#[test]
fn antigravity_syncs_t3_code_isolated_acp_profiles_on_install_startup_repair_and_uninstall() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join(".copet");
    let manager = manager_with_fake_agents(&root, &home);

    // 1. Install before T3 Code exists: only ~/.gemini/config/hooks.json is written.
    manager.install("antigravity").unwrap();
    assert!(home.join(".gemini/config/hooks.json").exists());
    assert!(!home.join(".t3/userdata").exists());

    // 2. Simulate T3 Code creating ~/.t3/userdata and a custom Antigravity profile directory.
    let default_t3_hooks = home.join(
        ".t3/userdata/providers/antigravity/ac0a3dfd6dddb20962cecff6ee5fe65e19d3923be20e52c5ab52ff877f7e4c32/config/hooks.json",
    );
    let custom_t3_profile = home.join(".t3/userdata/providers/antigravity/custom-instance-sha256");
    let custom_t3_hooks = custom_t3_profile.join("config/hooks.json");
    fs::create_dir_all(&custom_t3_profile).unwrap();

    // Inspect reports unhealthy because the T3 Code isolated profiles lack CoPet hooks.
    let drifted = manager.inspect("antigravity").unwrap();
    assert!(drifted.installed);
    assert!(!drifted.healthy);
    assert!(drifted.message.contains("T3 Code Antigravity"));

    // Startup sync automatically repairs and writes hooks into both T3 Code profiles.
    manager.sync_installed_agents_on_startup();
    let healed = manager.inspect("antigravity").unwrap();
    assert!(healed.installed);
    assert!(healed.healthy);
    assert!(default_t3_hooks.exists());
    assert!(custom_t3_hooks.exists());
    assert_eq!(
        read_json(&default_t3_hooks)["copet-antigravity"]["enabled"],
        true
    );
    assert_eq!(
        read_json(&custom_t3_hooks)["copet-antigravity"]["enabled"],
        true
    );

    // Uninstall cleans up primary ~/.gemini/config/hooks.json and all T3 Code profile hooks.
    manager.uninstall("antigravity").unwrap();
    assert!(read_json(home.join(".gemini/config/hooks.json"))
        .get("copet-antigravity")
        .is_none());
    assert!(read_json(&default_t3_hooks)
        .get("copet-antigravity")
        .is_none());
    assert!(read_json(&custom_t3_hooks)
        .get("copet-antigravity")
        .is_none());
}
