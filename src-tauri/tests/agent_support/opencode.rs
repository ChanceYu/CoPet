use super::helpers::{
    copet_test_binary, manager_with_fake_agents, read_json, with_opencode_config_dir,
};
use copet_lib::agents::AgentManager;
use std::fs;

#[test]
fn opencode_v2_install_and_uninstall_manage_plugin_directory_without_touching_opencode_json() {
    with_opencode_config_dir(|opencode_config_dir| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let manager = manager_with_fake_agents(&root, &home);
        let plugin_index = opencode_config_dir.join("plugins/copet/index.js");
        let plugin_marker = opencode_config_dir.join("plugins/copet/.copet-managed.json");
        let config = opencode_config_dir.join("opencode.json");

        let installed = manager.install("opencode").unwrap();
        assert!(installed.adapter.installed);
        assert!(installed.adapter.healthy);
        assert!(plugin_index.is_file());
        assert_eq!(read_json(&plugin_marker)["managed"], true);
        assert!(
            !config.exists(),
            "OpenCode V2 auto-discovers plugins/copet/ and must not create opencode.json"
        );

        let source = fs::read_to_string(&plugin_index).unwrap();
        assert!(source.contains("copet-managed-hook"));
        assert!(source.contains("id: \"copet\""));
        assert!(source.contains("async setup(ctx)"));
        assert!(source.contains("ctx.session.hook(\"prompt\""));
        assert!(source.contains("ctx.session.hook(\"context\""));
        assert!(source.contains("ctx.tool.hook(\"execute.before\""));
        assert!(source.contains("ctx.tool.hook(\"execute.after\""));
        assert!(source.contains("ctx.permission.hook(\"evaluate\""));
        assert!(source.contains("ctx.event.subscribe"));
        assert!(source.contains("LOOPBACK_HOSTS"));
        assert!(source.contains("node:http"));
        assert!(!source.contains("fetch("));

        let uninstalled = manager.uninstall("opencode").unwrap();
        assert!(!uninstalled.adapter.installed);
        assert!(!opencode_config_dir.join("plugins/copet").exists());
    });
}

#[test]
fn opencode_migrates_legacy_v1_plugin_file_and_cleans_deprecated_plugin_key() {
    with_opencode_config_dir(|opencode_config_dir| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let manager = manager_with_fake_agents(&root, &home);

        let legacy_plugin = opencode_config_dir.join("plugins/copet.js");
        fs::create_dir_all(legacy_plugin.parent().unwrap()).unwrap();
        fs::write(
            &legacy_plugin,
            "// copet-managed-hook\nexport const CoPetPlugin = () => ({});\n",
        )
        .unwrap();
        let config = opencode_config_dir.join("opencode.json");
        fs::write(
            &config,
            r#"{"$schema":"https://opencode.ai/config.json","plugin":["@scope/existing","./plugins/copet.js"]}"#,
        )
        .unwrap();

        let status = manager.inspect("opencode").unwrap();
        assert!(status.installed);
        assert!(!status.healthy);

        let repaired = manager.repair("opencode").unwrap();
        assert!(repaired.adapter.installed);
        assert!(repaired.adapter.healthy);
        assert!(
            !legacy_plugin.exists(),
            "legacy V1 single-file plugin removed"
        );
        assert!(opencode_config_dir.join("plugins/copet/index.js").is_file());

        let cleaned = read_json(&config);
        let plugins = cleaned["plugin"].as_array().unwrap();
        assert_eq!(plugins, &[serde_json::json!("@scope/existing")]);
    });
}

#[test]
fn opencode_detects_desktop_app_bundle_and_official_user_bin() {
    with_opencode_config_dir(|opencode_config_dir| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let opencode_bin = home.join(".opencode/bin");
        fs::create_dir_all(&opencode_bin).unwrap();
        let opencode = opencode_bin.join("opencode");
        fs::write(&opencode, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&opencode).unwrap().permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&opencode, permissions).unwrap();
        }
        let manager = AgentManager::new_with_executable_search_paths(&root, &home, Vec::new())
            .with_hook_binary(copet_test_binary());

        let result = manager.install("opencode").unwrap();
        assert!(result.adapter.installed);
        assert!(opencode_config_dir.join("plugins/copet/index.js").exists());
    });

    with_opencode_config_dir(|_opencode_config_dir| {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join(".copet");
        let apps = temp.path().join("Apps");
        fs::create_dir_all(apps.join("OpenCode.app")).unwrap();
        let manager =
            AgentManager::new_with_exact_executable_search_paths(&root, &home, Vec::new())
                .with_app_search_roots(vec![apps])
                .with_hook_binary(copet_test_binary());

        assert!(manager.install("opencode").unwrap().adapter.healthy);
    });
}
