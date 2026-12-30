use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::{
    config_store::ConfigStore,
    i18n::{default_locale, Locale},
    runtime_server::RuntimeManager,
};

pub const UPDATER_STATUS_CHANGED_EVENT: &str = "copet-updater-status-changed";
pub const DEFAULT_RELEASE_URL: &str = "https://github.com/ChanceYu/CoPet/releases/latest";
pub const RELEASE_TAG_URL_PREFIX: &str = "https://github.com/ChanceYu/CoPet/releases/tag/";
pub const AUTO_UPDATE_CHECK_INTERVAL_MS: u64 = 24 * 60 * 60 * 1_000;
pub const AUTO_UPDATE_STARTUP_DELAY: Duration = Duration::from_secs(12);
pub const AUTO_UPDATE_POLL_TICK: Duration = Duration::from_secs(60 * 60);
pub const UPDATE_CHECK_TIMEOUT: Duration = Duration::from_secs(15);
pub const UPDATE_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
const PROGRESS_EMIT_MIN_INTERVAL: Duration = Duration::from_millis(80);
const RESTART_AFTER_INSTALL_DELAY: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdaterPhase {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading,
    Installing,
    ReadyToRestart,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AvailableUpdateInfo {
    pub version: String,
    pub current_version: String,
    pub notes: Option<String>,
    pub pub_date: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateDownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdaterStatus {
    pub phase: UpdaterPhase,
    pub current_version: String,
    pub available_update: Option<AvailableUpdateInfo>,
    pub progress: Option<UpdateDownloadProgress>,
    pub error_message: Option<String>,
    pub release_url: String,
}

impl UpdaterStatus {
    pub fn idle(current_version: impl Into<String>) -> Self {
        Self {
            phase: UpdaterPhase::Idle,
            current_version: current_version.into(),
            available_update: None,
            progress: None,
            error_message: None,
            release_url: DEFAULT_RELEASE_URL.to_string(),
        }
    }
}

pub fn normalize_version_tag(version: &str) -> &str {
    let trimmed = version.trim();
    trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed)
}

pub fn release_url_for_version(version: Option<&str>) -> String {
    let Some(raw) = version else {
        return DEFAULT_RELEASE_URL.to_string();
    };
    let clean = normalize_version_tag(raw);
    if clean.is_empty()
        || !clean
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '+'))
    {
        return DEFAULT_RELEASE_URL.to_string();
    }
    format!("{RELEASE_TAG_URL_PREFIX}v{clean}")
}

