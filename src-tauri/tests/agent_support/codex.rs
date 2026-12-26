use super::helpers::{
    copet_test_binary, direct_helper_command, manager_with_fake_agents, normalize_stdout,
    read_json, with_cleared_codex_home, with_codex_home,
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
fn codex_install_writes_async_v2_hooks_json_and_enables_hooks_feature() {
    with_cleared_codex_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let manager = manager_with_fake_agents(&root, &home);

        let result = manager.install("codex").unwrap();
        let hooks = read_json(home.join(".codex/hooks.json"));
        let config = fs::read_to_string(home.join(".codex/config.toml")).unwrap();

        assert!(result.adapter.installed);
        assert!(result.adapter.healthy);
        assert!(config.contains("[features]"));
        assert!(config.contains("hooks = true"));

        assert!(
            hooks["hooks"].get("Notification").is_none(),
            "Codex does not recognize Notification"
        );
        for (event, expected_timeout, expected_async) in [
            ("UserPromptSubmit", 5_u64, true),
            ("PreModelRequest", 5, true),
            ("PostModelRequest", 5, true),
            ("PreToolUse", 5, true),
            ("PermissionRequest", 5, true),
            ("PostToolUse", 5, true),
            ("Stop", 5, false),
            ("Interrupt", 3, false),
        ] {
            let handler = &hooks["hooks"][event][0]["hooks"][0];
            assert_eq!(handler["type"], "command");
            if expected_async {
                assert_eq!(handler["async"], true);
            } else {
                assert!(
                    handler.get("async").is_none(),
                    "{event} must run synchronously so `codex exec` awaits delivery before exit"
                );
            }
            assert_eq!(handler["timeout"], expected_timeout);
            assert!(handler.get("statusMessage").is_none());
            assert!(handler["command"]
                .as_str()
                .unwrap()
                .contains(&format!(" codex {event}")));
            let cmd_win = handler["commandWindows"].as_str().unwrap();
            assert!(
                !cmd_win.contains('"'),
                "Windows hook command must not contain double quotes: {cmd_win}"
            );
            let decoded_win = copet_lib::agents::decode_windows_powershell_encoded_command(cmd_win)
                .expect("commandWindows must be valid UTF-16LE -EncodedCommand");
            assert!(decoded_win.contains("copet-hook.ps1"));
            assert!(decoded_win.contains(&format!(" codex {event}")));
        }
    });
}

#[test]
fn codex_home_overrides_default_directory_and_chatgpt_desktop_bundle_is_detected() {
    with_codex_home(|codex_home| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let apps = temp.path().join("Applications");
        fs::create_dir_all(apps.join("ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app"))
            .unwrap();
        let manager =
            AgentManager::new_with_exact_executable_search_paths(&root, &home, Vec::new())
                .with_app_search_roots(vec![apps])
                .with_hook_binary(copet_test_binary());

        let result = manager.install("codex").unwrap();

        assert!(result.adapter.installed);
        assert!(result.adapter.healthy);
        assert!(codex_home.join("hooks.json").exists());
        assert!(codex_home.join("config.toml").exists());
        assert!(!home.join(".codex/hooks.json").exists());
    });
}

