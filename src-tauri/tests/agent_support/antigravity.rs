use super::helpers::{
    copet_test_binary, decoded_hook_command, direct_helper_command, manager_with_fake_agent_names,
    manager_with_fake_agents, normalize_stdout, platform_helper_rel_path, read_json, shell_command,
};
use copet_lib::agents::AgentManager;
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    process::Stdio,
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
    assert!(
        decoded_hook_command(copet["PreInvocation"][0]["command"].as_str().unwrap())
            .contains("antigravity PreInvocation")
    );
    assert_eq!(copet["PreToolUse"][0]["matcher"].as_str().unwrap(), "*");
    assert_eq!(copet["PostToolUse"][0]["matcher"].as_str().unwrap(), "*");
    assert!(decoded_hook_command(
        copet["PreToolUse"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap()
    )
    .contains("antigravity PreToolUse"));
    assert!(decoded_hook_command(
        copet["PostToolUse"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap()
    )
    .contains("antigravity PostToolUse"));
    assert!(
        decoded_hook_command(copet["Stop"][0]["command"].as_str().unwrap())
            .contains("antigravity Stop")
    );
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
    fs::remove_file(root.join(platform_helper_rel_path())).unwrap();

    let hooks = read_json(home.join(".gemini/config/hooks.json"));
    for command in [
        hooks["copet-antigravity"]["Stop"][0]["command"]
            .as_str()
            .unwrap(),
        hooks["copet-antigravity"]["PreToolUse"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap(),
    ] {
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

    let mut child = direct_helper_command(&root, &["antigravity", "PreToolUse"])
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
        normalize_stdout(&output.stdout),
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

    let output = direct_helper_command(&root, &["antigravity", "Stop"])
        .env("COPET_RUNTIME_DIR", temp.path().join("missing-runtime"))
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

#[test]
fn windows_powershell_encoded_command_survives_go_cmd_c_escaping_and_upgrades_issue_3_configs() {
    use copet_lib::agents::{
        decode_windows_powershell_encoded_command, windows_powershell_encoded_hook_command,
        WINDOWS_ENCODED_PS1_PREFIX,
    };
    use std::path::Path;

    // 1. Complex Windows path with spaces, apostrophes, ampersands, parentheses, and CJK chars.
    let ps1_path =
        Path::new(r"C:\Users\John O'Connor & Sons (Admin) 陈\.copet\hooks\copet-hook.ps1");
    let cmd = windows_powershell_encoded_hook_command("antigravity", ps1_path, "PreToolUse");

    assert!(cmd.starts_with(WINDOWS_ENCODED_PS1_PREFIX));
    // Zero quotes or cmd.exe/PowerShell metacharacters -> Go `syscall.EscapeArg` for
    // `exec.Command("cmd", "/c", cmd)` never injects `\"` (GitHub Issue #3 root cause).
    assert!(
        !cmd.chars().any(|c| matches!(
            c,
            '"' | '\'' | '&' | '|' | '<' | '>' | '(' | ')' | ';' | '%' | '!' | '$' | '`'
        )),
        "encoded Windows command must be completely free of quotes and shell metacharacters: {cmd}"
    );

    // Simulate Go's `syscall.EscapeArg(cmd)` followed by `cmd.exe /c` Rule 2 outer-quote stripping.
    let go_escaped = format!("\"{}\"", cmd.replace('"', "\\\""));
    let cmd_exe_stripped = go_escaped
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap();
    assert_eq!(cmd_exe_stripped, cmd);

    let decoded = decode_windows_powershell_encoded_command(cmd_exe_stripped).unwrap();
    assert_eq!(
        decoded,
        r#"if (Test-Path -LiteralPath 'C:\Users\John O''Connor & Sons (Admin) 陈\.copet\hooks\copet-hook.ps1') { & 'C:\Users\John O''Connor & Sons (Admin) 陈\.copet\hooks\copet-hook.ps1' antigravity PreToolUse } else { [Console]::Out.WriteLine('{"decision":"allow"}') }"#
    );

    // 2. Verify legacy Windows 0.1.11 `.sh`, `.cmd`, and Issue #3 manual `-File` workarounds
    //    are all recognized as CoPet-owned, marked unhealthy, and seamlessly upgraded on startup.
    for legacy_command in [
        r#"if [ -f 'C:\Users\elu\.copet\hooks\copet-hook.sh' ]; then 'C:\Users\elu\.copet\hooks\copet-hook.sh' antigravity tool.before; else printf '%s\n' '{"decision":"allow"}'; fi"#,
        r#"if exist "C:\Users\elu\.copet\hooks\copet-hook.cmd" ("C:\Users\elu\.copet\hooks\copet-hook.cmd" antigravity PreToolUse) else (echo {"decision":"allow"})"#,
        r#"powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File C:\Users\elu\.copet\hooks\copet-hook.ps1 antigravity tool.before"#,
        r#"powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "C:\Users\John Doe\.copet\hooks\copet-hook.ps1" antigravity PreToolUse"#,
    ] {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let hooks_path = home.join(".gemini/config/hooks.json");
        fs::create_dir_all(hooks_path.parent().unwrap()).unwrap();
        fs::write(
            &hooks_path,
            serde_json::to_vec_pretty(&serde_json::json!({
                "copet-antigravity": {
                    "enabled": true,
                    "PreToolUse": [{
                        "matcher": "*",
                        "hooks": [{ "type": "command", "command": legacy_command, "timeout": 3 }]
                    }]
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let manager = manager_with_fake_agents(&root, &home);
        let status = manager.inspect("antigravity").unwrap();
        assert!(
            status.installed,
            "legacy Windows command must be recognized as CoPet-owned: {legacy_command}"
        );
        assert!(
            !status.healthy,
            "legacy Windows command must be flagged unhealthy for upgrade: {legacy_command}"
        );

        manager.sync_installed_agents_on_startup();
        let healed = manager.inspect("antigravity").unwrap();
        assert!(healed.installed && healed.healthy);
    }
}
