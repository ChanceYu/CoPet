use std::{
    collections::HashSet,
    env, fs,
    path::{Path, PathBuf},
};

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use toml_edit::{value, DocumentMut, Item, Table};

use super::super::{
    handler_is_copet_owned, inspect_json_hooks_status, install_json_hooks,
    read_json_object_optional, remove_json_hooks, t3_userdata_dir, write_atomic, AdapterError,
    AdapterStatus, AgentManager, CliAdapter, HookEventSpec,
};

pub(super) static ADAPTER: CodexCliAdapter = CodexCliAdapter;

pub(super) struct CodexCliAdapter;

const EVENTS: &[HookEventSpec] = &[
    HookEventSpec {
        cli_event: "UserPromptSubmit",
        matcher: None,
        timeout_sec: 5,
        async_exec: true,
        include_windows_command: true,
        fail_closed: None,
    },
    HookEventSpec {
        cli_event: "PreModelRequest",
        matcher: None,
        timeout_sec: 5,
        async_exec: true,
        include_windows_command: true,
        fail_closed: None,
    },
    HookEventSpec {
        cli_event: "PostModelRequest",
        matcher: None,
        timeout_sec: 5,
        async_exec: true,
        include_windows_command: true,
        fail_closed: None,
    },
    HookEventSpec {
        cli_event: "PreToolUse",
        matcher: Some("*"),
        timeout_sec: 5,
        async_exec: true,
        include_windows_command: true,
        fail_closed: None,
    },
    HookEventSpec {
        cli_event: "PermissionRequest",
        matcher: Some("*"),
        timeout_sec: 5,
        async_exec: true,
        include_windows_command: true,
        fail_closed: None,
    },
    HookEventSpec {
        cli_event: "PostToolUse",
        matcher: Some("*"),
        timeout_sec: 5,
        async_exec: true,
        include_windows_command: true,
        fail_closed: None,
    },
    HookEventSpec {
        cli_event: "Stop",
        matcher: None,
        timeout_sec: 5,
        async_exec: false,
        include_windows_command: true,
        fail_closed: None,
    },
    HookEventSpec {
        cli_event: "Interrupt",
        matcher: None,
        timeout_sec: 3,
        async_exec: false,
        include_windows_command: true,
        fail_closed: None,
    },
];

impl CliAdapter for CodexCliAdapter {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn display_name(&self) -> &'static str {
        "Codex"
    }

    fn config_path(&self, home: &Path) -> PathBuf {
        codex_home(home).join("hooks.json")
    }

    fn inspect_status(
        &self,
        manager: &AgentManager,
        config_path: &Path,
    ) -> Result<AdapterStatus, AdapterError> {
        let primary_dir = codex_home(manager.home());
        let primary_status = inspect_codex_dir(manager, &primary_dir, config_path)?;
        if !matches!(primary_status, AdapterStatus::Healthy) {
            return Ok(primary_status);
        }

        for shadow_dir in t3_codex_shadow_homes(manager.home()) {
            let shadow_hooks = shadow_dir.join("hooks.json");
            match inspect_codex_dir(manager, &shadow_dir, &shadow_hooks)? {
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
                        reason: "T3 Code Codex instance hook configuration is missing or outdated"
                            .to_string(),
                        user_disabled: false,
                    });
                }
            }
        }

        Ok(AdapterStatus::Healthy)
    }

    fn install(&self, manager: &AgentManager) -> Result<(), AdapterError> {
        let primary_dir = codex_home(manager.home());
        install_codex_dir(manager, self.id(), &primary_dir)?;

        for shadow_dir in t3_codex_shadow_homes(manager.home()) {
            install_codex_dir(manager, self.id(), &shadow_dir)?;
        }
        Ok(())
    }

    fn uninstall(&self, manager: &AgentManager) -> Result<(), AdapterError> {
        let primary_dir = codex_home(manager.home());
        uninstall_codex_dir(manager, self.id(), &primary_dir)?;

        for shadow_dir in t3_codex_shadow_homes(manager.home()) {
            uninstall_codex_dir(manager, self.id(), &shadow_dir)?;
        }
        Ok(())
    }

    fn executable_names(&self) -> &'static [&'static str] {
        &["codex"]
    }

    fn desktop_bundle_candidates(&self, _home: &Path, app_roots: &[PathBuf]) -> Vec<PathBuf> {
        let mut candidates = Vec::new();
        for root in app_roots {
            candidates.push(root.join("Codex.app"));
            candidates.push(
                root.join("ChatGPT.app")
                    .join("Contents/Resources/codex-cli/bin/codex"),
            );
            candidates.push(
                root.join("ChatGPT.app")
                    .join("Contents/Resources/codex-cli/CodexCLI.app"),
            );
            candidates.push(root.join("Programs").join("Codex").join("Codex.exe"));
            candidates.push(
                root.join("Programs")
                    .join("ChatGPT")
                    .join("resources/codex-cli/bin/codex.exe"),
            );
        }
        candidates
    }
}

