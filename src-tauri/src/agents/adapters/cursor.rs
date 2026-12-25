use std::path::{Path, PathBuf};

use serde_json::{json, Value};

#[cfg(windows)]
use super::super::powershell_hook_command;
#[cfg(not(windows))]
use super::super::unix_hook_command;
use super::super::{
    is_copet_command_for_adapter, matches_expected_copet_command, read_json_object_optional,
    read_json_object_required, write_json_atomic, AdapterError, AdapterStatus, AgentManager,
    CliAdapter,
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
        cursor_hooks_config_path(home)
    }

    fn inspect_status(
        &self,
        manager: &AgentManager,
        config_path: &Path,
    ) -> Result<AdapterStatus, AdapterError> {
        inspect_cursor_tagged_hooks(manager, config_path, self.id(), "Cursor")
    }

    fn install(&self, manager: &AgentManager) -> Result<(), AdapterError> {
        let path = self.config_path(manager.home());
        install_cursor_tagged_hooks(manager, self.id(), self.id(), &path)
    }

    fn uninstall(&self, manager: &AgentManager) -> Result<(), AdapterError> {
        let path = self.config_path(manager.home());
        uninstall_cursor_tagged_hooks(manager, self.id(), self.id(), &path)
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

pub(super) fn cursor_hooks_config_path(home: &Path) -> PathBuf {
    home.join(".cursor").join("hooks.json")
}

fn cursor_expected_helper_path(manager: &AgentManager) -> PathBuf {
    #[cfg(windows)]
    {
        manager.helper_ps1_path()
    }
    #[cfg(not(windows))]
    {
        manager.helper_path()
    }
}

fn cursor_platform_hook_command(
    manager: &AgentManager,
    hook_adapter_tag: &str,
    cli_event: &str,
) -> String {
    #[cfg(windows)]
    {
        powershell_hook_command(hook_adapter_tag, &manager.helper_ps1_path(), cli_event)
    }
    #[cfg(not(windows))]
    {
        unix_hook_command(hook_adapter_tag, &manager.helper_path(), cli_event)
    }
}

pub(super) fn inspect_cursor_tagged_hooks(
    manager: &AgentManager,
    config_path: &Path,
    hook_adapter_tag: &str,
    label: &str,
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
                        .is_some_and(|cmd| is_copet_command_for_adapter(cmd, hook_adapter_tag))
                })
            })
    });
    if !any_copet {
        return Ok(AdapterStatus::NotInstalled);
    }

    let expected_helper = cursor_expected_helper_path(manager);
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
                            && entry
                                .get("command")
                                .and_then(Value::as_str)
                                .is_some_and(|command| {
                                    matches_expected_copet_command(
                                        command,
                                        hook_adapter_tag,
                                        cli_event,
                                        &expected_helper,
                                    )
                                })
                    })
                })
        });

    if !all_match {
        return Ok(AdapterStatus::Unhealthy {
            reason: format!("{label} hook configuration is incomplete or outdated"),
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

pub(super) fn install_cursor_tagged_hooks(
    manager: &AgentManager,
    backup_owner_id: &str,
    hook_adapter_tag: &str,
    path: &Path,
) -> Result<(), AdapterError> {
    manager.backup_file(backup_owner_id, path)?;
    let mut value = read_json_object_optional(path)?.unwrap_or_else(|| json!({}));
    install_cursor_hooks(&mut value, hook_adapter_tag, manager, path)?;
    write_json_atomic(path, &value)
}

pub(super) fn uninstall_cursor_tagged_hooks(
    manager: &AgentManager,
    backup_owner_id: &str,
    hook_adapter_tag: &str,
    path: &Path,
) -> Result<(), AdapterError> {
    if !path.exists() {
        return Ok(());
    }

    manager.backup_file(backup_owner_id, path)?;
    let mut value = read_json_object_required(path)?;
    remove_cursor_hooks(&mut value, hook_adapter_tag, path)?;
    write_json_atomic(path, &value)
}

fn install_cursor_hooks(
    value: &mut Value,
    hook_adapter_tag: &str,
    manager: &AgentManager,
    path: &Path,
) -> Result<(), AdapterError> {
    let object = value
        .as_object_mut()
        .ok_or_else(|| AdapterError::InvalidJson(path.to_path_buf()))?;
    object.entry("version").or_insert_with(|| json!(1));
    remove_cursor_hooks(value, hook_adapter_tag, path)?;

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
                "command": cursor_platform_hook_command(manager, hook_adapter_tag, cli_event),
                "timeout": TIMEOUT_SEC,
                "failClosed": false
            }));
    }

    Ok(())
}

fn remove_cursor_hooks(
    value: &mut Value,
    hook_adapter_tag: &str,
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
                .is_some_and(|command| is_copet_command_for_adapter(command, hook_adapter_tag))
        });
    }

    Ok(())
}
