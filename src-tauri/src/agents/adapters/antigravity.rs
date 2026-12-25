use std::{
    fs,
    path::{Path, PathBuf},
};

use serde_json::{json, Value};

use super::super::{
    is_copet_command_for_adapter, matches_expected_copet_command, platform_hook_command,
    read_json_object_optional, read_json_object_required, t3_userdata_dir, write_json_atomic,
    AdapterError, AdapterStatus, AgentManager, CliAdapter,
};

pub(super) static ADAPTER: AntigravityAdapter = AntigravityAdapter;

const HOOK_KEY: &str = "copet-antigravity";
const TIMEOUT_SEC: u64 = 3;
/// SHA-256("antigravity") used by T3 Code as the default isolated `--gemini-dir`
/// profile directory under `~/.t3/userdata/providers/antigravity/<hash>`.
const T3_DEFAULT_ANTIGRAVITY_PROFILE_HASH: &str =
    "ac0a3dfd6dddb20962cecff6ee5fe65e19d3923be20e52c5ab52ff877f7e4c32";

struct AntigravityEvent {
    cli_event: &'static str,
    matcher: Option<&'static str>,
}

const EVENTS: &[AntigravityEvent] = &[
    AntigravityEvent {
        cli_event: "PreInvocation",
        matcher: None,
    },
    AntigravityEvent {
        cli_event: "PreToolUse",
        matcher: Some("*"),
    },
    AntigravityEvent {
        cli_event: "PostToolUse",
        matcher: Some("*"),
    },
    AntigravityEvent {
        cli_event: "Stop",
        matcher: None,
    },
];

pub(super) struct AntigravityAdapter;

impl CliAdapter for AntigravityAdapter {
    fn id(&self) -> &'static str {
        "antigravity"
    }

    fn display_name(&self) -> &'static str {
        "Antigravity"
    }

    fn config_path(&self, home: &Path) -> PathBuf {
        home.join(".gemini").join("config").join("hooks.json")
    }

    fn inspect_status(
        &self,
        manager: &AgentManager,
        config_path: &Path,
    ) -> Result<AdapterStatus, AdapterError> {
        let primary_status =
            inspect_single_antigravity_hooks_file(manager, config_path, self.id())?;
        if !matches!(primary_status, AdapterStatus::Healthy) {
            return Ok(primary_status);
        }

        for t3_hooks_path in t3_antigravity_hook_paths(manager) {
            match inspect_single_antigravity_hooks_file(manager, &t3_hooks_path, self.id())? {
                AdapterStatus::Healthy => {}
                AdapterStatus::Unhealthy {
                    user_disabled: true,
                    reason,
                } => {
                    return Ok(AdapterStatus::Unhealthy {
                        reason,
                        user_disabled: true,
                    });
                }
                AdapterStatus::NotInstalled
                | AdapterStatus::Unhealthy {
                    user_disabled: false,
                    ..
                } => {
                    return Ok(AdapterStatus::Unhealthy {
                        reason:
                            "T3 Code Antigravity profile hook configuration is missing or outdated"
                                .to_string(),
                        user_disabled: false,
                    });
                }
            }
        }

        Ok(AdapterStatus::Healthy)
    }

    fn install(&self, manager: &AgentManager) -> Result<(), AdapterError> {
        let primary_path = self.config_path(manager.home());
        install_antigravity_hooks_file(manager, self.id(), &primary_path)?;

        for t3_hooks_path in t3_antigravity_hook_paths(manager) {
            install_antigravity_hooks_file(manager, self.id(), &t3_hooks_path)?;
        }
        Ok(())
    }

    fn uninstall(&self, manager: &AgentManager) -> Result<(), AdapterError> {
        let primary_path = self.config_path(manager.home());
        uninstall_antigravity_hooks_file(manager, self.id(), &primary_path)?;

        for t3_hooks_path in t3_antigravity_hook_paths(manager) {
            uninstall_antigravity_hooks_file(manager, self.id(), &t3_hooks_path)?;
        }
        Ok(())
    }

    fn executable_names(&self) -> &'static [&'static str] {
        &["agy", "antigravity"]
    }

    fn desktop_bundle_candidates(&self, _home: &Path, app_roots: &[PathBuf]) -> Vec<PathBuf> {
        let mut candidates = Vec::new();
        for root in app_roots {
            candidates.push(root.join("Antigravity.app"));
            candidates.push(root.join("Antigravity IDE.app"));
            candidates.push(
                root.join("Programs")
                    .join("Antigravity")
                    .join("Antigravity.exe"),
            );
            candidates.push(root.join("Antigravity").join("antigravity"));
        }
        candidates
    }
}