fn codex_home(home: &Path) -> PathBuf {
    env::var_os("CODEX_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"))
}

fn t3_codex_shadow_homes(home: &Path) -> Vec<PathBuf> {
    let providers_dir = t3_userdata_dir(home).join("providers").join("codex");
    let mut dirs: Vec<PathBuf> = fs::read_dir(&providers_dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path().join("shadow"))
        .filter(|shadow| shadow.is_dir())
        .collect();
    dirs.sort();
    dirs
}

fn inspect_codex_dir(
    manager: &AgentManager,
    codex_dir: &Path,
    hooks_path: &Path,
) -> Result<AdapterStatus, AdapterError> {
    let base_status = inspect_json_hooks_status(manager, hooks_path, "codex", "Codex", EVENTS)?;
    if !matches!(base_status, AdapterStatus::Healthy) {
        return Ok(base_status);
    }
    inspect_codex_config_toml_status_at(&codex_dir.join("config.toml"), hooks_path)
}

fn install_codex_dir(
    manager: &AgentManager,
    adapter_id: &str,
    codex_dir: &Path,
) -> Result<(), AdapterError> {
    let hooks_path = codex_dir.join("hooks.json");
    let previous_keys = collect_copet_state_keys_from_file(&hooks_path);
    install_json_hooks(manager, adapter_id, &hooks_path, EVENTS)?;

    let config_path = codex_dir.join("config.toml");
    manager.backup_file(adapter_id, &config_path)?;
    update_codex_config_toml_at(&config_path, |document, toml_path| {
        remove_specific_trusted_hashes(document, &previous_keys);
        set_features_hooks_true(document, toml_path)?;
        apply_trusted_hashes(document, &hooks_path, toml_path)
    })
}

fn uninstall_codex_dir(
    manager: &AgentManager,
    adapter_id: &str,
    codex_dir: &Path,
) -> Result<(), AdapterError> {
    let hooks_path = codex_dir.join("hooks.json");
    let previous_keys = collect_copet_state_keys_from_file(&hooks_path);
    remove_json_hooks(manager, adapter_id, &hooks_path)?;

    let config_path = codex_dir.join("config.toml");
    if !config_path.exists() {
        return Ok(());
    }
    manager.backup_file(adapter_id, &config_path)?;
    update_codex_config_toml_at(&config_path, |document, _toml_path| {
        remove_specific_trusted_hashes(document, &previous_keys);
        Ok(())
    })
}

fn update_codex_config_toml_at<F>(path: &Path, update: F) -> Result<(), AdapterError>
where
    F: FnOnce(&mut DocumentMut, &Path) -> Result<(), AdapterError>,
{
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    let mut document = if content.is_empty() {
        DocumentMut::new()
    } else {
        content
            .parse::<DocumentMut>()
            .map_err(|_| AdapterError::InvalidToml(path.to_path_buf()))?
    };
    update(&mut document, path)?;
    let next = document.to_string();
    if next != content {
        write_atomic(path, next.as_bytes())?;
    }
    Ok(())
}