pub fn should_run_auto_update_check(
    auto_check_updates: bool,
    last_check_at_ms: Option<u64>,
    now_ms: u64,
) -> bool {
    if !auto_check_updates {
        return false;
    }
    let Some(last_ms) = last_check_at_ms else {
        return true;
    };
    if now_ms >= last_ms {
        now_ms - last_ms >= AUTO_UPDATE_CHECK_INTERVAL_MS
    } else {
        // Recover cleanly if the system clock jumped backwards by more than the interval.
        last_ms - now_ms > AUTO_UPDATE_CHECK_INTERVAL_MS
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedSemver {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Option<String>,
}

fn parse_semver(raw: &str) -> Option<ParsedSemver> {
    let cleaned = normalize_version_tag(raw);
    let without_build = cleaned.split('+').next()?.trim();
    let (core, prerelease) = match without_build.split_once('-') {
        Some((core, pre)) => (
            core,
            if pre.trim().is_empty() {
                None
            } else {
                Some(pre.trim().to_string())
            },
        ),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(ParsedSemver {
        major,
        minor,
        patch,
        prerelease,
    })
}

pub fn is_newer_semver(current: &str, candidate: &str) -> bool {
    let (Some(cur), Some(cand)) = (parse_semver(current), parse_semver(candidate)) else {
        return false;
    };
    let cur_tuple = (cur.major, cur.minor, cur.patch);
    let cand_tuple = (cand.major, cand.minor, cand.patch);
    if cand_tuple != cur_tuple {
        return cand_tuple > cur_tuple;
    }
    match (&cur.prerelease, &cand.prerelease) {
        (Some(_), None) => true,
        (None, Some(_)) => false,
        (Some(cur_pre), Some(cand_pre)) => cand_pre > cur_pre,
        (None, None) => false,
    }
}

#[derive(Debug, Deserialize)]
struct StaticReleaseManifest {
    version: String,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    pub_date: Option<String>,
    #[serde(default)]
    platforms: std::collections::HashMap<String, StaticPlatformEntry>,
}

#[derive(Debug, Deserialize)]
struct StaticPlatformEntry {
    url: String,
    signature: String,
}

pub fn parse_static_release_manifest(
    json_bytes: &[u8],
    current_version: &str,
    platform_target: &str,
) -> Result<Option<AvailableUpdateInfo>, String> {
    let manifest: StaticReleaseManifest = serde_json::from_slice(json_bytes)
        .map_err(|err| format!("invalid release manifest JSON: {err}"))?;
    let clean_remote = normalize_version_tag(&manifest.version).to_string();
    if parse_semver(&clean_remote).is_none() {
        return Err(format!("invalid release version '{}'", manifest.version));
    }
    let Some(entry) = manifest.platforms.get(platform_target) else {
        return Err(format!(
            "platform target '{platform_target}' is missing in release manifest"
        ));
    };
    if entry.url.trim().is_empty() || entry.signature.trim().is_empty() {
        return Err(format!(
            "platform target '{platform_target}' has empty url or signature"
        ));
    }
    if !is_newer_semver(current_version, &clean_remote) {
        return Ok(None);
    }
    Ok(Some(AvailableUpdateInfo {
        version: clean_remote,
        current_version: normalize_version_tag(current_version).to_string(),
        notes: manifest
            .notes
            .map(|notes| notes.trim().to_string())
            .filter(|notes| !notes.is_empty()),
        pub_date: manifest
            .pub_date
            .map(|date| date.trim().to_string())
            .filter(|date| !date.is_empty()),
    }))
}

pub fn fetch_static_release_manifest_http(
    addr: SocketAddr,
    path: &str,
    current_version: &str,
    platform_target: &str,
    timeout: Duration,
) -> Result<Option<AvailableUpdateInfo>, String> {
    let mut stream = TcpStream::connect_timeout(&addr, timeout)
        .map_err(|err| format!("connect failed: {err}"))?;
    stream
        .set_read_timeout(Some(timeout))
        .map_err(|err| format!("set read timeout failed: {err}"))?;
    stream
        .set_write_timeout(Some(timeout))
        .map_err(|err| format!("set write timeout failed: {err}"))?;

    let normalized_path = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    let request = format!(
        "GET {normalized_path} HTTP/1.1\r\nHost: {}\r\nAccept: application/json\r\nConnection: close\r\n\r\n",
        addr
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|err| format!("request write failed: {err}"))?;

    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|err| format!("response read failed: {err}"))?;

    let Some(split_idx) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Err("malformed HTTP response".to_string());
    };
    let header_text = String::from_utf8_lossy(&raw[..split_idx]);
    let status_line = header_text.lines().next().unwrap_or_default();
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| format!("invalid HTTP status line: {status_line}"))?;
    if !(200..300).contains(&status_code) {
        return Err(format!("HTTP status {status_code}"));
    }

    let body = &raw[split_idx + 4..];
    parse_static_release_manifest(body, current_version, platform_target)
}

pub fn localize_check_error(locale: Locale, detail: &str) -> String {
    let trimmed = detail.trim();
    match locale {
        Locale::EnUs => {
            if trimmed.is_empty() {
                "Couldn't check for updates.".to_string()
            } else {
                format!("Couldn't check for updates: {trimmed}")
            }
        }
        Locale::ZhCn => {
            if trimmed.is_empty() {
                "检查更新失败".to_string()
            } else {
                format!("检查更新失败：{trimmed}")
            }
        }
    }
}

pub fn localize_install_error(locale: Locale, detail: &str) -> String {
    let trimmed = detail.trim();
    match locale {
        Locale::EnUs => {
            if trimmed.is_empty() {
                "Couldn't install the update.".to_string()
            } else {
                format!("Couldn't install the update: {trimmed}")
            }
        }
        Locale::ZhCn => {
            if trimmed.is_empty() {
                "安装更新失败".to_string()
            } else {
                format!("安装更新失败：{trimmed}")
            }
        }
    }
}

fn localize_busy_error(locale: Locale) -> String {
    match locale {
        Locale::EnUs => "An update operation is already in progress.".to_string(),
        Locale::ZhCn => "正在执行更新操作，请稍候。".to_string(),
    }
}

fn localize_no_update_error(locale: Locale) -> String {
    match locale {
        Locale::EnUs => "No update is currently available to install.".to_string(),
        Locale::ZhCn => "当前没有可安装的新版本。".to_string(),
    }
}

