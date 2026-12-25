use std::path::{Path, PathBuf};

use super::super::{
    inspect_json_hooks_status, install_json_hooks, remove_json_hooks, AdapterError, AdapterStatus,
    AgentManager, CliAdapter, HookEventSpec,
};

pub(super) static ADAPTER: ClaudeCodeAdapter = ClaudeCodeAdapter;

pub(super) struct ClaudeCodeAdapter;

const EVENTS: &[HookEventSpec] = &[
    HookEventSpec {
        cli_event: "UserPromptSubmit",
        matcher: None,
        timeout_sec: 5,
        async_exec: true,
        include_windows_command: false,
        fail_closed: None,
    },
    HookEventSpec {
        cli_event: "PreToolUse",
        matcher: Some("*"),
        timeout_sec: 5,
        async_exec: true,
        include_windows_command: false,
        fail_closed: None,
    },
    HookEventSpec {
        cli_event: "PermissionRequest",
        matcher: Some("*"),
        timeout_sec: 5,
        async_exec: true,
        include_windows_command: false,
        fail_closed: None,
    },
    HookEventSpec {
        cli_event: "PostToolUse",
        matcher: Some("*"),
        timeout_sec: 5,
        async_exec: true,
        include_windows_command: false,
        fail_closed: None,
    },
    HookEventSpec {
        cli_event: "PostToolUseFailure",
        matcher: Some("*"),
        timeout_sec: 5,
        async_exec: true,
        include_windows_command: false,
        fail_closed: None,
    },
    HookEventSpec {
        cli_event: "PostToolBatch",
        matcher: None,
        timeout_sec: 5,
        async_exec: true,
        include_windows_command: false,
        fail_closed: None,
    },
    HookEventSpec {
        cli_event: "Notification",
        matcher: Some("permission_prompt|elicitation_dialog"),
        timeout_sec: 5,
        async_exec: true,
        include_windows_command: false,
        fail_closed: None,
    },
    HookEventSpec {
        cli_event: "Elicitation",
        matcher: None,
        timeout_sec: 5,
        async_exec: true,
        include_windows_command: false,
        fail_closed: None,
    },
    HookEventSpec {
        cli_event: "Stop",
        matcher: None,
        timeout_sec: 5,
        async_exec: false,
        include_windows_command: false,
        fail_closed: None,
    },
    HookEventSpec {
        cli_event: "StopFailure",
        matcher: None,
        timeout_sec: 5,
        async_exec: false,
        include_windows_command: false,
        fail_closed: None,
    },
    HookEventSpec {
        cli_event: "Interrupt",
        matcher: None,
        timeout_sec: 3,
        async_exec: false,
        include_windows_command: false,
        fail_closed: None,
    },
];

impl CliAdapter for ClaudeCodeAdapter {
    fn id(&self) -> &'static str {
        "claude-code"
    }

    fn display_name(&self) -> &'static str {
        "Claude Code"
    }

    fn config_path(&self, home: &Path) -> PathBuf {
        home.join(".claude").join("settings.json")
    }

    fn inspect_status(
        &self,
        manager: &AgentManager,
        config_path: &Path,
    ) -> Result<AdapterStatus, AdapterError> {
        inspect_json_hooks_status(manager, config_path, self.id(), self.display_name(), EVENTS)
    }

    fn install(&self, manager: &AgentManager) -> Result<(), AdapterError> {
        install_json_hooks(
            manager,
            self.id(),
            &self.config_path(manager.home()),
            EVENTS,
        )
    }

    fn uninstall(&self, manager: &AgentManager) -> Result<(), AdapterError> {
        remove_json_hooks(manager, self.id(), &self.config_path(manager.home()))
    }

    fn executable_names(&self) -> &'static [&'static str] {
        &["claude"]
    }

    fn desktop_bundle_candidates(&self, _home: &Path, app_roots: &[PathBuf]) -> Vec<PathBuf> {
        let mut candidates = Vec::new();
        for root in app_roots {
            candidates.push(root.join("Claude.app"));
            candidates.push(root.join("AnthropicClaude").join("Claude.exe"));
            candidates.push(root.join("Programs").join("Claude").join("Claude.exe"));
        }
        candidates
    }
}