fn set_features_hooks_true(
    document: &mut DocumentMut,
    config_path: &Path,
) -> Result<(), AdapterError> {
    let features = document
        .entry("features")
        .or_insert_with(|| Item::Table(Table::new()))
        .as_table_mut()
        .ok_or_else(|| AdapterError::InvalidToml(config_path.to_path_buf()))?;
    features.insert("hooks", value(true));
    features.remove("codex_hooks");
    Ok(())
}

struct CoPetCodexHandler<'a> {
    event_label: &'a str,
    matcher: Option<&'a str>,
    command: &'a str,
    command_windows: Option<&'a str>,
    timeout_sec: u64,
    async_exec: bool,
    status_message: Option<&'a str>,
}

#[derive(Serialize)]
struct NormalizedHookIdentity<'a> {
    event_name: &'a str,
    #[serde(flatten)]
    group: VendoredMatcherGroup<'a>,
}

#[derive(Serialize)]
struct VendoredMatcherGroup<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    matcher: Option<&'a str>,
    hooks: [VendoredHookHandlerConfig<'a>; 1],
}

#[derive(Serialize)]
#[serde(tag = "type")]
enum VendoredHookHandlerConfig<'a> {
    #[serde(rename = "command")]
    Command {
        command: &'a str,
        #[serde(rename = "commandWindows", skip_serializing_if = "Option::is_none")]
        command_windows: Option<&'a str>,
        #[serde(rename = "timeout", skip_serializing_if = "Option::is_none")]
        timeout_sec: Option<u64>,
        r#async: bool,
        #[serde(rename = "statusMessage", skip_serializing_if = "Option::is_none")]
        status_message: Option<&'a str>,
    },
}

fn compute_trusted_hash(handler: &CoPetCodexHandler) -> Result<String, AdapterError> {
    let effective_command = if cfg!(windows) {
        handler.command_windows.unwrap_or(handler.command)
    } else {
        handler.command
    };
    let normalized_timeout = if handler.event_label == "interrupt" {
        handler.timeout_sec.clamp(1, 3)
    } else {
        handler.timeout_sec.max(1)
    };
    let normalized_matcher = if matches!(
        handler.event_label,
        "pre_tool_use" | "permission_request" | "post_tool_use"
    ) {
        handler.matcher
    } else {
        None
    };

    let identity = NormalizedHookIdentity {
        event_name: handler.event_label,
        group: VendoredMatcherGroup {
            matcher: normalized_matcher,
            hooks: [VendoredHookHandlerConfig::Command {
                command: effective_command,
                command_windows: None,
                timeout_sec: Some(normalized_timeout),
                r#async: handler.async_exec,
                status_message: handler.status_message,
            }],
        },
    };
    let toml_value = toml::Value::try_from(&identity)
        .map_err(|error| AdapterError::HookHash(error.to_string()))?;
    let json_value = serde_json::to_value(&toml_value)
        .map_err(|error| AdapterError::HookHash(error.to_string()))?;
    let canonical = canonical_json(&json_value);
    let bytes = serde_json::to_vec(&canonical)
        .map_err(|error| AdapterError::HookHash(error.to_string()))?;
    let digest = Sha256::digest(&bytes);
    let hex = digest
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    Ok(format!("sha256:{hex}"))
}

fn canonical_json(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut sorted = serde_json::Map::new();
            for key in keys {
                if let Some(child) = map.get(key) {
                    sorted.insert(key.clone(), canonical_json(child));
                }
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical_json).collect()),
        other => other.clone(),
    }
}

