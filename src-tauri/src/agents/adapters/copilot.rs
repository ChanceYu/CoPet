use std::{
    env, fs,
    path::{Path, PathBuf},
};

use serde_json::{json, Value};

use super::super::{
    is_copet_command_for_adapter, matches_expected_copet_command_with_format,
    powershell_hook_command, read_json_object_optional, unix_hook_command, write_json_atomic,
    AdapterError, AdapterStatus, AgentManager, CliAdapter, CopetCommandFormat,
};

pub(super) static ADAPTER: CopilotCliAdapter = CopilotCliAdapter;

const TIMEOUT_SEC: u64 = 3;

const EVENTS: &[&str] = &[
    "userPromptSubmitted",
    "preToolUse",
    "postToolUse",
    "agentStop",
    "errorOccurred",
];

pub(super) struct CopilotCliAdapter;

impl CliAdapter for CopilotCliAdapter {
    fn id(&self) -> &'static str {
        "copilot"
    }

    fn display_name(&self) -> &'static str {
        "Copilot CLI"
    }

    fn config_path(&self, home: &Path) -> PathBuf {
        copilot_home(home).join("hooks").join("copet.json")
    }

    fn inspect_status(
        &self,
        manager: &AgentManager,
        config_path: &Path,
    ) -> Result<AdapterStatus, AdapterError> {
        let Some(value) = read_json_object_optional(config_path)? else {
            return Ok(AdapterStatus::NotInstalled);
        };
        let Some(hooks) = value.get("hooks").and_then(Value::as_object) else {
            return Ok(AdapterStatus::NotInstalled);
        };

        let any_copet = hooks.values().any(|entries| {
            entries.as_array().is_some_and(|entries| {
                entries.iter().any(|entry| {
                    entry
                        .get("bash")
                        .and_then(Value::as_str)
                        .is_some_and(|cmd| is_copet_command_for_adapter(cmd, self.id()))
                        || entry
                            .get("powershell")
                            .and_then(Value::as_str)
                            .is_some_and(|cmd| is_copet_command_for_adapter(cmd, self.id()))
                })
            })
        });

        if !any_copet {
            return Ok(AdapterStatus::NotInstalled);
        }

        let sh_helper = manager.helper_path();
        let ps1_helper = manager.helper_ps1_path();
        let all_match = value.get("version").and_then(Value::as_u64) == Some(1)
            && hooks.len() == EVENTS.len()
            && EVENTS.iter().all(|cli_event| {
                hooks
                    .get(*cli_event)
                    .and_then(Value::as_array)
                    .is_some_and(|entries| {
                        entries.iter().any(|entry| {
                            hook_entry_matches_event(
                                entry,
                                self.id(),
                                cli_event,
                                &sh_helper,
                                &ps1_helper,
                            )
                        })
                    })
            });

        if !all_match {
            return Ok(AdapterStatus::Unhealthy {
                reason: "Copilot CLI hook configuration is incomplete or outdated".to_string(),
                user_disabled: false,
            });
        }

        if !manager.shims_exist() {
            return Ok(AdapterStatus::Unhealthy {
                reason: "CoPet hook shim script is missing".to_string(),
                user_disabled: false,
            });
        }

        Ok(AdapterStatus::Healthy)
    }

    fn install(&self, manager: &AgentManager) -> Result<(), AdapterError> {
        let path = self.config_path(manager.home());
        let _ = read_json_object_optional(&path)?;
        manager.backup_file(self.id(), &path)?;
        write_json_atomic(&path, &copilot_hooks_file(self.id(), manager))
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
        &["copilot"]
    }
}

fn copilot_home(home: &Path) -> PathBuf {
    env::var_os("COPILOT_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".copilot"))
}

fn copilot_hooks_file(adapter_id: &str, manager: &AgentManager) -> Value {
    let mut hooks = serde_json::Map::new();
    let sh_helper = manager.helper_path();
    let ps1_helper = manager.helper_ps1_path();

    for cli_event in EVENTS {
        hooks.insert(
            (*cli_event).to_string(),
            json!([{
                "type": "command",
                "bash": unix_hook_command(adapter_id, &sh_helper, cli_event),
                "powershell": powershell_hook_command(adapter_id, &ps1_helper, cli_event),
                "timeoutSec": TIMEOUT_SEC
            }]),
        );
    }

    json!({
        "version": 1,
        "hooks": hooks
    })
}

fn hook_entry_matches_event(
    entry: &Value,
    adapter_id: &str,
    cli_event: &str,
    expected_sh_helper: &Path,
    expected_ps1_helper: &Path,
) -> bool {
    entry.get("type").and_then(Value::as_str) == Some("command")
        && entry.get("timeoutSec").and_then(Value::as_u64) == Some(TIMEOUT_SEC)
        && entry
            .get("bash")
            .and_then(Value::as_str)
            .is_some_and(|command| {
                matches_expected_copet_command_with_format(
                    command,
                    adapter_id,
                    cli_event,
                    expected_sh_helper,
                    CopetCommandFormat::UnixSh,
                )
            })
        && entry
            .get("powershell")
            .and_then(Value::as_str)
            .is_some_and(|command| {
                matches_expected_copet_command_with_format(
                    command,
                    adapter_id,
                    cli_event,
                    expected_ps1_helper,
                    CopetCommandFormat::PowerShellInline,
                )
            })
}
