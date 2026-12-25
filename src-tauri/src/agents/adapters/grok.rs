use std::{
    env, fs,
    path::{Path, PathBuf},
};

use serde_json::{json, Value};

use super::super::{
    inspect_json_hooks_status, platform_hook_command, read_json_object_optional, write_json_atomic,
    AdapterError, AdapterStatus, AgentManager, CliAdapter, HookEventSpec,
};

pub(super) static ADAPTER: GrokBuildAdapter = GrokBuildAdapter;

pub(super) struct GrokBuildAdapter;

const EVENTS: &[HookEventSpec] = &[
    HookEventSpec {
        cli_event: "UserPromptSubmit",
        matcher: None,
        timeout_sec: 3,
        async_exec: false,
        include_windows_command: false,
        fail_closed: Some(false),
    },
    HookEventSpec {
        cli_event: "PreToolUse",
        matcher: None,
        timeout_sec: 3,
        async_exec: false,
        include_windows_command: false,
        fail_closed: Some(false),
    },
    HookEventSpec {
        cli_event: "PostToolUse",
        matcher: None,
        timeout_sec: 3,
        async_exec: false,
        include_windows_command: false,
        fail_closed: Some(false),
    },
    HookEventSpec {
        cli_event: "PostToolUseFailure",
        matcher: None,
        timeout_sec: 3,
        async_exec: false,
        include_windows_command: false,
        fail_closed: Some(false),
    },
    HookEventSpec {
        cli_event: "Notification",
        matcher: Some("permission_prompt|elicitation_dialog"),
        timeout_sec: 3,
        async_exec: false,
        include_windows_command: false,
        fail_closed: Some(false),
    },
    HookEventSpec {
        cli_event: "Stop",
        matcher: None,
        timeout_sec: 3,
        async_exec: false,
        include_windows_command: false,
        fail_closed: Some(false),
    },
    HookEventSpec {
        cli_event: "StopFailure",
        matcher: None,
        timeout_sec: 3,
        async_exec: false,
        include_windows_command: false,
        fail_closed: Some(false),
    },
    HookEventSpec {
        cli_event: "StopCancelled",
        matcher: None,
        timeout_sec: 3,
        async_exec: false,
        include_windows_command: false,
        fail_closed: Some(false),
    },
    HookEventSpec {
        cli_event: "SessionEnd",
        matcher: None,
        timeout_sec: 2,
        async_exec: false,
        include_windows_command: false,
        fail_closed: Some(false),
    },
];

impl CliAdapter for GrokBuildAdapter {
    fn id(&self) -> &'static str {
        "grok"
    }

    fn display_name(&self) -> &'static str {
        "Grok Build"
    }

    fn config_path(&self, home: &Path) -> PathBuf {
        grok_home(home).join("hooks").join("copet.json")
    }

    fn inspect_status(
        &self,
        manager: &AgentManager,
        config_path: &Path,
    ) -> Result<AdapterStatus, AdapterError> {
        inspect_json_hooks_status(manager, config_path, self.id(), self.display_name(), EVENTS)
    }

    fn install(&self, manager: &AgentManager) -> Result<(), AdapterError> {
        let path = self.config_path(manager.home());
        let _ = read_json_object_optional(&path)?;
        manager.backup_file(self.id(), &path)?;
        write_json_atomic(&path, &grok_hooks_file(self.id(), manager))
    }

    fn uninstall(&self, manager: &AgentManager) -> Result<(), AdapterError> {
        let path = self.config_path(manager.home());
        if !path.exists() {
            return Ok(());
        }

        manager.backup_file(self.id(), &path)?;
        fs::remove_file(path)?;
        Ok(())
    }

    fn executable_names(&self) -> &'static [&'static str] {
        &["grok"]
    }

    fn desktop_bundle_candidates(&self, _home: &Path, app_roots: &[PathBuf]) -> Vec<PathBuf> {
        let mut candidates = Vec::new();
        for root in app_roots {
            candidates.push(root.join("Grok Build.app"));
            candidates.push(
                root.join("Programs")
                    .join("Grok Build")
                    .join("Grok Build.exe"),
            );
            candidates.push(root.join("GrokBuild").join("Grok Build.exe"));
            candidates.push(root.join("Grok Build").join("grok-build"));
        }
        candidates
    }
}

fn grok_home(home: &Path) -> PathBuf {
    env::var_os("GROK_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".grok"))
}

fn grok_hooks_file(adapter_id: &str, manager: &AgentManager) -> Value {
    let mut hooks = serde_json::Map::new();

    for event in EVENTS {
        let handler = json!({
            "type": "command",
            "command": platform_hook_command(manager, adapter_id, event.cli_event),
            "timeout": event.timeout_sec,
            "failClosed": false
        });
        let mut group = serde_json::Map::new();
        if let Some(matcher) = event.matcher {
            group.insert("matcher".to_string(), json!(matcher));
        }
        group.insert("hooks".to_string(), json!([handler]));
        hooks.insert(event.cli_event.to_string(), json!([Value::Object(group)]));
    }

    json!({
        "hooks": Value::Object(hooks)
    })
}
