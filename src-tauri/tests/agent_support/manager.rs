use super::helpers::{
    manager_with_fake_agent_names, manager_with_fake_agents, read_json, with_cleared_codex_home,
    with_cleared_copilot_home, with_cleared_grok_home, with_opencode_config_dir,
};
use copet_lib::{agents::AgentManager, config_store::ConfigStore, run_agent_auto_install_once};
use std::{fs, process::Stdio};

#[test]
fn list_exposes_each_platform_adapter() {
    with_cleared_copilot_home(|| {
        with_cleared_codex_home(|| {
            with_cleared_grok_home(|| {
                let temp = tempfile::tempdir().unwrap();
                let manager =
                    AgentManager::new(temp.path().join(".copet"), temp.path().join("home"));

                let adapters = manager
                    .list()
                    .unwrap()
                    .into_iter()
                    .map(|adapter| (adapter.id, adapter.display_name))
                    .collect::<Vec<_>>();

                assert_eq!(
                    adapters,
                    [
                        ("claude-code".to_string(), "Claude Code".to_string()),
                        ("codex".to_string(), "Codex".to_string()),
                        ("antigravity".to_string(), "Antigravity".to_string()),
                        ("grok".to_string(), "Grok Build".to_string()),
                        ("opencode".to_string(), "OpenCode".to_string()),
                        ("cursor".to_string(), "Cursor".to_string()),
                        ("copilot".to_string(), "Copilot CLI".to_string()),
                        ("pi".to_string(), "Pi".to_string()),
                    ]
                );
            });
        });
    });
}

#[test]
fn adapters_install_repair_and_uninstall_real_config_files() {
    with_opencode_config_dir(|opencode_config_dir| {
        with_cleared_copilot_home(|| {
            with_cleared_codex_home(|| {
                with_cleared_grok_home(|| {
                    let temp = tempfile::tempdir().unwrap();
                    let root = temp.path().join(".copet");
                    let home = temp.path().join("home");
                    let manager = manager_with_fake_agents(&root, &home);

                    for adapter_id in [
                        "codex",
                        "cursor",
                        "claude-code",
                        "antigravity",
                        "grok",
                        "opencode",
                        "copilot",
                        "pi",
                    ] {
                        let installed = manager.install(adapter_id).unwrap();
                        assert!(installed.adapter.installed, "{adapter_id} should install");
                        assert!(installed.adapter.healthy, "{adapter_id} should be healthy");
                        assert!(
                            root.join("adapters")
                                .join(format!("{adapter_id}.json"))
                                .exists(),
                            "{adapter_id} should write adapter metadata"
                        );
                        assert!(
                            root.join("hooks/copet-hook.sh").exists(),
                            "{adapter_id} should ensure POSIX shim"
                        );
                        assert!(
                            root.join("hooks/copet-hook.cmd").exists(),
                            "{adapter_id} should ensure Windows CMD shim"
                        );
                        assert!(
                            root.join("hooks/copet-hook.ps1").exists(),
                            "{adapter_id} should ensure PowerShell shim"
                        );
                        assert_adapter_config_contains_marker(
                            adapter_id,
                            &home,
                            opencode_config_dir,
                        );

                        let repaired = manager.repair(adapter_id).unwrap();
                        assert!(repaired.adapter.installed, "{adapter_id} should repair");
                        assert!(
                            repaired.adapter.healthy,
                            "{adapter_id} should remain healthy after repair"
                        );
                        assert_adapter_config_contains_marker(
                            adapter_id,
                            &home,
                            opencode_config_dir,
                        );

                        let uninstalled = manager.uninstall(adapter_id).unwrap();
                        assert!(
                            !uninstalled.adapter.installed,
                            "{adapter_id} should report uninstalled"
                        );
                        assert!(
                            !uninstalled.adapter.healthy,
                            "{adapter_id} should report not healthy when uninstalled"
                        );
                        assert!(
                            !root
                                .join("adapters")
                                .join(format!("{adapter_id}.json"))
                                .exists(),
                            "{adapter_id} should remove adapter metadata"
                        );
                        assert_adapter_config_does_not_contain_marker(
                            adapter_id,
                            &home,
                            opencode_config_dir,
                        );
                    }
                });
            });
        });
    });
}

