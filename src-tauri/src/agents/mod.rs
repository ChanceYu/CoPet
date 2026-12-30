mod adapters;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) const COPET_MARKER: &str = "copet-managed-hook";
pub(crate) const GROK_T3_BRIDGE_ADAPTER_ID: &str = "grok-t3";
pub(crate) const HELPER_NAME: &str = "copet-hook.sh";
pub(crate) const HELPER_CMD_NAME: &str = "copet-hook.cmd";
pub(crate) const HELPER_PS1_NAME: &str = "copet-hook.ps1";
pub const WINDOWS_ENCODED_PS1_PREFIX: &str =
    "powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand ";
const MAX_BACKUPS_PER_ADAPTER: usize = 5;
static NEXT_BACKUP_SEQ: AtomicU64 = AtomicU64::new(0);

static ADAPTERS: [&dyn CliAdapter; 8] = [
    adapters::CLAUDE_CODE,
    adapters::CODEX,
    adapters::ANTIGRAVITY,
    adapters::GROK,
    adapters::OPENCODE,
    adapters::CURSOR,
    adapters::COPILOT,
    adapters::PI,
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdapterSummary {
    pub id: String,
    pub display_name: String,
    pub config_path: String,
    pub installed: bool,
    pub healthy: bool,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdapterOperationResult {
    pub adapter: AdapterSummary,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutoInstallSummary {
    pub installed: Vec<String>,
    pub skipped: Vec<String>,
    pub failed: Vec<AutoInstallFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoInstallFailure {
    pub adapter_id: String,
    pub error: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AdapterStatus {
    NotInstalled,
    Healthy,
    Unhealthy { reason: String, user_disabled: bool },
}

#[derive(Debug, thiserror::Error)]
pub enum AdapterError {
    #[error("unknown adapter '{0}'")]
    UnknownAdapter(String),
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("refusing to overwrite invalid JSON at {0}")]
    InvalidJson(PathBuf),
    #[error("invalid TOML at {0}")]
    InvalidToml(PathBuf),
    #[error("failed to compute hook trust hash: {0}")]
    HookHash(String),
    #[error("{display_name} is not installed or not available on PATH")]
    AgentExecutableMissing { display_name: String },
    #[error("{display_name} hooks are not supported on {platform}")]
    UnsupportedPlatform {
        display_name: String,
        platform: &'static str,
    },
    #[error("OpenCode plugin directory already exists and is not CoPet-managed: {0}")]
    UnmanagedOpenCodePlugin(PathBuf),
    #[error("OpenCode plugin directory is not CoPet-managed: {0}")]
    UnmanagedOpenCodePluginRemoval(PathBuf),
    #[error("Pi extension directory already exists and is not CoPet-managed: {0}")]
    UnmanagedPiExtension(PathBuf),
    #[error("Pi extension directory is not CoPet-managed: {0}")]
    UnmanagedPiExtensionRemoval(PathBuf),
}

pub(crate) trait CliAdapter: Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    fn config_path(&self, home: &Path) -> PathBuf;
    fn ensure_supported(&self) -> Result<(), AdapterError> {
        Ok(())
    }
    fn inspect_status(
        &self,
        manager: &AgentManager,
        config_path: &Path,
    ) -> Result<AdapterStatus, AdapterError>;
    fn install(&self, manager: &AgentManager) -> Result<(), AdapterError>;
    fn uninstall(&self, manager: &AgentManager) -> Result<(), AdapterError>;
    fn executable_names(&self) -> &'static [&'static str];
    fn desktop_bundle_candidates(&self, _home: &Path, _app_roots: &[PathBuf]) -> Vec<PathBuf> {
        Vec::new()
    }
}

#[derive(Debug, Clone)]
pub struct AgentManager {
    copet_root: PathBuf,
    home: PathBuf,
    executable_search_paths: Vec<PathBuf>,
    app_search_roots: Vec<PathBuf>,
    hook_binary: PathBuf,
    list_scoped_t3_cache: Arc<Mutex<Option<Option<bool>>>>,
}

impl AgentManager {
    pub fn from_home(copet_root: impl Into<PathBuf>) -> Result<Self, AdapterError> {
        let home = dirs::home_dir().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "home directory was not found")
        })?;
        let app_roots = default_system_app_search_roots(&home);
        Ok(Self::new(copet_root, home).with_app_search_roots(app_roots))
    }

    pub fn new(copet_root: impl Into<PathBuf>, home: impl Into<PathBuf>) -> Self {
        Self::new_with_executable_search_paths(
            copet_root,
            home,
            env::var_os("PATH")
                .map(|path| env::split_paths(&path).collect())
                .unwrap_or_default(),
        )
    }

    pub fn new_with_executable_search_paths(
        copet_root: impl Into<PathBuf>,
        home: impl Into<PathBuf>,
        executable_search_paths: Vec<PathBuf>,
    ) -> Self {
        let home = home.into();
        let app_search_roots = vec![home.join("Applications")];
        Self {
            copet_root: copet_root.into(),
            executable_search_paths: executable_search_paths_with_defaults(
                &home,
                executable_search_paths,
            ),
            app_search_roots,
            home,
            hook_binary: default_hook_binary(),
            list_scoped_t3_cache: Arc::new(Mutex::new(None)),
        }
    }

    pub fn new_with_exact_executable_search_paths(
        copet_root: impl Into<PathBuf>,
        home: impl Into<PathBuf>,
        executable_search_paths: Vec<PathBuf>,
    ) -> Self {
        Self {
            copet_root: copet_root.into(),
            home: home.into(),
            executable_search_paths,
            app_search_roots: Vec::new(),
            hook_binary: default_hook_binary(),
            list_scoped_t3_cache: Arc::new(Mutex::new(None)),
        }
    }

    pub fn with_app_search_roots(mut self, app_search_roots: Vec<PathBuf>) -> Self {
        self.app_search_roots = app_search_roots;
        self
    }

    pub fn with_hook_binary(mut self, hook_binary: impl Into<PathBuf>) -> Self {
        self.hook_binary = hook_binary.into();
        self
    }

    pub fn list(&self) -> Result<Vec<AdapterSummary>, AdapterError> {
        *self
            .list_scoped_t3_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(None);
        let result = ADAPTERS
            .iter()
            .map(|adapter| self.inspect(adapter.id()))
            .collect();
        *self
            .list_scoped_t3_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        result
    }

    pub fn inspect(&self, id: &str) -> Result<AdapterSummary, AdapterError> {
        let adapter = adapter_by_id(id)?;
        let config_path = adapter.config_path(&self.home);
        let status = adapter.inspect_status(self, &config_path)?;
        let (installed, healthy, message) = match status {
            AdapterStatus::Healthy => (true, true, "CoPet hook installed".to_string()),
            AdapterStatus::Unhealthy { reason, .. } => (true, false, reason),
            AdapterStatus::NotInstalled => (
                false,
                false,
                if config_path.exists() {
                    "Configuration found; CoPet hook not installed".to_string()
                } else {
                    "Configuration path not created yet".to_string()
                },
            ),
        };

        Ok(AdapterSummary {
            id: adapter.id().to_string(),
            display_name: adapter.display_name().to_string(),
            config_path: config_path.to_string_lossy().into_owned(),
            installed,
            healthy,
            message,
        })
    }

    pub fn install(&self, id: &str) -> Result<AdapterOperationResult, AdapterError> {
        let adapter = adapter_by_id(id)?;
        adapter.ensure_supported()?;
        self.ensure_agent_executable(adapter)?;
        self.ensure_helper()?;
        adapter.install(self)?;
        self.write_metadata(adapter.id(), adapter.config_path(&self.home), true)?;
        Ok(AdapterOperationResult {
            adapter: self.inspect(adapter.id())?,
        })
    }

    pub fn uninstall(&self, id: &str) -> Result<AdapterOperationResult, AdapterError> {
        let adapter = adapter_by_id(id)?;
        adapter.uninstall(self)?;
        self.remove_metadata(adapter.id())?;
        Ok(AdapterOperationResult {
            adapter: self.inspect(adapter.id())?,
        })
    }

    pub fn repair(&self, id: &str) -> Result<AdapterOperationResult, AdapterError> {
        let adapter = adapter_by_id(id)?;
        adapter.ensure_supported()?;
        let was_installed = self
            .inspect(adapter.id())
            .map(|summary| summary.installed)
            .unwrap_or(false);
        if !was_installed {
            self.ensure_agent_executable(adapter)?;
        }
        adapter.uninstall(self)?;
        self.remove_metadata(adapter.id())?;
        self.ensure_helper()?;
        adapter.install(self)?;
        self.write_metadata(adapter.id(), adapter.config_path(&self.home), true)?;
        Ok(AdapterOperationResult {
            adapter: self.inspect(adapter.id())?,
        })
    }

    pub fn sync_installed_agents_on_startup(&self) {
        let _ = self.cleanup_retired_gemini_adapter();
        let _ = self.ensure_helper();

        for adapter in ADAPTERS {
            let config_path = adapter.config_path(&self.home);
            match adapter.inspect_status(self, &config_path) {
                Ok(AdapterStatus::Unhealthy {
                    user_disabled: false,
                    ..
                }) => {
                    let _ = self.repair(adapter.id());
                }
                _ => {}
            }
        }
    }

    pub fn cleanup_retired_gemini_adapter(&self) -> Result<bool, AdapterError> {
        let metadata_path = self.metadata_path("gemini");
        if !metadata_path.exists() {
            return Ok(false);
        }

        let gemini_settings = self.home.join(".gemini").join("settings.json");
        if gemini_settings.exists() {
            self.backup_file("gemini", &gemini_settings)?;
            if let Ok(mut value) = read_json_object_required(&gemini_settings) {
                remove_copet_hooks(&mut value, "gemini");
                write_json_atomic(&gemini_settings, &value)?;
            }
        }

        fs::remove_file(&metadata_path)?;
        Ok(true)
    }

    pub fn auto_install_detected_agents(&self) -> AutoInstallSummary {
        let mut summary = AutoInstallSummary::default();

        for adapter in ADAPTERS {
            let adapter_id = adapter.id().to_string();
            if !self.adapter_available(adapter) {
                summary.skipped.push(adapter_id);
                continue;
            }

            match self.inspect(adapter.id()) {
                Ok(current) if current.installed => {
                    summary.skipped.push(adapter_id);
                    continue;
                }
                Ok(_) => {}
                Err(error) => {
                    summary.failed.push(AutoInstallFailure {
                        adapter_id,
                        error: error.to_string(),
                    });
                    continue;
                }
            }

            match self.install(adapter.id()) {
                Ok(_) => summary.installed.push(adapter_id),
                Err(error) => summary.failed.push(AutoInstallFailure {
                    adapter_id,
                    error: error.to_string(),
                }),
            }
        }

        summary
    }

    pub(crate) fn home(&self) -> &Path {
        &self.home
    }

    pub(crate) fn helper_path(&self) -> PathBuf {
        self.copet_root.join("hooks").join(HELPER_NAME)
    }

    pub(crate) fn helper_cmd_path(&self) -> PathBuf {
        self.copet_root.join("hooks").join(HELPER_CMD_NAME)
    }

    pub(crate) fn helper_ps1_path(&self) -> PathBuf {
        self.copet_root.join("hooks").join(HELPER_PS1_NAME)
    }

    pub(crate) fn expected_command_helper_path(&self) -> PathBuf {
        #[cfg(windows)]
        {
            self.helper_ps1_path()
        }
        #[cfg(not(windows))]
        {
            self.helper_path()
        }
    }

    pub(crate) fn shims_exist(&self) -> bool {
        self.helper_path().is_file()
            && self.helper_cmd_path().is_file()
            && self.helper_ps1_path().is_file()
    }

    pub(crate) fn t3_code_present(&self) -> bool {
        if let Some(cached) = self
            .list_scoped_t3_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .copied()
            .flatten()
        {
            return cached;
        }
        let present = t3_userdata_dir(&self.home).is_dir()
            || self.executable_exists("t3")
            || t3_desktop_bundle_candidates(&self.home, &self.app_search_roots)
                .iter()
                .any(|candidate| desktop_candidate_exists(candidate));
        let mut guard = self
            .list_scoped_t3_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(slot) = guard.as_mut() {
            *slot = Some(present);
        }
        present
    }

    fn adapter_available(&self, adapter: &dyn CliAdapter) -> bool {
        adapter
            .executable_names()
            .iter()
            .any(|name| self.executable_exists(name))
            || adapter
                .desktop_bundle_candidates(&self.home, &self.app_search_roots)
                .iter()
                .any(|candidate| desktop_candidate_exists(candidate))
    }

    fn ensure_agent_executable(&self, adapter: &dyn CliAdapter) -> Result<(), AdapterError> {
        if self.adapter_available(adapter) {
            return Ok(());
        }

        Err(AdapterError::AgentExecutableMissing {
            display_name: adapter.display_name().to_string(),
        })
    }

    fn executable_exists(&self, name: &str) -> bool {
        executable_candidates(name).iter().any(|candidate| {
            self.executable_search_paths
                .iter()
                .any(|dir| is_executable_file(&dir.join(candidate)))
        })
    }

    pub(crate) fn backup_file(
        &self,
        adapter_id: &str,
        source_path: &Path,
    ) -> Result<(), AdapterError> {
        if !source_path.exists() {
            return Ok(());
        }

        let file_name = source_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("config");
        let seq = NEXT_BACKUP_SEQ.fetch_add(1, Ordering::Relaxed);
        let backup_dir = self.copet_root.join("backups").join(adapter_id);
        let path = backup_dir.join(format!("{:016}-{seq:06}-{file_name}.bak", now_ms()));
        ensure_parent(&path)?;
        fs::copy(source_path, path)?;
        prune_old_backups(&backup_dir, MAX_BACKUPS_PER_ADAPTER);
        Ok(())
    }

    pub(crate) fn ensure_helper(&self) -> Result<(), AdapterError> {
        let sh_path = self.helper_path();
        let cmd_path = self.helper_cmd_path();
        let ps1_path = self.helper_ps1_path();
        ensure_parent(&sh_path)?;

        write_atomic(&sh_path, helper_sh_script(&self.hook_binary).as_bytes())?;
        write_atomic(&cmd_path, helper_cmd_script(&self.hook_binary).as_bytes())?;
        write_atomic(&ps1_path, helper_ps1_script(&self.hook_binary).as_bytes())?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&sh_path)?.permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&sh_path, permissions)?;
        }
        Ok(())
    }

    fn write_metadata(
        &self,
        adapter_id: &str,
        config_path: PathBuf,
        installed: bool,
    ) -> Result<(), AdapterError> {
        let path = self.metadata_path(adapter_id);
        ensure_parent(&path)?;
        let value = json!({
            "adapterId": adapter_id,
            "configPath": config_path,
            "installed": installed,
            "updatedAtMs": now_ms(),
        });
        write_json_atomic(&path, &value)?;
        Ok(())
    }

    fn remove_metadata(&self, adapter_id: &str) -> Result<(), AdapterError> {
        let path = self.metadata_path(adapter_id);
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    fn metadata_path(&self, adapter_id: &str) -> PathBuf {
        self.copet_root
            .join("adapters")
            .join(format!("{adapter_id}.json"))
    }
}