#[derive(Debug)]
pub struct UpdaterCore {
    status: UpdaterStatus,
    active_operation: bool,
}

impl UpdaterCore {
    pub fn new(current_version: impl Into<String>) -> Self {
        Self {
            status: UpdaterStatus::idle(current_version),
            active_operation: false,
        }
    }

    pub fn status(&self) -> UpdaterStatus {
        self.status.clone()
    }

    pub fn is_busy(&self) -> bool {
        self.active_operation
    }

    pub fn available_version(&self) -> Option<String> {
        self.status
            .available_update
            .as_ref()
            .map(|info| info.version.clone())
    }

    pub fn begin_check(&mut self, silent: bool) -> Option<UpdaterStatus> {
        if self.active_operation || self.status.phase == UpdaterPhase::ReadyToRestart {
            return None;
        }
        self.active_operation = true;
        if !silent {
            self.status.phase = UpdaterPhase::Checking;
            self.status.error_message = None;
            self.status.progress = None;
        }
        Some(self.status.clone())
    }

    pub fn finish_check_ok(
        &mut self,
        update: Option<AvailableUpdateInfo>,
        silent: bool,
    ) -> UpdaterStatus {
        self.active_operation = false;
        self.status.error_message = None;
        self.status.progress = None;
        match update {
            Some(mut info) => {
                info.version = normalize_version_tag(&info.version).to_string();
                self.status.release_url = release_url_for_version(Some(&info.version));
                self.status.available_update = Some(info);
                self.status.phase = UpdaterPhase::Available;
            }
            None => {
                self.status.release_url = DEFAULT_RELEASE_URL.to_string();
                self.status.available_update = None;
                self.status.phase = if silent {
                    UpdaterPhase::Idle
                } else {
                    UpdaterPhase::UpToDate
                };
            }
        }
        self.status.clone()
    }

    pub fn finish_check_err(&mut self, error_message: String, silent: bool) -> UpdaterStatus {
        self.active_operation = false;
        self.status.progress = None;
        if silent {
            self.status.error_message = None;
            self.status.phase = if self.status.available_update.is_some() {
                UpdaterPhase::Available
            } else {
                UpdaterPhase::Idle
            };
        } else {
            self.status.error_message = Some(error_message);
            self.status.phase = UpdaterPhase::Error;
        }
        self.status.clone()
    }

    pub fn begin_install(
        &mut self,
        fallback_info: Option<AvailableUpdateInfo>,
        locale: Locale,
    ) -> Result<UpdaterStatus, String> {
        if self.active_operation || self.status.phase == UpdaterPhase::ReadyToRestart {
            return Err(localize_busy_error(locale));
        }
        if self.status.available_update.is_none() {
            if let Some(mut info) = fallback_info {
                info.version = normalize_version_tag(&info.version).to_string();
                self.status.release_url = release_url_for_version(Some(&info.version));
                self.status.available_update = Some(info);
            }
        }
        if self.status.available_update.is_none() {
            return Err(localize_no_update_error(locale));
        }
        self.active_operation = true;
        self.status.phase = UpdaterPhase::Downloading;
        self.status.error_message = None;
        self.status.progress = Some(UpdateDownloadProgress {
            downloaded_bytes: 0,
            total_bytes: None,
        });
        Ok(self.status.clone())
    }

    pub fn record_download_chunk(
        &mut self,
        chunk_len: usize,
        total_bytes: Option<u64>,
    ) -> UpdaterStatus {
        let prev_downloaded = self
            .status
            .progress
            .as_ref()
            .map(|progress| progress.downloaded_bytes)
            .unwrap_or(0);
        let downloaded_bytes = prev_downloaded.saturating_add(chunk_len as u64);
        self.status.phase = UpdaterPhase::Downloading;
        self.status.progress = Some(UpdateDownloadProgress {
            downloaded_bytes,
            total_bytes,
        });
        self.status.clone()
    }

    pub fn begin_installing_bytes(&mut self) -> UpdaterStatus {
        self.status.phase = UpdaterPhase::Installing;
        self.status.clone()
    }

    pub fn finish_install_ok(&mut self) -> UpdaterStatus {
        self.active_operation = false;
        self.status.phase = UpdaterPhase::ReadyToRestart;
        self.status.error_message = None;
        self.status.clone()
    }