fn assert_adapter_config_contains_marker(
    adapter_id: &str,
    home: &std::path::Path,
    opencode_config_dir: &std::path::Path,
) {
    let expected_platform_marker = if cfg!(windows) {
        "-EncodedCommand "
    } else {
        "copet-hook.sh"
    };

    match adapter_id {
        "codex" => {
            let value = read_json(home.join(".codex/hooks.json"));
            let serialized = value.to_string();
            assert!(serialized.contains("copet-hook.sh"));
            assert!(serialized.contains("-EncodedCommand "));
            assert!(serialized.contains("codex"));
            let config = fs::read_to_string(home.join(".codex/config.toml")).unwrap();
            assert!(config.contains("hooks = true"));
        }
        "cursor" => {
            let value = read_json(home.join(".cursor/hooks.json"));
            let serialized = value.to_string();
            assert!(serialized.contains(expected_platform_marker));
            if !cfg!(windows) {
                assert!(serialized.contains("cursor"));
            }
        }
        "claude-code" => {
            let value = read_json(home.join(".claude/settings.json"));
            let serialized = value.to_string();
            assert!(serialized.contains(expected_platform_marker));
            if !cfg!(windows) {
                assert!(serialized.contains("claude-code"));
            }
        }
        "grok" => {
            let value = read_json(home.join(".grok/hooks/copet.json"));
            let serialized = value.to_string();
            assert!(serialized.contains(expected_platform_marker));
            if !cfg!(windows) {
                assert!(serialized.contains("grok"));
            }
        }
        "antigravity" => {
            let value = read_json(home.join(".gemini/config/hooks.json"));
            let serialized = value.to_string();
            assert!(serialized.contains(expected_platform_marker));
            assert!(serialized.contains("copet-antigravity"));
        }
        "opencode" => {
            let content =
                fs::read_to_string(opencode_config_dir.join("plugins/copet/index.js")).unwrap();
            assert!(content.contains("copet-managed-hook"));
            let marker = read_json(opencode_config_dir.join("plugins/copet/.copet-managed.json"));
            assert_eq!(marker["managed"], true);
        }
        "copilot" => {
            let value = read_json(home.join(".copilot/hooks/copet.json"));
            assert!(value.to_string().contains("copet-hook.sh"));
            assert!(value.to_string().contains("copet-hook.ps1"));
            assert!(value.to_string().contains("copilot"));
        }
        "pi" => {
            let content =
                fs::read_to_string(home.join(".pi/agent/extensions/copet/index.ts")).unwrap();
            assert!(content.contains("copetPiExtension"));
            let marker = read_json(home.join(".pi/agent/extensions/copet/.copet-managed.json"));
            assert_eq!(marker["managed"], true);
        }
        _ => unreachable!("unknown adapter"),
    }
}

fn assert_adapter_config_does_not_contain_marker(
    adapter_id: &str,
    home: &std::path::Path,
    opencode_config_dir: &std::path::Path,
) {
    match adapter_id {
        "codex" => assert_json_file_lacks_marker(home.join(".codex/hooks.json")),
        "cursor" => assert_json_file_lacks_marker(home.join(".cursor/hooks.json")),
        "claude-code" => assert_json_file_lacks_marker(home.join(".claude/settings.json")),
        "grok" => assert!(!home.join(".grok/hooks/copet.json").exists()),
        "antigravity" => {
            let content =
                fs::read_to_string(home.join(".gemini/config/hooks.json")).unwrap_or_default();
            assert!(!content.contains("copet-antigravity"));
        }
        "opencode" => assert!(!opencode_config_dir.join("plugins/copet").exists()),
        "copilot" => assert!(!home.join(".copilot/hooks/copet.json").exists()),
        "pi" => assert!(!home.join(".pi/agent/extensions/copet").exists()),
        _ => unreachable!("unknown adapter"),
    }
}

fn assert_json_file_lacks_marker(path: impl AsRef<std::path::Path>) {
    let content = fs::read_to_string(path).unwrap_or_default();
    assert!(!content.contains("copet-hook"));
    assert!(!content.contains("-EncodedCommand "));
}