fn default_hook_binary() -> PathBuf {
    env::current_exe().unwrap_or_else(|_| PathBuf::from("CoPet"))
}

fn adapter_by_id(id: &str) -> Result<&'static dyn CliAdapter, AdapterError> {
    ADAPTERS
        .iter()
        .copied()
        .find(|adapter| adapter.id() == id)
        .ok_or_else(|| AdapterError::UnknownAdapter(id.to_string()))
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct HookEventSpec {
    pub cli_event: &'static str,
    pub matcher: Option<&'static str>,
    pub timeout_sec: u64,
    pub async_exec: bool,
    pub include_windows_command: bool,
    pub fail_closed: Option<bool>,
}

pub(crate) fn install_json_hooks(
    manager: &AgentManager,
    adapter_id: &str,
    path: &Path,
    events: &[HookEventSpec],
) -> Result<(), AdapterError> {
    manager.backup_file(adapter_id, path)?;
    let mut value = read_json_object_optional(path)?.unwrap_or_else(|| json!({}));
    remove_copet_hooks(&mut value, adapter_id);
    merge_hook_entries(&mut value, adapter_id, manager, events, path)?;
    write_json_atomic(path, &value)?;
    Ok(())
}

pub(crate) fn remove_json_hooks(
    manager: &AgentManager,
    adapter_id: &str,
    path: &Path,
) -> Result<(), AdapterError> {
    if !path.exists() {
        return Ok(());
    }

    manager.backup_file(adapter_id, path)?;
    let mut value = read_json_object_required(path)?;
    remove_copet_hooks(&mut value, adapter_id);
    write_json_atomic(path, &value)?;
    Ok(())
}