    pub fn finish_install_err(&mut self, error_message: String) -> UpdaterStatus {
        self.active_operation = false;
        self.status.phase = UpdaterPhase::Error;
        self.status.progress = None;
        self.status.error_message = Some(error_message);
        self.status.clone()
    }
}

pub struct UpdaterCoordinator {
    core: Mutex<UpdaterCore>,
    cached_update: Mutex<Option<Update>>,
}

impl UpdaterCoordinator {
    pub fn new(current_version: impl Into<String>) -> Self {
        Self {
            core: Mutex::new(UpdaterCore::new(current_version)),
            cached_update: Mutex::new(None),
        }
    }

    pub fn status(&self) -> UpdaterStatus {
        self.core
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .status()
    }

    pub fn available_version(&self) -> Option<String> {
        self.core
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .available_version()
    }

    pub fn should_trigger_check_from_tray(&self) -> bool {
        let core = self
            .core
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        !core.is_busy()
            && !matches!(
                core.status.phase,
                UpdaterPhase::Available | UpdaterPhase::ReadyToRestart
            )
    }
}

fn current_locale() -> Locale {
    ConfigStore::from_home()
        .and_then(|store| store.effective_locale())
        .unwrap_or_else(|_| default_locale())
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn emit_updater_status(app: &AppHandle, status: &UpdaterStatus) {
    let _ = app.emit(UPDATER_STATUS_CHANGED_EVENT, status);
}

fn extract_update_info(update: &Update) -> AvailableUpdateInfo {
    let pub_date = update
        .raw_json
        .get("pub_date")
        .and_then(|val| val.as_str())
        .map(|val| val.trim().to_string())
        .filter(|val| !val.is_empty());
    let notes = update
        .body
        .as_ref()
        .map(|body| body.trim().to_string())
        .filter(|body| !body.is_empty());
    AvailableUpdateInfo {
        version: normalize_version_tag(&update.version).to_string(),
        current_version: normalize_version_tag(&update.current_version).to_string(),
        notes,
        pub_date,
    }
}

fn build_tauri_updater(app: &AppHandle) -> Result<tauri_plugin_updater::Updater, String> {
    let app_for_exit = app.clone();
    app.updater_builder()
        .timeout(UPDATE_CHECK_TIMEOUT)
        .on_before_exit(move || {
            if let Some(runtime) = app_for_exit.try_state::<RuntimeManager>() {
                runtime.shutdown();
            }
        })
        .build()
        .map_err(|err| err.to_string())
}

pub async fn run_update_check(app: &AppHandle, silent: bool) -> Result<UpdaterStatus, String> {
    let coordinator = app.state::<UpdaterCoordinator>();
    let previous_available = coordinator.available_version();
    let initial = {
        let mut core = coordinator
            .core
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        core.begin_check(silent)
    };
    let Some(initial_status) = initial else {
        return Ok(coordinator.status());
    };
    if !silent {
        emit_updater_status(app, &initial_status);
    }

    let check_result = match build_tauri_updater(app) {
        Ok(updater) => updater.check().await.map_err(|err| err.to_string()),
        Err(err) => Err(err),
    };

    match check_result {
        Ok(Some(update)) => {
            let info = extract_update_info(&update);
            *coordinator
                .cached_update
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(update);
            let next_status = coordinator
                .core
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .finish_check_ok(Some(info), silent);
            if let Ok(store) = ConfigStore::from_home() {
                let _ = store.record_update_check_at_ms(now_unix_ms());
            }
            emit_updater_status(app, &next_status);
            Ok(next_status)
        }
        Ok(None) => {
            *coordinator
                .cached_update
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
            let next_status = coordinator
                .core
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .finish_check_ok(None, silent);
            if let Ok(store) = ConfigStore::from_home() {
                let _ = store.record_update_check_at_ms(now_unix_ms());
            }
            if !silent || previous_available.is_some() {
                emit_updater_status(app, &next_status);
            }
            Ok(next_status)
        }
        Err(raw_err) => {
            let locale = current_locale();
            let message = localize_check_error(locale, &raw_err);
            let next_status = coordinator
                .core
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .finish_check_err(message.clone(), silent);
            if !silent {
                emit_updater_status(app, &next_status);
                Err(message)
            } else {
                Ok(next_status)
            }
        }
    }
}

pub async fn run_update_install(app: &AppHandle) -> Result<UpdaterStatus, String> {
    let locale = current_locale();
    let coordinator = app.state::<UpdaterCoordinator>();

    let cached = coordinator
        .cached_update
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();

    let mut update = match cached {
        Some(existing) => existing,
        None => {
            let updater =
                build_tauri_updater(app).map_err(|err| localize_install_error(locale, &err))?;
            match updater.check().await {
                Ok(Some(fresh)) => {
                    *coordinator
                        .cached_update
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(fresh.clone());
                    fresh
                }
                Ok(None) => return Err(localize_no_update_error(locale)),
                Err(err) => {
                    let msg = localize_install_error(locale, &err.to_string());
                    let next_status = coordinator
                        .core
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .finish_install_err(msg.clone());
                    emit_updater_status(app, &next_status);
                    return Err(msg);
                }
            }
        }
    };

    update.timeout = Some(UPDATE_DOWNLOAD_TIMEOUT);
    let fallback_info = extract_update_info(&update);

    let downloading_status = {
        let mut core = coordinator
            .core
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        core.begin_install(Some(fallback_info), locale)?
    };
    emit_updater_status(app, &downloading_status);

    let mut last_emit = Instant::now()
        .checked_sub(PROGRESS_EMIT_MIN_INTERVAL)
        .unwrap_or_else(Instant::now);

    let download_result = update
        .download(
            |chunk_len, total_bytes| {
                let next_status = coordinator
                    .core
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .record_download_chunk(chunk_len, total_bytes);
                let finished_total = next_status
                    .progress
                    .as_ref()
                    .and_then(|p| p.total_bytes.map(|total| p.downloaded_bytes >= total))
                    .unwrap_or(false);
                if finished_total || last_emit.elapsed() >= PROGRESS_EMIT_MIN_INTERVAL {
                    last_emit = Instant::now();
                    emit_updater_status(app, &next_status);
                }
            },
            || {
                let installing_status = coordinator
                    .core
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .begin_installing_bytes();
                emit_updater_status(app, &installing_status);
            },
        )
        .await;

    let bytes = match download_result {
        Ok(bytes) => bytes,
        Err(err) => {
            let msg = localize_install_error(current_locale(), &err.to_string());
            let next_status = coordinator
                .core
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .finish_install_err(msg.clone());
            emit_updater_status(app, &next_status);
            return Err(msg);
        }
    };

    let update_for_install = update.clone();
    let install_result = tauri::async_runtime::spawn_blocking(move || {
        update_for_install
            .install(bytes)
            .map_err(|err| err.to_string())
    })
    .await
    .map_err(|err| err.to_string())
    .and_then(|inner| inner);

    if let Err(raw_err) = install_result {
        let msg = localize_install_error(current_locale(), &raw_err);
        let next_status = coordinator
            .core
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .finish_install_err(msg.clone());
        emit_updater_status(app, &next_status);
        return Err(msg);
    }

    let ready_status = coordinator
        .core
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .finish_install_ok();
    emit_updater_status(app, &ready_status);

    let app_for_restart = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(RESTART_AFTER_INSTALL_DELAY);
        if let Some(runtime) = app_for_restart.try_state::<RuntimeManager>() {
            runtime.shutdown();
        }
        tauri::process::restart(&app_for_restart.env());
    });

    Ok(ready_status)
}