#[test]
fn auto_install_detected_agents_installs_only_available_cli_adapters() {
    with_cleared_copilot_home(|| {
        with_cleared_codex_home(|| {
            with_cleared_grok_home(|| {
                let temp = tempfile::tempdir().unwrap();
                let root = temp.path().join(".copet");
                let home = temp.path().join("home");
                let manager = manager_with_fake_agent_names(
                    &root,
                    &home,
                    &["codex", "cursor", "agy", "copilot", "grok", "pi"],
                );

                let summary = manager.auto_install_detected_agents();

                assert_eq!(
                    summary.installed,
                    vec![
                        "codex".to_string(),
                        "antigravity".to_string(),
                        "grok".to_string(),
                        "cursor".to_string(),
                        "copilot".to_string(),
                        "pi".to_string(),
                    ]
                );
                assert_eq!(
                    summary.skipped,
                    vec!["claude-code".to_string(), "opencode".to_string()]
                );
                assert!(summary.failed.is_empty());
                assert!(home.join(".codex/hooks.json").exists());
                assert!(home.join(".cursor/hooks.json").exists());
                assert!(home.join(".gemini/config/hooks.json").exists());
                assert!(home.join(".grok/hooks/copet.json").exists());
                assert!(home.join(".copilot/hooks/copet.json").exists());
                assert!(home.join(".pi/agent/extensions/copet/index.ts").exists());
                assert!(!home.join(".claude/settings.json").exists());
                assert!(!home
                    .join(".config/opencode/plugins/copet/index.js")
                    .exists());
            });
        });
    });
}

#[test]
fn auto_install_detected_agents_skips_already_installed_hooks_without_rewriting() {
    with_cleared_codex_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join(".copet");
        let home = temp.path().join("home");
        let manager = manager_with_fake_agent_names(&root, &home, &["codex"]);

        manager.install("codex").unwrap();
        let hooks_path = home.join(".codex/hooks.json");
        let config_path = home.join(".codex/config.toml");
        let hooks_before = fs::read_to_string(&hooks_path).unwrap();
        let config_before = fs::read_to_string(&config_path).unwrap();

        let summary = manager.auto_install_detected_agents();

        assert!(summary.installed.is_empty());
        assert!(summary.failed.is_empty());
        assert!(summary.skipped.contains(&"codex".to_string()));
        assert_eq!(fs::read_to_string(&hooks_path).unwrap(), hooks_before);
        assert_eq!(fs::read_to_string(&config_path).unwrap(), config_before);
    });
}

#[test]
fn auto_install_detected_agents_continues_after_adapter_failure() {
    with_cleared_codex_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join(".copet");
        let home = temp.path().join("home");
        let claude_settings = home.join(".claude/settings.json");
        fs::create_dir_all(claude_settings.parent().unwrap()).unwrap();
        fs::write(&claude_settings, "{not valid json").unwrap();
        let manager = manager_with_fake_agent_names(&root, &home, &["claude", "codex", "agy"]);

        let summary = manager.auto_install_detected_agents();

        assert_eq!(
            summary.installed,
            vec!["codex".to_string(), "antigravity".to_string()]
        );
        assert_eq!(summary.failed.len(), 1);
        assert_eq!(summary.failed[0].adapter_id, "claude-code");
        assert!(summary.failed[0].error.contains("invalid JSON"));
        assert!(home.join(".codex/hooks.json").exists());
        assert!(home.join(".gemini/config/hooks.json").exists());
    });
}

#[test]
fn run_agent_auto_install_once_sets_completion_marker_and_preserves_later_uninstall() {
    with_cleared_codex_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join(".copet");
        let home = temp.path().join("home");
        let store = ConfigStore::new(&root);
        store.ensure_ready().unwrap();
        let manager = manager_with_fake_agent_names(&root, &home, &["codex"]);

        let first = run_agent_auto_install_once(&store, &manager).unwrap();

        assert_eq!(first.installed, vec!["codex".to_string()]);
        assert!(store.agent_auto_install_complete().unwrap());
        assert!(home.join(".codex/hooks.json").exists());

        manager.uninstall("codex").unwrap();
        let second = run_agent_auto_install_once(&store, &manager).unwrap();

        assert!(second.installed.is_empty());
        assert!(second.skipped.is_empty());
        assert!(second.failed.is_empty());
        let hooks = fs::read_to_string(home.join(".codex/hooks.json")).unwrap_or_default();
        assert!(!hooks.contains("copet-hook.sh"));
    });
}