fn hook_state_key(
    hooks_file_abs_path: &Path,
    event_label: &str,
    group_index: usize,
    handler_index: usize,
) -> String {
    format!(
        "{}:{event_label}:{group_index}:{handler_index}",
        hooks_file_abs_path.display()
    )
}

fn cli_event_to_label(cli_event: &str) -> Option<&'static str> {
    match cli_event {
        "PreModelRequest" => Some("pre_model_request"),
        "PostModelRequest" => Some("post_model_request"),
        "PreToolUse" => Some("pre_tool_use"),
        "PermissionRequest" => Some("permission_request"),
        "PostToolUse" => Some("post_tool_use"),
        "PreCompact" => Some("pre_compact"),
        "PostCompact" => Some("post_compact"),
        "SessionStart" => Some("session_start"),
        "SessionEnd" => Some("session_end"),
        "UserPromptSubmit" => Some("user_prompt_submit"),
        "SubagentStart" => Some("subagent_start"),
        "SubagentStop" => Some("subagent_stop"),
        "Stop" => Some("stop"),
        "Interrupt" => Some("interrupt"),
        _ => None,
    }
}

struct DiscoveredCopetCodexHook {
    state_key: String,
    expected_hash: String,
}

fn discover_copet_codex_hooks(
    hooks_file_abs_path: &Path,
) -> Result<Vec<DiscoveredCopetCodexHook>, AdapterError> {
    let Some(hooks_json) = read_json_object_optional(hooks_file_abs_path)? else {
        return Ok(Vec::new());
    };
    let Some(hooks_table) = hooks_json.get("hooks").and_then(Value::as_object) else {
        return Ok(Vec::new());
    };

    let mut discovered = Vec::new();
    for (cli_event, groups) in hooks_table {
        let Some(event_label) = cli_event_to_label(cli_event.as_str()) else {
            continue;
        };
        let Some(groups) = groups.as_array() else {
            continue;
        };
        for (group_index, group) in groups.iter().enumerate() {
            let matcher = group.get("matcher").and_then(Value::as_str);
            let Some(handlers) = group.get("hooks").and_then(Value::as_array) else {
                continue;
            };
            for (handler_index, handler) in handlers.iter().enumerate() {
                if !handler_is_copet_owned(handler, "codex") {
                    continue;
                }
                let Some(command) = handler.get("command").and_then(Value::as_str) else {
                    continue;
                };
                let command_windows = handler.get("commandWindows").and_then(Value::as_str);
                let timeout_sec = handler
                    .get("timeout")
                    .and_then(Value::as_u64)
                    .unwrap_or(600);
                let async_exec = handler
                    .get("async")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let status_message = handler.get("statusMessage").and_then(Value::as_str);
                let descriptor = CoPetCodexHandler {
                    event_label,
                    matcher,
                    command,
                    command_windows,
                    timeout_sec,
                    async_exec,
                    status_message,
                };
                let expected_hash = compute_trusted_hash(&descriptor)?;
                let state_key =
                    hook_state_key(hooks_file_abs_path, event_label, group_index, handler_index);
                discovered.push(DiscoveredCopetCodexHook {
                    state_key,
                    expected_hash,
                });
            }
        }
    }

    Ok(discovered)
}

fn collect_copet_state_keys_from_file(hooks_file_abs_path: &Path) -> HashSet<String> {
    discover_copet_codex_hooks(hooks_file_abs_path)
        .unwrap_or_default()
        .into_iter()
        .map(|entry| entry.state_key)
        .collect()
}

