use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::super::{
    is_copet_command_for_adapter, matches_expected_copet_command, platform_hook_command,
    read_json_object_optional, read_json_object_required, write_json_atomic, AdapterError,
    AdapterStatus, AgentManager, CliAdapter,
};

pub(super) static ADAPTER: CursorAdapter = CursorAdapter;

const TIMEOUT_SEC: u64 = 3;

const EVENTS: &[&str] = &[
    "beforeSubmitPrompt",
    "preToolUse",
    "postToolUse",
    "postToolUseFailure",
    "stop",
    "sessionEnd",
];

pub(super) struct CursorAdapter;

impl CliAdapter for CursorAdapter {
    fn id(&self) -> &'static str {
        "cursor"
    }

    fn display_name(&self) -> &'static str {
        "Cursor"
    }

    fn config_path(&self, home: &Path) -> PathBuf {
        home.join(".cursor").join("hooks.json")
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

        let any_copet = EVENTS.iter().any(|cli_event| {
            hooks
                .get(*cli_event)
                .and_then(Value::as_array)
                .is_some_and(|entries| {
                    entries.iter().any(|entry| {
                        entry
                            .get("command")
                            .and_then(Value::as_str)
                            .is_some_and(|cmd| is_copet_command_for_adapter(cmd, self.id()))
                    })
                })
        });
        if !any_copet {
            return Ok(AdapterStatus::NotInstalled);
        }

        let expected_helper = manager.expected_command_helper_path();
        let all_match = value.get("version").and_then(Value::as_u64) == Some(1)
            && EVENTS.iter().all(|cli_event| {
                hooks
                    .get(*cli_event)
                    .and_then(Value::as_array)
                    .is_some_and(|entries| {
                        entries.iter().any(|entry| {
                            entry.get("type").and_then(Value::as_str) == Some("command")
                                && entry.get("timeout").and_then(Value::as_u64) == Some(TIMEOUT_SEC)
                                && entry.get("failClosed").and_then(Value::as_bool) == Some(false)
                                && entry.get("command").and_then(Value::as_str).is_some_and(
                                    |command| {
                                        matches_expected_copet_command(
                                            command,
                                            self.id(),
                                            cli_event,
                                            &expected_helper,
                                        )
                                    },
                                )
                        })
                    })
            });

        if !all_match {
            return Ok(AdapterStatus::Unhealthy {
                reason: "Cursor hook configuration is incomplete or outdated".to_string(),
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
        manager.backup_file(self.id(), &path)?;
        let mut value = read_json_object_optional(&path)?.unwrap_or_else(|| json!({}));
        install_cursor_hooks(&mut value, self.id(), manager, &path)?;
        write_json_atomic(&path, &value)
    }

    fn uninstall(&self, manager: &AgentManager) -> Result<(), AdapterError> {
        let path = self.config_path(manager.home());
        if !path.exists() {
            return Ok(());
        }

        manager.backup_file(self.id(), &path)?;
        let mut value = read_json_object_required(&path)?;
        remove_cursor_hooks(&mut value, self.id(), &path)?;
        write_json_atomic(&path, &value)
    }

    fn executable_names(&self) -> &'static [&'static str] {
        &["cursor-agent", "cursor"]
    }

    fn desktop_bundle_candidates(&self, _home: &Path, app_roots: &[PathBuf]) -> Vec<PathBuf> {
        let mut candidates = Vec::new();
        for root in app_roots {
            candidates.push(root.join("Cursor.app"));
            candidates.push(root.join("Programs").join("cursor").join("Cursor.exe"));
            candidates.push(root.join("Programs").join("Cursor").join("Cursor.exe"));
            candidates.push(root.join("Cursor").join("cursor"));
        }
        candidates
    }
}

fn install_cursor_hooks(
    value: &mut Value,
    adapter_id: &str,
    manager: &AgentManager,
    path: &Path,
) -> Result<(), AdapterError> {
    let object = value
        .as_object_mut()
        .ok_or_else(|| AdapterError::InvalidJson(path.to_path_buf()))?;
    object.entry("version").or_insert_with(|| json!(1));
    remove_cursor_hooks(value, adapter_id, path)?;

    let object = value
        .as_object_mut()
        .ok_or_else(|| AdapterError::InvalidJson(path.to_path_buf()))?;
    let hooks = object.entry("hooks").or_insert_with(|| json!({}));
    let hooks_object = hooks
        .as_object_mut()
        .ok_or_else(|| AdapterError::InvalidJson(path.to_path_buf()))?;

    for cli_event in EVENTS {
        hooks_object
            .entry(*cli_event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or_else(|| AdapterError::InvalidJson(path.to_path_buf()))?
            .push(json!({
                "type": "command",
                "command": platform_hook_command(manager, adapter_id, cli_event),
                "timeout": TIMEOUT_SEC,
                "failClosed": false
            }));
    }

    Ok(())
}

fn remove_cursor_hooks(
    value: &mut Value,
    adapter_id: &str,
    path: &Path,
) -> Result<(), AdapterError> {
    let Some(hooks) = value.get_mut("hooks") else {
        return Ok(());
    };
    let hooks = hooks
        .as_object_mut()
        .ok_or_else(|| AdapterError::InvalidJson(path.to_path_buf()))?;

    for cli_event in EVENTS {
        let Some(entries) = hooks.get_mut(*cli_event) else {
            continue;
        };
        let entries = entries
            .as_array_mut()
            .ok_or_else(|| AdapterError::InvalidJson(path.to_path_buf()))?;
        entries.retain(|entry| {
            !entry
                .get("command")
                .and_then(Value::as_str)
                .is_some_and(|command| is_copet_command_for_adapter(command, adapter_id))
        });
    }

    Ok(())
}