#[test]
fn run_agent_auto_install_once_restores_helper_when_missing_after_completion() {
    with_cleared_codex_home(|| {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join(".copet");
        let home = temp.path().join("home");
        let store = ConfigStore::new(&root);
        store.ensure_ready().unwrap();
        let manager = manager_with_fake_agent_names(&root, &home, &["codex"]);

        run_agent_auto_install_once(&store, &manager).unwrap();
        let helper = root.join("hooks/copet-hook.sh");
        assert!(helper.exists());
        assert!(store.agent_auto_install_complete().unwrap());

        fs::remove_file(&helper).unwrap();
        assert!(!helper.exists());

        let summary = run_agent_auto_install_once(&store, &manager).unwrap();

        assert!(
            helper.exists(),
            "helper script should be restored on launch"
        );
        assert!(summary.installed.is_empty());
        assert!(summary.failed.is_empty());
        assert!(store.agent_auto_install_complete().unwrap());
    });
}

#[test]
fn run_agent_auto_install_once_marks_complete_even_when_adapter_fails() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".copet");
    let home = temp.path().join("home");
    let store = ConfigStore::new(&root);
    store.ensure_ready().unwrap();
    let claude_settings = home.join(".claude/settings.json");
    fs::create_dir_all(claude_settings.parent().unwrap()).unwrap();
    fs::write(&claude_settings, "{not valid json").unwrap();
    let manager = manager_with_fake_agent_names(&root, &home, &["claude"]);

    let summary = run_agent_auto_install_once(&store, &manager).unwrap();

    assert!(summary.installed.is_empty());
    assert_eq!(summary.failed.len(), 1);
    assert_eq!(summary.failed[0].adapter_id, "claude-code");
    assert!(store.agent_auto_install_complete().unwrap());
}

#[test]
fn startup_sync_cleans_up_retired_gemini_cli_hooks_without_touching_antigravity() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".copet");
    let home = temp.path().join("home");
    let manager = manager_with_fake_agent_names(&root, &home, &["agy"]);
    manager.install("antigravity").unwrap();

    // Simulate a legacy v1 Gemini CLI installation left on disk.
    let gemini_metadata = root.join("adapters/gemini.json");
    fs::create_dir_all(gemini_metadata.parent().unwrap()).unwrap();
    fs::write(
        &gemini_metadata,
        r#"{"adapterId":"gemini","installed":true}"#,
    )
    .unwrap();

    let gemini_settings = home.join(".gemini/settings.json");
    fs::create_dir_all(gemini_settings.parent().unwrap()).unwrap();
    fs::write(
        &gemini_settings,
        r#"{
  "theme": "dark",
  "hooks": {
    "BeforeTool": [
      {
        "matcher": "*",
        "hooks": [
          {
            "type": "command",
            "command": "if [ -f '/old/copet-hook.sh' ]; then '/old/copet-hook.sh' gemini tool.before; else echo \"{}\"; fi"
          },
          {
            "type": "command",
            "command": "echo user-gemini-hook"
          }
        ]
      }
    ]
  }
}"#,
    )
    .unwrap();

    manager.sync_installed_agents_on_startup();

    assert!(!gemini_metadata.exists(), "retired gemini metadata removed");
    let cleaned_settings = read_json(&gemini_settings);
    assert_eq!(cleaned_settings["theme"], "dark");
    assert!(!cleaned_settings.to_string().contains("copet-hook.sh"));
    assert!(cleaned_settings
        .to_string()
        .contains("echo user-gemini-hook"));

    // Antigravity's ~/.gemini/config/hooks.json must remain intact and healthy!
    let antigravity = manager.inspect("antigravity").unwrap();
    assert!(antigravity.installed && antigravity.healthy);
}