fn apply_trusted_hashes(
    document: &mut DocumentMut,
    hooks_file_abs_path: &Path,
    config_path: &Path,
) -> Result<(), AdapterError> {
    let discovered = discover_copet_codex_hooks(hooks_file_abs_path)?;

    let hooks_doc_table = document
        .entry("hooks")
        .or_insert_with(|| Item::Table(Table::new()))
        .as_table_mut()
        .ok_or_else(|| AdapterError::InvalidToml(config_path.to_path_buf()))?;
    hooks_doc_table.set_implicit(true);

    let state_table = hooks_doc_table
        .entry("state")
        .or_insert_with(|| Item::Table(Table::new()))
        .as_table_mut()
        .ok_or_else(|| AdapterError::InvalidToml(config_path.to_path_buf()))?;

    for item in discovered {
        let entry = state_table
            .entry(&item.state_key)
            .or_insert_with(|| Item::Table(Table::new()))
            .as_table_mut()
            .ok_or_else(|| AdapterError::InvalidToml(config_path.to_path_buf()))?;
        entry.insert("trusted_hash", value(item.expected_hash));
        if entry.get("enabled").and_then(|v| v.as_bool()) == Some(false) {
            entry.remove("enabled");
        }
    }

    Ok(())
}

fn inspect_codex_config_toml_status_at(
    config_path: &Path,
    hooks_file_abs_path: &Path,
) -> Result<AdapterStatus, AdapterError> {
    let content = match fs::read_to_string(config_path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(AdapterStatus::Unhealthy {
                reason: "Codex config.toml trust hashes are missing".to_string(),
                user_disabled: false,
            });
        }
        Err(error) => return Err(error.into()),
    };

    let Ok(document) = content.parse::<DocumentMut>() else {
        return Ok(AdapterStatus::Unhealthy {
            reason: "Codex config.toml contains invalid TOML".to_string(),
            user_disabled: false,
        });
    };

    if document
        .get("features")
        .and_then(Item::as_table)
        .and_then(|table| table.get("hooks"))
        .and_then(Item::as_bool)
        == Some(false)
    {
        return Ok(AdapterStatus::Unhealthy {
            reason: "Codex hooks feature is disabled in config.toml".to_string(),
            user_disabled: true,
        });
    }

    let Some(state_table) = document
        .get("hooks")
        .and_then(Item::as_table)
        .and_then(|hooks| hooks.get("state"))
        .and_then(Item::as_table)
    else {
        return Ok(AdapterStatus::Unhealthy {
            reason: "Codex hook trust hashes are missing from config.toml".to_string(),
            user_disabled: false,
        });
    };

    let discovered = discover_copet_codex_hooks(hooks_file_abs_path)?;
    for item in discovered {
        let Some(state_entry) = state_table.get(&item.state_key).and_then(Item::as_table) else {
            return Ok(AdapterStatus::Unhealthy {
                reason: "Codex hook trust hash is missing in config.toml".to_string(),
                user_disabled: false,
            });
        };
        if state_entry.get("enabled").and_then(Item::as_bool) == Some(false) {
            return Ok(AdapterStatus::Unhealthy {
                reason: "CoPet hook is disabled in Codex config.toml".to_string(),
                user_disabled: true,
            });
        }
        let actual_hash = state_entry.get("trusted_hash").and_then(Item::as_str);
        if actual_hash != Some(item.expected_hash.as_str()) {
            return Ok(AdapterStatus::Unhealthy {
                reason: "Codex hook trust hash is outdated in config.toml".to_string(),
                user_disabled: false,
            });
        }
    }

    Ok(AdapterStatus::Healthy)
}

fn remove_specific_trusted_hashes(document: &mut DocumentMut, keys_to_remove: &HashSet<String>) {
    if keys_to_remove.is_empty() {
        return;
    }
    let Some(hooks_item) = document.get_mut("hooks") else {
        return;
    };
    let Some(hooks_table) = hooks_item.as_table_mut() else {
        return;
    };
    let Some(state_item) = hooks_table.get_mut("state") else {
        return;
    };
    let Some(state_table) = state_item.as_table_mut() else {
        return;
    };
    for key in keys_to_remove {
        state_table.remove(key);
    }
    if state_table.is_empty() {
        hooks_table.remove("state");
    }
    if hooks_table.is_empty() {
        document.remove("hooks");
    }
}