#[test]
fn codex_helper_bypasses_loopback_proxy_when_posting_runtime_events() {
    with_cleared_codex_home(|| {
        let _guard = PROXY_ENV_LOCK.lock().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let runtime = temp.path().join("runtime");
        let manager = manager_with_fake_agents(&root, &home);

        manager.install("codex").unwrap();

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

        let mut child = direct_helper_command(&root, &["codex", "PreToolUse"])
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
            .write_all(br#"{"tool_name":"exec_command","tool_input":{"cmd":"cargo test"}}"#)
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        assert_eq!(normalize_stdout(&output.stdout), "{}\n");

        let request = receiver
            .recv_timeout(Duration::from_secs(4))
            .unwrap()
            .expect("runtime server should receive the Codex hook event despite proxy env");
        assert!(request.contains("POST /v1/events"));
        assert!(request.contains("Authorization: Bearer secret"));
        assert!(request.contains(r#""agent":"codex""#));
        assert!(request.contains(r#""kind":"tool.before""#));
        assert!(request.contains(r#""tool":"exec_command""#));
    });
}

#[test]
fn codex_helper_outputs_schema_neutral_json_when_runtime_is_unavailable() {
    with_cleared_codex_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let runtime = temp.path().join("missing-runtime");
        let manager = manager_with_fake_agents(&root, &home);

        manager.install("codex").unwrap();

        let output = direct_helper_command(&root, &["codex", "Stop"])
            .env("COPET_RUNTIME_DIR", &runtime)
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
fn codex_install_preserves_existing_config_and_comments_while_dropping_deprecated_codex_hooks_flag()
{
    with_cleared_codex_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let config = home.join(".codex/config.toml");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::write(
            &config,
            "# user comment line one\n\
             model = \"gpt-5.4\"  # inline comment\n\
             \n\
             [features]\n\
             codex_hooks = false\n\
             experimental = true\n\
             \n\
             [profiles.default]\n\
             approval_policy = \"on-request\"\n",
        )
        .unwrap();
        let manager = manager_with_fake_agents(&root, &home);

        manager.install("codex").unwrap();

        let after = fs::read_to_string(config).unwrap();
        assert!(after.contains("# user comment line one"));
        assert!(after.contains("# inline comment"));
        assert!(after.contains("model = \"gpt-5.4\""));
        assert!(after.contains("hooks = true"));
        assert!(!after.contains("codex_hooks"));
        assert!(after.contains("experimental = true"));
        assert!(after.contains("[profiles.default]"));
    });
}

#[test]
fn codex_install_rejects_malformed_features_or_hooks_state_tables() {
    with_cleared_codex_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let config = home.join(".codex/config.toml");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::write(&config, "features = true\n").unwrap();
        let manager = manager_with_fake_agents(&root, &home);
        assert!(manager
            .install("codex")
            .unwrap_err()
            .to_string()
            .contains("invalid TOML"));

        fs::write(&config, "[hooks]\nstate = true\n").unwrap();
        assert!(manager
            .install("codex")
            .unwrap_err()
            .to_string()
            .contains("invalid TOML"));
    });
}

#[test]
fn codex_appends_after_existing_user_hooks_and_preserves_user_zero_index_trust_hash() {
    with_cleared_codex_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let hooks = home.join(".codex/hooks.json");
        let config = home.join(".codex/config.toml");
        fs::create_dir_all(hooks.parent().unwrap()).unwrap();
        fs::write(
            &hooks,
            r#"{"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"echo existing"}]}]}}"#,
        )
        .unwrap();
        let hooks_abs = hooks.display().to_string();
        fs::write(
            &config,
            format!(
                "[hooks.state.\"{hooks_abs}:pre_tool_use:0:0\"]\ntrusted_hash = \"sha256:1111111111111111111111111111111111111111111111111111111111111111\"\n"
            ),
        )
        .unwrap();
        let manager = manager_with_fake_agents(&root, &home);

        manager.install("codex").unwrap();

        let value = read_json(&hooks);
        let pre_tool_use = value["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(pre_tool_use[0]["hooks"][0]["command"], "echo existing");
        assert!(pre_tool_use[1]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .contains(" codex PreToolUse"));

        let config_after_install = fs::read_to_string(&config).unwrap();
        assert!(
            config_after_install
                .contains(&format!("[hooks.state.\"{hooks_abs}:pre_tool_use:0:0\"]"))
                && config_after_install.contains(
                    "sha256:1111111111111111111111111111111111111111111111111111111111111111"
                ),
            "user's 0:0 trust hash must remain untouched: {config_after_install}"
        );
        assert!(
            config_after_install
                .contains(&format!("[hooks.state.\"{hooks_abs}:pre_tool_use:1:0\"]")),
            "CoPet's appended 1:0 trust hash must be recorded: {config_after_install}"
        );

        manager.uninstall("codex").unwrap();
        let config_after_uninstall = fs::read_to_string(&config).unwrap();
        assert!(
            config_after_uninstall
                .contains(&format!("[hooks.state.\"{hooks_abs}:pre_tool_use:0:0\"]")),
            "user's 0:0 trust hash must survive CoPet uninstall: {config_after_uninstall}"
        );
        assert!(
            !config_after_uninstall
                .contains(&format!("[hooks.state.\"{hooks_abs}:pre_tool_use:1:0\"]")),
            "CoPet's 1:0 trust hash must be removed on uninstall: {config_after_uninstall}"
        );
    });
}

#[test]
fn codex_inspect_reports_unhealthy_when_features_disabled_or_trust_hash_tampered() {
    with_cleared_codex_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let manager = manager_with_fake_agents(&root, &home);
        manager.install("codex").unwrap();

        let config_path = home.join(".codex/config.toml");
        let original = fs::read_to_string(&config_path).unwrap();

        // Tamper feature flag -> unhealthy
        let disabled = original.replace("hooks = true", "hooks = false");
        fs::write(&config_path, disabled).unwrap();
        let summary = manager.inspect("codex").unwrap();
        assert!(summary.installed);
        assert!(!summary.healthy);

        // Tamper trusted_hash -> unhealthy
        let wrong_hash = original.replacen("sha256:", "sha256:00", 1);
        fs::write(&config_path, wrong_hash).unwrap();
        let summary2 = manager.inspect("codex").unwrap();
        assert!(summary2.installed);
        assert!(!summary2.healthy);

        // Repair restores healthy
        let repaired = manager.repair("codex").unwrap();
        assert!(repaired.adapter.installed);
        assert!(repaired.adapter.healthy);
    });
}

#[test]
fn install_rejects_missing_local_agent_cli_and_finds_common_user_bin_paths() {
    with_cleared_codex_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let manager = AgentManager::new_with_executable_search_paths(&root, &home, Vec::new());

        let error = manager.install("codex").unwrap_err().to_string();
        assert!(error.contains("Codex"));
        assert!(error.contains("not installed"));
        assert!(!home.join(".codex/hooks.json").exists());

        for rel_bin in [".local/bin", "Library/pnpm"] {
            let temp_bin = tempfile::tempdir().unwrap();
            let home_bin = temp_bin.path().join("home");
            let root_bin = temp_bin.path().join(".copet");
            let dir = home_bin.join(rel_bin);
            fs::create_dir_all(&dir).unwrap();
            let codex = dir.join("codex");
            fs::write(&codex, "#!/bin/sh\nexit 0\n").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut permissions = fs::metadata(&codex).unwrap().permissions();
                permissions.set_mode(0o755);
                fs::set_permissions(&codex, permissions).unwrap();
            }
            let mgr =
                AgentManager::new_with_executable_search_paths(&root_bin, &home_bin, Vec::new())
                    .with_hook_binary(copet_test_binary());
            assert!(mgr.install("codex").unwrap().adapter.healthy);
        }
    });
}