#[test]
fn startup_sync_auto_repairs_legacy_v1_hooks_while_respecting_user_disabled_hooks() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".copet");
    let home = temp.path().join("home");
    let store = ConfigStore::new(&root);
    store.ensure_ready().unwrap();
    store.set_agent_auto_install_complete(true).unwrap();

    let antigravity_hooks = home.join(".gemini/config/hooks.json");
    fs::create_dir_all(antigravity_hooks.parent().unwrap()).unwrap();
    // Write a legacy v1 Antigravity config with PostInvocation
    fs::write(
        &antigravity_hooks,
        r#"{
  "copet-antigravity": {
    "PostInvocation": [{
      "type": "command",
      "command": "if [ -f '/old/copet-hook.sh' ]; then '/old/copet-hook.sh' antigravity user.prompt; else echo \"{}\"; fi",
      "timeout": 1
    }]
  }
}"#,
    )
    .unwrap();

    let manager = manager_with_fake_agent_names(&root, &home, &[]);
    let before = manager.inspect("antigravity").unwrap();
    assert!(before.installed);
    assert!(!before.healthy);

    run_agent_auto_install_once(&store, &manager).unwrap();

    let after = manager.inspect("antigravity").unwrap();
    assert!(after.installed);
    assert!(after.healthy);
    let upgraded_json = read_json(&antigravity_hooks);
    assert!(upgraded_json["copet-antigravity"]
        .get("PreInvocation")
        .is_some());
    assert!(upgraded_json["copet-antigravity"]
        .get("PostInvocation")
        .is_none());

    // Now simulate user explicitly setting `"enabled": false` in hooks.json
    let mut disabled_json = upgraded_json;
    disabled_json["copet-antigravity"]["enabled"] = serde_json::json!(false);
    fs::write(
        &antigravity_hooks,
        serde_json::to_vec_pretty(&disabled_json).unwrap(),
    )
    .unwrap();

    let disabled_status = manager.inspect("antigravity").unwrap();
    assert!(disabled_status.installed);
    assert!(!disabled_status.healthy);

    // Startup sync must NOT overwrite explicit user disable
    run_agent_auto_install_once(&store, &manager).unwrap();
    assert_eq!(
        read_json(&antigravity_hooks)["copet-antigravity"]["enabled"],
        false
    );
}

#[test]
fn shim_gracefully_falls_back_when_copet_binary_is_missing() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".copet");
    let home = temp.path().join("home");
    let manager = manager_with_fake_agent_names(&root, &home, &["agy", "grok", "cursor"])
        .with_hook_binary(temp.path().join("nonexistent-CoPet-bin"));

    manager.install("antigravity").unwrap();

    for (agent, cli_event, expected) in [
        ("antigravity", "PreToolUse", "{\"decision\":\"allow\"}\n"),
        ("antigravity", "Stop", "{\"decision\":\"allow\"}\n"),
        ("grok", "PreToolUse", "{\"decision\":\"allow\"}\n"),
        ("cursor", "beforeSubmitPrompt", "{\"continue\":true}\n"),
        ("codex", "PreToolUse", "{}\n"),
    ] {
        let output = super::helpers::direct_helper_command(&root, &[agent, cli_event])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap()
            .wait_with_output()
            .unwrap();
        assert!(output.status.success(), "{agent} {cli_event} must exit 0");
        assert_eq!(super::helpers::normalize_stdout(&output.stdout), expected);
    }
}

#[test]
fn adapter_backups_rotate_and_cap_file_count_per_adapter() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".copet");
    let home = temp.path().join("home");
    let manager = manager_with_fake_agent_names(&root, &home, &["cursor"]);

    manager.install("cursor").unwrap();
    for _ in 0..8 {
        manager.repair("cursor").unwrap();
    }

    let backup_files = fs::read_dir(root.join("backups/cursor"))
        .unwrap()
        .flatten()
        .filter(|entry| entry.path().is_file())
        .count();
    assert!(
        backup_files <= 5,
        "expected backup rotation to cap files at <= 5, got {backup_files}"
    );
}