pub(crate) fn json_has_any_copet_command(value: &Value, adapter_id: &str) -> bool {
    value
        .get("hooks")
        .and_then(Value::as_object)
        .is_some_and(|hooks| {
            hooks.values().any(|groups| {
                groups.as_array().is_some_and(|groups| {
                    groups
                        .iter()
                        .any(|group| hook_group_has_copet_command(group, adapter_id))
                })
            })
        })
}

pub(crate) fn inspect_json_hooks_status(
    manager: &AgentManager,
    path: &Path,
    adapter_id: &str,
    display_name: &str,
    events: &[HookEventSpec],
) -> Result<AdapterStatus, AdapterError> {
    let Some(value) = read_json_object_optional(path)? else {
        return Ok(AdapterStatus::NotInstalled);
    };
    if !json_has_any_copet_command(&value, adapter_id) {
        return Ok(AdapterStatus::NotInstalled);
    }

    let Some(hooks) = value.get("hooks").and_then(Value::as_object) else {
        return Ok(AdapterStatus::Unhealthy {
            reason: format!("{display_name} hook configuration is incomplete or outdated"),
            user_disabled: false,
        });
    };

    let total_copet_handlers = count_copet_handlers(hooks, adapter_id);
    let all_expected_match = total_copet_handlers == events.len()
        && events.iter().all(|event| {
            hooks
                .get(event.cli_event)
                .and_then(Value::as_array)
                .is_some_and(|groups| {
                    groups
                        .iter()
                        .any(|group| hook_group_matches_spec(group, adapter_id, manager, event))
                })
        });

    if !all_expected_match {
        return Ok(AdapterStatus::Unhealthy {
            reason: format!("{display_name} hook configuration is incomplete or outdated"),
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

fn count_copet_handlers(hooks: &serde_json::Map<String, Value>, adapter_id: &str) -> usize {
    hooks
        .values()
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|group| group.get("hooks").and_then(Value::as_array))
        .flatten()
        .filter(|handler| handler_is_copet_owned(handler, adapter_id))
        .count()
}

fn hook_group_matches_spec(
    group: &Value,
    adapter_id: &str,
    manager: &AgentManager,
    event: &HookEventSpec,
) -> bool {
    let matcher = group.get("matcher").and_then(Value::as_str);
    if matcher != event.matcher {
        return false;
    }

    group
        .get("hooks")
        .and_then(Value::as_array)
        .is_some_and(|handlers| {
            handlers
                .iter()
                .any(|handler| handler_matches_spec(handler, adapter_id, manager, event))
        })
}

fn handler_matches_spec(
    handler: &Value,
    adapter_id: &str,
    manager: &AgentManager,
    event: &HookEventSpec,
) -> bool {
    if handler.get("type").and_then(Value::as_str) != Some("command") {
        return false;
    }
    if handler.get("timeout").and_then(Value::as_u64) != Some(event.timeout_sec) {
        return false;
    }
    if handler.get("statusMessage").is_some() {
        return false;
    }

    let async_val = handler.get("async").and_then(Value::as_bool);
    if event.async_exec {
        if async_val != Some(true) {
            return false;
        }
    } else if async_val.is_some() {
        return false;
    }

    let fail_closed = handler.get("failClosed").and_then(Value::as_bool);
    if fail_closed != event.fail_closed {
        return false;
    }

    if event.include_windows_command {
        let cmd_ok = handler
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(|cmd| {
                matches_expected_copet_command_with_format(
                    cmd,
                    adapter_id,
                    event.cli_event,
                    &manager.helper_path(),
                    CopetCommandFormat::UnixSh,
                )
            });
        let win_ok = handler
            .get("commandWindows")
            .and_then(Value::as_str)
            .is_some_and(|cmd| {
                matches_expected_copet_command_with_format(
                    cmd,
                    adapter_id,
                    event.cli_event,
                    &manager.helper_ps1_path(),
                    CopetCommandFormat::WindowsEncodedPowerShell,
                )
            });
        cmd_ok && win_ok
    } else {
        if handler.get("commandWindows").is_some() {
            return false;
        }
        handler
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(|cmd| {
                matches_expected_copet_command(
                    cmd,
                    adapter_id,
                    event.cli_event,
                    &manager.expected_command_helper_path(),
                )
            })
    }
}

fn hook_group_has_copet_command(group: &Value, adapter_id: &str) -> bool {
    group
        .get("hooks")
        .and_then(Value::as_array)
        .is_some_and(|handlers| {
            handlers
                .iter()
                .any(|handler| handler_is_copet_owned(handler, adapter_id))
        })
}

pub(crate) fn handler_is_copet_owned(handler: &Value, adapter_id: &str) -> bool {
    handler
        .get("command")
        .and_then(Value::as_str)
        .is_some_and(|command| is_copet_command_for_adapter(command, adapter_id))
        || handler
            .get("commandWindows")
            .and_then(Value::as_str)
            .is_some_and(|command| is_copet_command_for_adapter(command, adapter_id))
}

fn merge_hook_entries(
    value: &mut Value,
    adapter_id: &str,
    manager: &AgentManager,
    events: &[HookEventSpec],
    path: &Path,
) -> Result<(), AdapterError> {
    let object = value
        .as_object_mut()
        .ok_or_else(|| AdapterError::InvalidJson(path.to_path_buf()))?;
    let hooks = object.entry("hooks").or_insert_with(|| json!({}));
    let hooks_object = hooks
        .as_object_mut()
        .ok_or_else(|| AdapterError::InvalidJson(path.to_path_buf()))?;

    for event in events {
        let mut handler = serde_json::Map::new();
        handler.insert("type".to_string(), json!("command"));

        if event.include_windows_command {
            handler.insert(
                "command".to_string(),
                json!(unix_hook_command(
                    adapter_id,
                    &manager.helper_path(),
                    event.cli_event
                )),
            );
            handler.insert(
                "commandWindows".to_string(),
                json!(windows_powershell_encoded_hook_command(
                    adapter_id,
                    &manager.helper_ps1_path(),
                    event.cli_event
                )),
            );
        } else {
            handler.insert(
                "command".to_string(),
                json!(platform_hook_command(manager, adapter_id, event.cli_event)),
            );
        }

        handler.insert("timeout".to_string(), json!(event.timeout_sec));
        if event.async_exec {
            handler.insert("async".to_string(), json!(true));
        }
        if let Some(fail_closed) = event.fail_closed {
            handler.insert("failClosed".to_string(), json!(fail_closed));
        }

        let mut group = serde_json::Map::new();
        if let Some(matcher) = event.matcher {
            group.insert("matcher".to_string(), json!(matcher));
        }
        group.insert("hooks".to_string(), json!([Value::Object(handler)]));

        hooks_object
            .entry(event.cli_event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or_else(|| AdapterError::InvalidJson(path.to_path_buf()))?
            .push(Value::Object(group));
    }
    Ok(())
}

pub(crate) fn remove_copet_hooks(value: &mut Value, adapter_id: &str) {
    let Some(hooks) = value.get_mut("hooks").and_then(Value::as_object_mut) else {
        return;
    };
    for groups in hooks.values_mut() {
        let Some(groups) = groups.as_array_mut() else {
            continue;
        };
        for group in groups.iter_mut() {
            if let Some(handlers) = group.get_mut("hooks").and_then(Value::as_array_mut) {
                handlers.retain(|handler| !handler_is_copet_owned(handler, adapter_id));
            }
        }
        groups.retain(|group| {
            group
                .get("hooks")
                .and_then(Value::as_array)
                .is_some_and(|handlers| !handlers.is_empty())
        });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CopetCommandFormat {
    UnixSh,
    WindowsEncodedPowerShell,
    PowerShellInline,
    WindowsCmd,
    WindowsFilePowerShell,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedCopetCommand {
    pub helper_path: String,
    pub adapter_id: String,
    pub event_arg: String,
    pub format: CopetCommandFormat,
}

fn expected_platform_command_format() -> CopetCommandFormat {
    #[cfg(windows)]
    {
        CopetCommandFormat::WindowsEncodedPowerShell
    }
    #[cfg(not(windows))]
    {
        CopetCommandFormat::UnixSh
    }
}

pub(crate) fn is_copet_command_for_adapter(command: &str, expected_adapter_id: &str) -> bool {
    parse_copet_hook_command(command).is_some_and(|parsed| parsed.adapter_id == expected_adapter_id)
}

pub(crate) fn matches_expected_copet_command(
    command: &str,
    expected_adapter_id: &str,
    expected_cli_event: &str,
    expected_helper_path: &Path,
) -> bool {
    matches_expected_copet_command_with_format(
        command,
        expected_adapter_id,
        expected_cli_event,
        expected_helper_path,
        expected_platform_command_format(),
    )
}

pub(crate) fn matches_expected_copet_command_with_format(
    command: &str,
    expected_adapter_id: &str,
    expected_cli_event: &str,
    expected_helper_path: &Path,
    expected_format: CopetCommandFormat,
) -> bool {
    parse_copet_hook_command(command).is_some_and(|parsed| {
        parsed.format == expected_format
            && parsed.adapter_id == expected_adapter_id
            && parsed.event_arg == expected_cli_event
            && parsed.helper_path == expected_helper_path.to_string_lossy()
    })
}

pub(crate) fn parse_copet_hook_command(command: &str) -> Option<ParsedCopetCommand> {
    parse_unix_copet_hook_command(command)
        .or_else(|| parse_windows_encoded_ps1_copet_hook_command(command))
        .or_else(|| parse_powershell_copet_hook_command(command))
        .or_else(|| parse_windows_cmd_copet_hook_command(command))
        .or_else(|| parse_windows_file_ps1_copet_hook_command(command))
}

fn helper_file_basename(path: &str) -> Option<&str> {
    path.rsplit(['/', '\\'])
        .next()
        .filter(|segment| !segment.is_empty())
}

fn parse_unix_copet_hook_command(command: &str) -> Option<ParsedCopetCommand> {
    let rest = command.strip_prefix("if [ -f ")?;
    let (guard_segment, after_then) = split_once_unquoted(rest, "; then ")?;
    let (then_invocation, _) = split_once_unquoted(after_then, "; else ")?;
    let (guard_path, guard_tail) = parse_shell_quoted_word(guard_segment.trim())?;
    if guard_tail.trim() != "]" {
        return None;
    }

    let (helper_path, args) = parse_shell_quoted_word(then_invocation.trim())?;
    if helper_path != guard_path {
        return None;
    }
    if helper_file_basename(&helper_path) != Some(HELPER_NAME) {
        return None;
    }

    let (adapter_id, event_arg) = parse_two_args(args)?;
    Some(ParsedCopetCommand {
        helper_path,
        adapter_id,
        event_arg,
        format: CopetCommandFormat::UnixSh,
    })
}

fn parse_windows_cmd_copet_hook_command(command: &str) -> Option<ParsedCopetCommand> {
    let rest = command.strip_prefix("if exist ")?;
    let (guard_path, after_guard) = parse_cmd_quoted_word(rest.trim_start())?;
    let after_open = after_guard.trim_start().strip_prefix('(')?;
    let (invocation, _after_close) = after_open.split_once(") else (")?;
    let (helper_path, args) = parse_cmd_quoted_word(invocation.trim())?;
    if helper_path != guard_path {
        return None;
    }
    if helper_file_basename(&helper_path) != Some(HELPER_CMD_NAME) {
        return None;
    }

    let (adapter_id, event_arg) = parse_two_args(args)?;
    Some(ParsedCopetCommand {
        helper_path,
        adapter_id,
        event_arg,
        format: CopetCommandFormat::WindowsCmd,
    })
}

fn parse_powershell_copet_hook_command(command: &str) -> Option<ParsedCopetCommand> {
    let rest = command.strip_prefix("if (Test-Path -LiteralPath ")?;
    let (guard_path, after_guard) = parse_ps1_quoted_word(rest.trim_start())?;
    let after_open = after_guard.trim_start().strip_prefix(") { & ")?;
    let (invocation, _after_close) = after_open.split_once(" } else {")?;
    let (helper_path, args) = parse_ps1_quoted_word(invocation.trim())?;
    if helper_path != guard_path {
        return None;
    }
    if helper_file_basename(&helper_path) != Some(HELPER_PS1_NAME) {
        return None;
    }

    let (adapter_id, event_arg) = parse_two_args(args)?;
    Some(ParsedCopetCommand {
        helper_path,
        adapter_id,
        event_arg,
        format: CopetCommandFormat::PowerShellInline,
    })
}

pub fn decode_windows_powershell_encoded_command(command: &str) -> Option<String> {
    let encoded = command
        .trim()
        .strip_prefix(WINDOWS_ENCODED_PS1_PREFIX)?
        .trim();
    if encoded.is_empty() || encoded.chars().any(char::is_whitespace) {
        return None;
    }
    let bytes = base64_decode(encoded)?;
    if bytes.len() % 2 != 0 {
        return None;
    }
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16(&units).ok()
}

fn parse_windows_encoded_ps1_copet_hook_command(command: &str) -> Option<ParsedCopetCommand> {
    let script = decode_windows_powershell_encoded_command(command)?;
    let mut parsed = parse_powershell_copet_hook_command(&script)?;
    parsed.format = CopetCommandFormat::WindowsEncodedPowerShell;
    Some(parsed)
}

fn parse_windows_file_ps1_copet_hook_command(command: &str) -> Option<ParsedCopetCommand> {
    let trimmed = command.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("powershell.exe ")
        && !lower.starts_with("powershell ")
        && !lower.starts_with("pwsh.exe ")
        && !lower.starts_with("pwsh ")
    {
        return None;
    }
    let file_flag_idx = lower.find(" -file ")?;
    let after_file = trimmed[file_flag_idx + " -file ".len()..].trim_start();
    let (helper_path, args) = if after_file.starts_with('\'') {
        parse_ps1_quoted_word(after_file)?
    } else if after_file.starts_with('"') {
        parse_cmd_quoted_word(after_file)?
    } else {
        let split_at = after_file.find(char::is_whitespace)?;
        (after_file[..split_at].to_string(), &after_file[split_at..])
    };
    if !helper_file_basename(&helper_path)
        .is_some_and(|name| name.eq_ignore_ascii_case(HELPER_PS1_NAME))
    {
        return None;
    }
    let (adapter_id, event_arg) = parse_two_args(args)?;
    Some(ParsedCopetCommand {
        helper_path,
        adapter_id,
        event_arg,
        format: CopetCommandFormat::WindowsFilePowerShell,
    })
}

fn parse_two_args(args: &str) -> Option<(String, String)> {
    let mut parts = args.split_whitespace();
    let adapter_id = parts.next()?.to_string();
    let event_arg = parts.next()?.to_string();
    if parts.next().is_some() {
        return None;
    }
    Some((adapter_id, event_arg))
}

fn split_once_unquoted<'a>(input: &'a str, delimiter: &str) -> Option<(&'a str, &'a str)> {
    let mut in_single_quote = false;
    let mut escaped_outside_quote = false;

    for (index, ch) in input.char_indices() {
        if escaped_outside_quote {
            escaped_outside_quote = false;
            continue;
        }
        if !in_single_quote && ch == '\\' {
            escaped_outside_quote = true;
            continue;
        }
        if ch == '\'' {
            in_single_quote = !in_single_quote;
            continue;
        }
        if !in_single_quote && input[index..].starts_with(delimiter) {
            return Some((&input[..index], &input[index + delimiter.len()..]));
        }
    }

    None
}

fn parse_shell_quoted_word(input: &str) -> Option<(String, &str)> {
    if !input.starts_with('\'') {
        return None;
    }

    let mut value = String::new();
    let mut in_single_quote = false;
    let mut index = 0;
    let mut parsed_any = false;

    while index < input.len() {
        let rest = &input[index..];
        if in_single_quote {
            if rest.starts_with('\'') {
                in_single_quote = false;
                index += 1;
                continue;
            }

            let ch = rest.chars().next()?;
            value.push(ch);
            parsed_any = true;
            index += ch.len_utf8();
            continue;
        }

        if rest.starts_with('\'') {
            in_single_quote = true;
            index += 1;
            continue;
        }
        if rest.starts_with("\\'") {
            value.push('\'');
            parsed_any = true;
            index += 2;
            continue;
        }

        let ch = rest.chars().next()?;
        if ch.is_whitespace() && parsed_any {
            return Some((value, &input[index..]));
        }
        return None;
    }

    if !in_single_quote && parsed_any {
        Some((value, ""))
    } else {
        None
    }
}

fn parse_cmd_quoted_word(input: &str) -> Option<(String, &str)> {
    let rest = input.strip_prefix('"')?;
    let mut value = String::new();
    let mut chars = rest.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        if ch == '"' {
            if chars.peek().is_some_and(|(_, next)| *next == '"') {
                let _ = chars.next();
                value.push('"');
                continue;
            }
            return Some((value, &rest[idx + 1..]));
        }
        value.push(ch);
    }
    None
}

fn parse_ps1_quoted_word(input: &str) -> Option<(String, &str)> {
    let rest = input.strip_prefix('\'')?;
    let mut value = String::new();
    let mut chars = rest.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        if ch == '\'' {
            if chars.peek().is_some_and(|(_, next)| *next == '\'') {
                let _ = chars.next();
                value.push('\'');
                continue;
            }
            return Some((value, &rest[idx + 1..]));
        }
        value.push(ch);
    }
    None
}

pub(crate) fn platform_hook_command(
    manager: &AgentManager,
    adapter_id: &str,
    cli_event: &str,
) -> String {
    #[cfg(windows)]
    {
        windows_powershell_encoded_hook_command(adapter_id, &manager.helper_ps1_path(), cli_event)
    }
    #[cfg(not(windows))]
    {
        unix_hook_command(adapter_id, &manager.helper_path(), cli_event)
    }
}

pub(crate) fn unix_hook_command(adapter_id: &str, helper_path: &Path, cli_event: &str) -> String {
    let path = shell_quote(&helper_path.to_string_lossy());
    let fallback_output = crate::hook_runner::default_stdout_for(adapter_id, cli_event);
    if fallback_output == "{}" {
        format!("if [ -f {path} ]; then {path} {adapter_id} {cli_event}; else echo \"{{}}\"; fi")
    } else {
        let fallback = shell_quote(fallback_output);
        format!(
            "if [ -f {path} ]; then {path} {adapter_id} {cli_event}; else printf '%s\\n' {fallback}; fi"
        )
    }
}

/// Builds a quote-free, shell-agnostic Windows hook command using PowerShell's
/// UTF-16LE `-EncodedCommand`. Because the resulting command contains zero `"`
/// characters and zero spaces inside argument tokens, it survives Go's
/// `exec.Command("cmd", "/c", cmd)` (`syscall.EscapeArg`), Rust's `cmd /C`,
/// PowerShell `& <cmd>` pipelines, and user home directories with spaces or
/// special characters.
pub fn windows_powershell_encoded_hook_command(
    adapter_id: &str,
    helper_ps1_path: &Path,
    cli_event: &str,
) -> String {
    let script = powershell_hook_command(adapter_id, helper_ps1_path, cli_event);
    let utf16le: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let encoded = base64_encode(&utf16le);
    format!("{WINDOWS_ENCODED_PS1_PREFIX}{encoded}")
}

pub(crate) fn powershell_hook_command(
    adapter_id: &str,
    helper_ps1_path: &Path,
    cli_event: &str,
) -> String {
    let path = ps1_quote(&helper_ps1_path.to_string_lossy());
    let fallback_output = ps1_quote(crate::hook_runner::default_stdout_for(
        adapter_id, cli_event,
    ));
    format!(
        "if (Test-Path -LiteralPath {path}) {{ & {path} {adapter_id} {cli_event} }} else {{ [Console]::Out.WriteLine({fallback_output}) }}"
    )
}

const BASE64_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let triple = ((b0 as u32) << 16) | ((b1 as u32) << 8) | (b2 as u32);

        out.push(BASE64_ALPHABET[((triple >> 18) & 0x3f) as usize] as char);
        out.push(BASE64_ALPHABET[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(BASE64_ALPHABET[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(BASE64_ALPHABET[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn base64_decode(encoded: &str) -> Option<Vec<u8>> {
    let bytes = encoded.as_bytes();
    if bytes.is_empty() || bytes.len() % 4 != 0 {
        return None;
    }

    let decode_val = |byte: u8| -> Option<u8> {
        match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };

    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    for (chunk_idx, chunk) in bytes.chunks_exact(4).enumerate() {
        let is_last = chunk_idx + 1 == bytes.len() / 4;
        let pad_count = if chunk[3] == b'=' {
            if !is_last {
                return None;
            }
            if chunk[2] == b'=' {
                2
            } else {
                1
            }
        } else {
            if chunk[2] == b'=' {
                return None;
            }
            0
        };

        let v0 = decode_val(chunk[0])? as u32;
        let v1 = decode_val(chunk[1])? as u32;
        let v2 = if pad_count >= 2 {
            0
        } else {
            decode_val(chunk[2])? as u32
        };
        let v3 = if pad_count >= 1 {
            0
        } else {
            decode_val(chunk[3])? as u32
        };

        let triple = (v0 << 18) | (v1 << 12) | (v2 << 6) | v3;
        out.push(((triple >> 16) & 0xff) as u8);
        if pad_count < 2 {
            out.push(((triple >> 8) & 0xff) as u8);
        }
        if pad_count < 1 {
            out.push((triple & 0xff) as u8);
        }
    }

    Some(out)
}

fn helper_sh_script(hook_binary: &Path) -> String {
    let quoted_bin = shell_quote(&hook_binary.to_string_lossy());
    format!(
        r#"#!/bin/sh
# {COPET_MARKER}
agent="${{1:-unknown}}"
event="${{2:-unknown}}"
copet_bin={quoted_bin}
if [ -x "$copet_bin" ] && "$copet_bin" hook "$agent" "$event"; then
  exit 0
fi
if [ "$agent" = "antigravity" ]; then
  case "$event" in
    PreToolUse|Stop|tool.before|session.stop)
      printf '{{"decision":"allow"}}\n'
      exit 0
      ;;
  esac
fi
if [ "$agent" = "grok" ]; then
  case "$event" in
    PreToolUse|pre_tool_use|tool.before)
      printf '{{"decision":"allow"}}\n'
      exit 0
      ;;
  esac
fi
if [ "$agent" = "cursor" ] || [ "$agent" = "grok-t3" ]; then
  case "$event" in
    beforeSubmitPrompt|user.prompt)
      printf '{{"continue":true}}\n'
      exit 0
      ;;
  esac
fi
printf '{{}}\n'
exit 0
"#
    )
}

fn helper_cmd_script(hook_binary: &Path) -> String {
    let escaped_bin = hook_binary.to_string_lossy().replace('"', "\"\"");
    format!(
        "@echo off\r\n\
REM {COPET_MARKER}\r\n\
set \"AGENT=%~1\"\r\n\
set \"EVENT=%~2\"\r\n\
set \"COPET_BIN={escaped_bin}\"\r\n\
if exist \"%COPET_BIN%\" (\r\n\
  \"%COPET_BIN%\" hook \"%AGENT%\" \"%EVENT%\"\r\n\
  if not errorlevel 1 exit /b 0\r\n\
)\r\n\
if /I \"%AGENT%\"==\"antigravity\" (\r\n\
  if /I \"%EVENT%\"==\"PreToolUse\" (\r\n\
    echo {{\"decision\":\"allow\"}}\r\n\
    exit /b 0\r\n\
  )\r\n\
  if /I \"%EVENT%\"==\"Stop\" (\r\n\
    echo {{\"decision\":\"allow\"}}\r\n\
    exit /b 0\r\n\
  )\r\n\
)\r\n\
if /I \"%AGENT%\"==\"grok\" (\r\n\
  if /I \"%EVENT%\"==\"PreToolUse\" (\r\n\
    echo {{\"decision\":\"allow\"}}\r\n\
    exit /b 0\r\n\
  )\r\n\
)\r\n\
if /I \"%AGENT%\"==\"cursor\" (\r\n\
  if /I \"%EVENT%\"==\"beforeSubmitPrompt\" (\r\n\
    echo {{\"continue\":true}}\r\n\
    exit /b 0\r\n\
  )\r\n\
)\r\n\
if /I \"%AGENT%\"==\"grok-t3\" (\r\n\
  if /I \"%EVENT%\"==\"beforeSubmitPrompt\" (\r\n\
    echo {{\"continue\":true}}\r\n\
    exit /b 0\r\n\
  )\r\n\
)\r\n\
echo {{}}\r\n\
exit /b 0\r\n"
    )
}

fn helper_ps1_script(hook_binary: &Path) -> String {
    let quoted_bin = ps1_quote(&hook_binary.to_string_lossy());
    format!(
        r#"# {COPET_MARKER}
param(
  [string]$Agent = "unknown",
  [string]$Event = "unknown"
)
$CopetBin = {quoted_bin}
if (Test-Path -LiteralPath $CopetBin) {{
  & $CopetBin hook $Agent $Event
  if ($LASTEXITCODE -eq 0) {{ exit 0 }}
}}
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
if ($Agent -ieq "antigravity" -and ($Event -ieq "PreToolUse" -or $Event -ieq "Stop" -or $Event -ieq "tool.before" -or $Event -ieq "session.stop")) {{
  [Console]::Out.WriteLine('{{"decision":"allow"}}')
  exit 0
}}
if ($Agent -ieq "grok" -and ($Event -ieq "PreToolUse" -or $Event -ieq "pre_tool_use" -or $Event -ieq "tool.before")) {{
  [Console]::Out.WriteLine('{{"decision":"allow"}}')
  exit 0
}}
if (($Agent -ieq "cursor" -or $Agent -ieq "grok-t3") -and ($Event -ieq "beforeSubmitPrompt" -or $Event -ieq "user.prompt")) {{
  [Console]::Out.WriteLine('{{"continue":true}}')
  exit 0
}}
[Console]::Out.WriteLine('{{}}')
exit 0
"#
    )
}

pub(crate) fn read_json_object_optional(path: &Path) -> Result<Option<Value>, AdapterError> {
    if !path.exists() {
        return Ok(None);
    }
    Ok(Some(read_json_object_required(path)?))
}

pub(crate) fn read_json_object_required(path: &Path) -> Result<Value, AdapterError> {
    let bytes = fs::read(path)?;
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|_| AdapterError::InvalidJson(path.to_path_buf()))?;
    if !value.is_object() {
        return Err(AdapterError::InvalidJson(path.to_path_buf()));
    }
    Ok(value)
}

pub(crate) fn write_json_atomic(path: &Path, value: &Value) -> Result<(), AdapterError> {
    write_atomic(path, serde_json::to_vec_pretty(value)?.as_slice())
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), AdapterError> {
    ensure_parent(path)?;
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes)?;
    fs::rename(tmp, path)?;
    Ok(())
}

pub(crate) fn ensure_parent(path: &Path) -> Result<(), AdapterError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    Ok(())
}

fn prune_old_backups(backup_dir: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(backup_dir) else {
        return;
    };
    let mut backups: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext == "bak")
        })
        .collect();
    if backups.len() <= keep {
        return;
    }
    backups.sort();
    let remove_count = backups.len().saturating_sub(keep);
    for stale in backups.into_iter().take(remove_count) {
        let _ = fs::remove_file(stale);
    }
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn ps1_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn executable_candidates(name: &str) -> Vec<String> {
    #[cfg(windows)]
    {
        if Path::new(name).extension().is_some() {
            return vec![name.to_string()];
        }
        let extensions = env::var_os("PATHEXT")
            .and_then(|value| value.into_string().ok())
            .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".to_string());
        return extensions
            .split(';')
            .filter(|extension| !extension.is_empty())
            .map(|extension| format!("{name}{extension}"))
            .chain(std::iter::once(name.to_string()))
            .collect();
    }

    #[cfg(not(windows))]
    {
        vec![name.to_string()]
    }
}

fn executable_search_paths_with_defaults(home: &Path, mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    for path in common_executable_search_paths(home) {
        if !paths.iter().any(|existing| existing == &path) {
            paths.push(path);
        }
    }
    paths
}

pub(crate) fn t3_userdata_dir(home: &Path) -> PathBuf {
    home.join(".t3").join("userdata")
}

pub(crate) fn t3_desktop_bundle_candidates(home: &Path, app_roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut candidates = vec![t3_userdata_dir(home).join("settings.json")];
    for root in app_roots {
        candidates.push(root.join("T3 Code.app"));
        candidates.push(root.join("T3 Code (Beta).app"));
        candidates.push(root.join("Programs").join("T3 Code").join("T3 Code.exe"));
        candidates.push(
            root.join("Programs")
                .join("T3 Code (Beta)")
                .join("T3 Code (Beta).exe"),
        );
        candidates.push(root.join("Programs").join("t3-code").join("T3 Code.exe"));
        candidates.push(root.join("T3 Code").join("t3-code"));
    }
    candidates
}

fn common_executable_search_paths(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".local/bin"),
        home.join(".grok/bin"),
        home.join(".t3/bin"),
        home.join(".cursor/bin"),
        home.join(".cargo/bin"),
        home.join(".opencode/bin"),
        home.join(".npm/bin"),
        home.join(".npm-global/bin"),
        home.join(".pnpm-global/bin"),
        home.join("Library/pnpm/bin"),
        home.join("Library/pnpm"),
        home.join(".bun/bin"),
        home.join(".yarn/bin"),
        home.join(".volta/bin"),
        home.join(".asdf/shims"),
        home.join(".local/share/mise/shims"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/bin"),
        PathBuf::from("/bin"),
        PathBuf::from("/opt/local/bin"),
    ]
}

fn default_system_app_search_roots(home: &Path) -> Vec<PathBuf> {
    let mut roots = vec![home.join("Applications")];

    #[cfg(target_os = "macos")]
    {
        roots.insert(0, PathBuf::from("/Applications"));
    }

    #[cfg(target_os = "windows")]
    {
        for var in ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(dir) = env::var_os(var).filter(|v| !v.is_empty()) {
                let path = PathBuf::from(dir);
                if !roots.contains(&path) {
                    roots.push(path);
                }
            }
        }
        let fallback_local = home.join("AppData").join("Local");
        if !roots.contains(&fallback_local) {
            roots.push(fallback_local);
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        roots.push(PathBuf::from("/opt"));
    }

    roots
}

fn desktop_candidate_exists(path: &Path) -> bool {
    if path.extension().and_then(|ext| ext.to_str()) == Some("app") {
        path.is_dir()
    } else {
        path.is_file()
    }
}

fn is_executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path)
            .map(|metadata| metadata.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }

    #[cfg(not(unix))]
    {
        true
    }
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

pub(crate) fn agents_now_ms_for_marker() -> u128 {
    now_ms()
}