#[test]
fn codex_install_idempotent_and_repair_refreshes_trusted_hashes_after_helper_path_changes() {
    with_cleared_codex_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root_a = temp.path().join(".copet-a");
        let root_b = temp.path().join(".copet-b");

        let manager_a = manager_with_fake_agents(&root_a, &home);
        manager_a.install("codex").unwrap();
        let first = fs::read_to_string(home.join(".codex/config.toml")).unwrap();
        manager_a.install("codex").unwrap();
        let second = fs::read_to_string(home.join(".codex/config.toml")).unwrap();
        assert_eq!(first, second);
        let hash_a = extract_first_trusted_hash(&first);

        let manager_b = manager_with_fake_agents(&root_b, &home);
        assert!(!manager_b.inspect("codex").unwrap().healthy);
        manager_b.repair("codex").unwrap();
        let config_after_b = fs::read_to_string(home.join(".codex/config.toml")).unwrap();
        let hash_b = extract_first_trusted_hash(&config_after_b);

        assert_ne!(hash_a, hash_b);
        let helper_a = root_a.join("hooks/copet-hook.sh").display().to_string();
        assert!(!config_after_b.contains(&helper_a));
    });
}

fn extract_first_trusted_hash(config: &str) -> String {
    config
        .lines()
        .find_map(|line| {
            line.trim_start()
                .strip_prefix("trusted_hash")
                .and_then(|rest| rest.split_once('='))
                .map(|(_, value)| value.trim().trim_matches('"').to_string())
        })
        .expect("at least one trusted_hash should exist")
}