pub fn spawn_manual_update_check(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let _ = run_update_check(&app, false).await;
    });
}

pub fn maybe_spawn_auto_update_check(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let should_check = ConfigStore::from_home()
            .and_then(|store| store.auto_update_check_schedule())
            .map(|(enabled, last_ms)| should_run_auto_update_check(enabled, last_ms, now_unix_ms()))
            .unwrap_or(false);
        if should_check {
            let _ = run_update_check(&app, true).await;
        }
    });
}

pub fn start_background_update_scheduler(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        std::thread::sleep(Duration::ZERO);
        let startup_delay = AUTO_UPDATE_STARTUP_DELAY;
        let poll_tick = AUTO_UPDATE_POLL_TICK;

        let sleep_async = |duration: Duration| async move {
            let _ = tauri::async_runtime::spawn_blocking(move || {
                std::thread::sleep(duration);
            })
            .await;
        };

        sleep_async(startup_delay).await;
        loop {
            let should_check = ConfigStore::from_home()
                .and_then(|store| store.auto_update_check_schedule())
                .map(|(enabled, last_ms)| {
                    should_run_auto_update_check(enabled, last_ms, now_unix_ms())
                })
                .unwrap_or(false);
            if should_check {
                let _ = run_update_check(&app, true).await;
            }
            sleep_async(poll_tick).await;
        }
    });
}