fn t3_antigravity_hook_paths(manager: &AgentManager) -> Vec<PathBuf> {
    let providers_dir = t3_userdata_dir(manager.home())
        .join("providers")
        .join("antigravity");
    let mut profile_dirs: Vec<PathBuf> = fs::read_dir(&providers_dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();

    if manager.t3_code_present() {
        let default_profile = providers_dir.join(T3_DEFAULT_ANTIGRAVITY_PROFILE_HASH);
        if !profile_dirs
            .iter()
            .any(|existing| existing == &default_profile)
        {
            profile_dirs.push(default_profile);
        }
    }

    profile_dirs.sort();
    profile_dirs
        .into_iter()
        .map(|profile_dir| profile_dir.join("config").join("hooks.json"))
        .collect()
}

fn inspect_single_antigravity_hooks_file(
    manager: &AgentManager,
    config_path: &Path,
    adapter_id: &str,
) -> Result<AdapterStatus, AdapterError> {
    let Some(value) = read_json_object_optional(config_path)? else {
        return Ok(AdapterStatus::NotInstalled);
    };
    let Some(entry) = value.get(HOOK_KEY).and_then(Value::as_object) else {
        return Ok(AdapterStatus::NotInstalled);
    };

    if !entry_has_any_copet_command(entry, adapter_id) {
        return Ok(AdapterStatus::NotInstalled);
    }

    if entry.get("enabled").and_then(Value::as_bool) == Some(false) {
        return Ok(AdapterStatus::Unhealthy {
            reason: "CoPet hook is disabled in Antigravity hooks.json".to_string(),
            user_disabled: true,
        });
    }

    if entry.get("PostInvocation").is_some() {
        return Ok(AdapterStatus::Unhealthy {
            reason: "Legacy Antigravity hook configuration needs upgrade".to_string(),
            user_disabled: false,
        });
    }

    let expected_helper = manager.expected_command_helper_path();
    let enabled_ok = entry.get("enabled").and_then(Value::as_bool) == Some(true);
    let events_ok = EVENTS.iter().all(|event| {
        entry
            .get(event.cli_event)
            .and_then(Value::as_array)
            .is_some_and(|items| event_matches_expected(items, adapter_id, event, &expected_helper))
    });

    if !enabled_ok || !events_ok {
        return Ok(AdapterStatus::Unhealthy {
            reason: "Antigravity hook configuration is incomplete or outdated".to_string(),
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

fn install_antigravity_hooks_file(
    manager: &AgentManager,
    adapter_id: &str,
    path: &Path,
) -> Result<(), AdapterError> {
    manager.backup_file(adapter_id, path)?;
    let mut value = read_json_object_optional(path)?.unwrap_or_else(|| json!({}));
    install_antigravity_hook_entry(&mut value, adapter_id, manager, path)?;
    write_json_atomic(path, &value)
}

fn uninstall_antigravity_hooks_file(
    manager: &AgentManager,
    adapter_id: &str,
    path: &Path,
) -> Result<(), AdapterError> {
    if !path.exists() {
        return Ok(());
    }

    manager.backup_file(adapter_id, path)?;
    let mut value = read_json_object_required(path)?;
    if let Some(object) = value.as_object_mut() {
        object.remove(HOOK_KEY);
    }
    write_json_atomic(path, &value)
}

fn install_antigravity_hook_entry(
    value: &mut Value,
    adapter_id: &str,
    manager: &AgentManager,
    path: &Path,
) -> Result<(), AdapterError> {
    let object = value
        .as_object_mut()
        .ok_or_else(|| AdapterError::InvalidJson(path.to_path_buf()))?;
    object.insert(
        HOOK_KEY.to_string(),
        antigravity_hook_entry(adapter_id, manager),
    );
    Ok(())
}

fn antigravity_hook_entry(adapter_id: &str, manager: &AgentManager) -> Value {
    let mut entry = serde_json::Map::new();
    entry.insert("enabled".to_string(), json!(true));

    for event in EVENTS {
        let command = platform_hook_command(manager, adapter_id, event.cli_event);
        let handler = json!({
            "type": "command",
            "command": command,
            "timeout": TIMEOUT_SEC
        });

        let value = if let Some(matcher) = event.matcher {
            json!([{
                "matcher": matcher,
                "hooks": [handler]
            }])
        } else {
            json!([handler])
        };

        entry.insert(event.cli_event.to_string(), value);
    }

    Value::Object(entry)
}

fn entry_has_any_copet_command(entry: &serde_json::Map<String, Value>, adapter_id: &str) -> bool {
    entry.values().any(|items| {
        items.as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item.get("command")
                    .and_then(Value::as_str)
                    .is_some_and(|cmd| is_copet_command_for_adapter(cmd, adapter_id))
                    || item
                        .get("hooks")
                        .and_then(Value::as_array)
                        .is_some_and(|handlers| {
                            handlers.iter().any(|handler| {
                                handler
                                    .get("command")
                                    .and_then(Value::as_str)
                                    .is_some_and(|cmd| {
                                        is_copet_command_for_adapter(cmd, adapter_id)
                                    })
                            })
                        })
            })
        })
    })
}

fn event_matches_expected(
    items: &[Value],
    adapter_id: &str,
    event: &AntigravityEvent,
    expected_helper: &Path,
) -> bool {
    if let Some(expected_matcher) = event.matcher {
        return items.iter().any(|group| {
            group.get("matcher").and_then(Value::as_str) == Some(expected_matcher)
                && group
                    .get("hooks")
                    .and_then(Value::as_array)
                    .is_some_and(|handlers| {
                        handlers.iter().any(|handler| {
                            handler_matches_expected(
                                handler,
                                adapter_id,
                                event.cli_event,
                                expected_helper,
                            )
                        })
                    })
        });
    }

    items.iter().any(|handler| {
        handler_matches_expected(handler, adapter_id, event.cli_event, expected_helper)
    })
}

fn handler_matches_expected(
    handler: &Value,
    adapter_id: &str,
    cli_event: &str,
    expected_helper: &Path,
) -> bool {
    handler.get("type").and_then(Value::as_str) == Some("command")
        && handler.get("timeout").and_then(Value::as_u64) == Some(TIMEOUT_SEC)
        && handler
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(|command| {
                matches_expected_copet_command(command, adapter_id, cli_event, expected_helper)
            })
}