#[test]
#[cfg(unix)]
fn codex_trusted_hash_matches_golden_for_pinned_fixture() {
    with_cleared_codex_home(|| {
        const FIXTURE_BASE: &str = "/tmp/copet-codex-golden-fixture";
        const GOLDEN: &[(&str, &str)] = &[
            (
                "user_prompt_submit",
                "sha256:ba3e2029acf2efd2bed8697847e120ae5ac0af364a4e646ace8026f3106738f1",
            ),
            (
                "pre_model_request",
                "sha256:6e2a4c4e0f64687046f6429ecb3a9a994e4c426ae6668affb13e89383d02f7f7",
            ),
            (
                "post_model_request",
                "sha256:166e9829cf73557ef0e5b6b8c84d68c94b3733405d609999187115e5534ccb21",
            ),
            (
                "pre_tool_use",
                "sha256:85b5786e16f4e26faad5300da44aeacd8d8e114a7653c1aab497a138cbbcb3e8",
            ),
            (
                "permission_request",
                "sha256:33a47bd26f3e1ed87b15ae7e2276331acfe8bdfb5d5e75fd66b13c48682a2a8d",
            ),
            (
                "post_tool_use",
                "sha256:608fc96e9b1277b1f3e5a1ddbe7db7ede4e4937938ea31c964ddd6ecdc3e86fb",
            ),
            (
                "stop",
                "sha256:a24095a36a570d7c3e600e9dfa3d2eb99f6a38162664bcb0c71b1d7b3ba014aa",
            ),
            (
                "interrupt",
                "sha256:78e8a2adb1f6286c4a9faafcd3df7b1a57281c7dbd5a1e187f7120944d5a39cf",
            ),
        ];

        let base = std::path::PathBuf::from(FIXTURE_BASE);
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        let root = base.join(".copet");
        let manager = manager_with_fake_agents(&root, &home);

        manager.install("codex").unwrap();

        let config = fs::read_to_string(home.join(".codex/config.toml")).unwrap();
        let hooks_abs = home.join(".codex/hooks.json").display().to_string();

        for (event_label, expected_hash) in GOLDEN {
            let header = format!("[hooks.state.\"{hooks_abs}:{event_label}:0:0\"]");
            let actual = config
                .lines()
                .skip_while(|line| !line.contains(&header))
                .find_map(|line| {
                    line.trim_start()
                        .strip_prefix("trusted_hash")
                        .and_then(|rest| rest.split_once('='))
                        .map(|(_, value)| value.trim().trim_matches('"').to_string())
                })
                .unwrap_or_else(|| panic!("missing trusted_hash for {event_label} in:\n{config}"));
            assert_eq!(&actual, expected_hash, "{event_label}: golden drift");
        }

        let _ = std::fs::remove_dir_all(&base);
    });
}

#[test]
fn codex_syncs_t3_code_secondary_shadow_homes_on_startup_and_uninstall() {
    with_cleared_codex_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let manager = manager_with_fake_agents(&root, &home);

        manager.install("codex").unwrap();

        let shadow_home = home.join(".t3/userdata/providers/codex/work-account/shadow");
        fs::create_dir_all(&shadow_home).unwrap();

        let drifted = manager.inspect("codex").unwrap();
        assert!(drifted.installed);
        assert!(!drifted.healthy);
        assert!(drifted.message.contains("T3 Code Codex"));

        manager.sync_installed_agents_on_startup();
        let healed = manager.inspect("codex").unwrap();
        assert!(healed.installed);
        assert!(healed.healthy);
        assert!(shadow_home.join("hooks.json").exists());
        let shadow_toml = fs::read_to_string(shadow_home.join("config.toml")).unwrap();
        assert!(shadow_toml.contains("hooks = true"));
        assert!(shadow_toml.contains("trusted_hash = \"sha256:"));

        manager.uninstall("codex").unwrap();
        let shadow_hooks = read_json(shadow_home.join("hooks.json"));
        assert!(!shadow_hooks.to_string().contains("copet-hook"));
    });
}
