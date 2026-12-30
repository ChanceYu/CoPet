pub mod agents;
pub mod app_state;
pub mod commands;
pub mod config_store;
pub mod diagnostics;
pub mod hook_runner;
pub mod i18n;
pub mod pet_context_menu;
pub mod pet_import;
pub mod pet_package;
pub mod pet_registry;
pub mod runtime_server;
pub mod runtime_state;
pub mod sound_pack;
pub mod updater;
pub mod window_placement;

use agents::{AdapterError, AdapterOperationResult, AdapterSummary, AgentManager};
use app_state::{AgentMessageDisplay, AppState, PetInteractionPrefs, PetWindowSize};
use config_store::{
    builtin_pets_dir, builtin_sounds_dir, resolve_builtin_asset_dir, set_builtin_pets_dir,
    set_builtin_sounds_dir, ConfigStore, PetImportResult,
};
use i18n::{default_locale, t, Locale, LocalePreference, MessageKey};
use pet_import::{PetImportCommitResult, PetImportPreviewBatch, PetImportSession};
use pet_package::PetSummary;
use runtime_server::{RuntimeManager, RuntimeSnapshot, RuntimeUpdate};
use sound_pack::SoundPackSummary;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;
use tauri::{
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu},
    tray::{TrayIcon, TrayIconBuilder},
    AppHandle, Emitter, EventTarget, Manager, WebviewWindow, WebviewWindowBuilder, Wry,
};
#[cfg(target_os = "macos")]
use tauri_nspanel::WebviewWindowExt;
use updater::{UpdaterCoordinator, UpdaterStatus};
use window_placement::{
    apply_pet_window_size_for_startup, install_pet_window_z_order_guard, keep_pet_window_on_top,
    pet_window_event_needs_z_order_reassertion, prepare_settings_window_for_interaction,
    schedule_pet_window_z_order_reassertions,
};

const APP_STATE_CHANGED_EVENT: &str = "copet-app-state-changed";
const ADAPTERS_CHANGED_EVENT: &str = "copet-adapters-changed";
const PET_WINDOW_VISIBILITY_CHANGED_EVENT: &str = "copet-pet-window-visibility-changed";
const SETTINGS_WINDOW_HIDDEN_EVENT: &str = "copet-settings-window-hidden";

fn resolve_builtin_pets_dir(app: &tauri::App) -> Option<PathBuf> {
    let resource_dir = app.path().resource_dir().ok();
    let exe = std::env::current_exe().ok();
    let exe_dir = exe.as_deref().and_then(std::path::Path::parent);
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    resolve_builtin_asset_dir(
        resource_dir.as_deref(),
        exe_dir,
        Some(manifest_dir),
        "assets/pets",
    )
}

fn resolve_builtin_sounds_dir(app: &tauri::App) -> Option<PathBuf> {
    let resource_dir = app.path().resource_dir().ok();
    let exe = std::env::current_exe().ok();
    let exe_dir = exe.as_deref().and_then(std::path::Path::parent);
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    resolve_builtin_asset_dir(
        resource_dir.as_deref(),
        exe_dir,
        Some(manifest_dir),
        "assets/sounds",
    )
}

fn configure_builtin_assets(app: &tauri::App) {
    if let Some(dir) = resolve_builtin_pets_dir(app) {
        set_builtin_pets_dir(dir.clone());
        let _ = app.asset_protocol_scope().allow_directory(&dir, true);
    }
    if let Some(dir) = builtin_pets_dir() {
        let _ = app.asset_protocol_scope().allow_directory(&dir, true);
    }

    if let Some(dir) = resolve_builtin_sounds_dir(app) {
        set_builtin_sounds_dir(dir.clone());
        let _ = app.asset_protocol_scope().allow_directory(&dir, true);
    }
    if let Some(dir) = builtin_sounds_dir() {
        let _ = app.asset_protocol_scope().allow_directory(&dir, true);
    }
    if let Ok(store) = ConfigStore::from_home() {
        let previews_dir = store.pet_previews_dir();
        let _ = std::fs::create_dir_all(&previews_dir);
        let _ = app
            .asset_protocol_scope()
            .allow_directory(&previews_dir, true);
    }
}

/// Resolve built-in asset directories from the executable's location before
/// the Tauri app is built. This covers bundled layouts (`exe_dir/assets/...`,
/// macOS `Contents/Resources/assets/...`) and Cargo/`tauri-build` layouts
/// (`exe_dir/build/assets/...`) even before `tauri::App` exists.
fn init_builtin_dirs_from_exe() {
    let exe = std::env::current_exe().ok();
    let exe_dir = exe.as_deref().and_then(std::path::Path::parent);
    if let Some(pets) = resolve_builtin_asset_dir(None, exe_dir, None, "assets/pets") {
        set_builtin_pets_dir(pets);
    }
    if let Some(sounds) = resolve_builtin_asset_dir(None, exe_dir, None, "assets/sounds") {
        set_builtin_sounds_dir(sounds);
    }
}

const TRAY_MENU_BRAND_HEADER_ID: &str = "brand-header";
const TRAY_MENU_VISIBILITY_ID: &str = "toggle-visibility";
const TRAY_MENU_MESSAGES_ID: &str = "toggle-messages";
const TRAY_MENU_RESET_POSITION_ID: &str = "reset-pet-position";
const TRAY_MENU_PETS_ID: &str = "open-pets";
const TRAY_MENU_AGENTS_ID: &str = "open-agents";
const TRAY_MENU_PREFERENCES_ID: &str = "open-preferences";
const TRAY_MENU_ABOUT_ID: &str = "open-about";
const TRAY_MENU_CHECK_UPDATES_ID: &str = "check-updates";
const TRAY_MENU_LANGUAGE_SUBMENU_ID: &str = "language-submenu";
const TRAY_MENU_LANG_EN_ID: &str = "lang-en-us";
const TRAY_MENU_LANG_ZH_ID: &str = "lang-zh-cn";
const TRAY_MENU_QUIT_ID: &str = "quit-app";

const SETTINGS_SECTION_PETS: &str = "pets";
const SETTINGS_SECTION_AGENTS: &str = "agents";
const SETTINGS_SECTION_PREFERENCES: &str = "preferences";
const SETTINGS_SECTION_ABOUT: &str = "about";

const SETTINGS_NAVIGATE_EVENT: &str = "copet-navigate-to-section";
const SETTINGS_INITIAL_SECTION_GLOBAL: &str = "__COPET_INITIAL_SETTINGS_SECTION__";
// One vsync frame at 60 Hz, plus a small pad for IPC + React commit. The
// webview receives the navigate event and paints the target tab within this
// window on a hot React tree; if it doesn't, a brief flicker is the worst
// case, never a wrong-tab paint after a longer wait.
const SETTINGS_NAVIGATE_PAINT_DELAY: Duration = Duration::from_millis(20);
const SETTINGS_IDLE_DESTROY_TIMEOUT: Duration = Duration::from_secs(5 * 60);

#[derive(Default)]
struct AdapterListCache {
    adapters: Mutex<Option<Vec<AdapterSummary>>>,
}

#[derive(Default)]
struct SettingsWindowLifecycle {
    hide_generation: Mutex<u64>,
}

struct TrayMenuHandles {
    brand: MenuItem<Wry>,
    visibility: MenuItem<Wry>,
    messages: MenuItem<Wry>,
    reset_position: MenuItem<Wry>,
    pets: MenuItem<Wry>,
    agents: MenuItem<Wry>,
    preferences: MenuItem<Wry>,
    about: MenuItem<Wry>,
    check_updates: MenuItem<Wry>,
    language_menu: Submenu<Wry>,
    language_en: CheckMenuItem<Wry>,
    language_zh: CheckMenuItem<Wry>,
    quit: MenuItem<Wry>,
}

fn current_locale() -> Locale {
    ConfigStore::from_home()
        .and_then(|store| store.effective_locale())
        .unwrap_or_else(|_| default_locale())
}

fn localize_store_error(error: config_store::StoreError) -> String {
    error.localized_message(current_locale())
}

fn localize_adapter_error(error: AdapterError) -> String {
    match current_locale() {
        Locale::EnUs => error.to_string(),
        Locale::ZhCn => match error {
            AdapterError::UnknownAdapter(adapter_id) => format!("未知适配器 '{adapter_id}'"),
            AdapterError::Io(error) => format!("I/O 错误：{error}"),
            AdapterError::Json(error) => format!("JSON 错误：{error}"),
            AdapterError::InvalidJson(path) => {
                format!("拒绝覆盖无效的 JSON 文件 {}", path.to_string_lossy())
            }
            AdapterError::InvalidToml(path) => {
                format!("TOML 文件无效：{}", path.to_string_lossy())
            }
            AdapterError::HookHash(error) => format!("计算钩子信任哈希失败：{error}"),
            AdapterError::AgentExecutableMissing { display_name } => {
                format!("{display_name} 未安装或不在 PATH 中")
            }
            AdapterError::UnsupportedPlatform {
                display_name,
                platform,
            } => {
                format!("{display_name} 钩子暂不支持 {platform}")
            }
            AdapterError::UnmanagedOpenCodePlugin(path) => {
                format!(
                    "OpenCode 插件目录已存在且不是 CoPet 管理：{}",
                    path.to_string_lossy()
                )
            }
            AdapterError::UnmanagedOpenCodePluginRemoval(path) => {
                format!(
                    "OpenCode 插件目录不是 CoPet 管理，拒绝删除：{}",
                    path.to_string_lossy()
                )
            }
            AdapterError::UnmanagedPiExtension(path) => {
                format!(
                    "Pi 扩展目录已存在且不是 CoPet 管理：{}",
                    path.to_string_lossy()
                )
            }
            AdapterError::UnmanagedPiExtensionRemoval(path) => {
                format!(
                    "Pi 扩展目录不是 CoPet 管理，拒绝删除：{}",
                    path.to_string_lossy()
                )
            }
        },
    }
}

#[tauri::command]
async fn get_app_state() -> Result<AppState, String> {
    // Pet and sound-pack discovery performs synchronous filesystem work. Keep
    // it off the main thread so the transparent settings window can paint.
    tauri::async_runtime::spawn_blocking(|| {
        ConfigStore::from_home()
            .and_then(|store| store.app_state())
            .map_err(localize_store_error)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn select_pet(app: tauri::AppHandle, pet_id: String) -> Result<AppState, String> {
    let state = tauri::async_runtime::spawn_blocking(move || {
        ConfigStore::from_home()
            .and_then(|store| store.select_pet(&pet_id))
            .map_err(localize_store_error)
    })
    .await
    .map_err(|error| error.to_string())??;
    emit_app_state_changed(&app, &state)?;
    Ok(state)
}

#[tauri::command]
async fn select_sound_pack(
    app: tauri::AppHandle,
    sound_pack_id: String,
) -> Result<AppState, String> {
    let state = tauri::async_runtime::spawn_blocking(move || {
        ConfigStore::from_home()
            .and_then(|store| store.select_sound_pack(&sound_pack_id))
            .map_err(localize_store_error)
    })
    .await
    .map_err(|error| error.to_string())??;
    emit_app_state_changed(&app, &state)?;
    Ok(state)
}

#[tauri::command]
fn set_pet_window_size(app: tauri::AppHandle, size: PetWindowSize) -> Result<AppState, String> {
    let state = ConfigStore::from_home()
        .and_then(|store| store.set_pet_window_size(size))
        .map_err(localize_store_error)?;
    emit_app_state_changed(&app, &state)?;
    Ok(state)
}

#[tauri::command]
fn set_locale_preference(
    app: tauri::AppHandle,
    locale_preference: LocalePreference,
) -> Result<AppState, String> {
    let state = ConfigStore::from_home()
        .and_then(|store| store.set_locale_preference(locale_preference))
        .map_err(localize_store_error)?;
    emit_app_state_changed(&app, &state)?;
    refresh_tray_menu(&app, &state);
    let _ = install_app_menu(&app, state.locale_preference.effective_locale());
    Ok(state)
}

#[cfg(target_os = "macos")]
fn install_app_menu<M: Manager<Wry>>(manager: &M, locale: Locale) -> tauri::Result<()> {
    use tauri::menu::AboutMetadata;

    let app_name = "CoPet";
    let about_metadata = AboutMetadata {
        name: Some(app_name.to_string()),
        version: Some(env!("CARGO_PKG_VERSION").to_string()),
        ..Default::default()
    };

    let app_submenu = Submenu::with_items(
        manager,
        app_name,
        true,
        &[
            &PredefinedMenuItem::about(
                manager,
                Some(t(locale, MessageKey::AppMenuAbout)),
                Some(about_metadata),
            )?,
            &PredefinedMenuItem::separator(manager)?,
            &PredefinedMenuItem::services(manager, Some(t(locale, MessageKey::AppMenuServices)))?,
            &PredefinedMenuItem::separator(manager)?,
            &PredefinedMenuItem::hide(manager, Some(t(locale, MessageKey::AppMenuHide)))?,
            &PredefinedMenuItem::hide_others(
                manager,
                Some(t(locale, MessageKey::AppMenuHideOthers)),
            )?,
            &PredefinedMenuItem::show_all(manager, Some(t(locale, MessageKey::AppMenuShowAll)))?,
            &PredefinedMenuItem::separator(manager)?,
            &PredefinedMenuItem::quit(manager, Some(t(locale, MessageKey::AppMenuQuit)))?,
        ],
    )?;

    // Edit / Window submenus preserve the system text-input and window
    // shortcuts that ship in Tauri's default menu (cmd+C/V/X/Z/A, cmd+M, cmd+W).
    let edit_submenu = Submenu::with_items(
        manager,
        t(locale, MessageKey::AppMenuEdit),
        true,
        &[
            &PredefinedMenuItem::undo(manager, None)?,
            &PredefinedMenuItem::redo(manager, None)?,
            &PredefinedMenuItem::separator(manager)?,
            &PredefinedMenuItem::cut(manager, None)?,
            &PredefinedMenuItem::copy(manager, None)?,
            &PredefinedMenuItem::paste(manager, None)?,
            &PredefinedMenuItem::select_all(manager, None)?,
        ],
    )?;

    let window_submenu = Submenu::with_items(
        manager,
        t(locale, MessageKey::AppMenuWindow),
        true,
        &[
            &PredefinedMenuItem::minimize(manager, None)?,
            &PredefinedMenuItem::close_window(manager, None)?,
        ],
    )?;

    let menu = Menu::with_items(manager, &[&app_submenu, &edit_submenu, &window_submenu])?;
    manager.app_handle().set_menu(menu)?;
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn install_app_menu<M: Manager<Wry>>(_manager: &M, _locale: Locale) -> tauri::Result<()> {
    Ok(())
}

pub fn refresh_tray_menu(app: &AppHandle, state: &AppState) {
    let Some(handles) = app.try_state::<TrayMenuHandles>() else {
        return;
    };
    let locale = state.locale_preference.effective_locale();
    let pet_visible = app
        .get_webview_window("pet")
        .and_then(|window| window.is_visible().ok())
        .unwrap_or(true);

    let _ = handles.brand.set_text(format!(
        "{} · v{}",
        t(locale, MessageKey::TrayBrand),
        env!("CARGO_PKG_VERSION")
    ));
    let _ = handles.visibility.set_text(t(
        locale,
        if pet_visible {
            MessageKey::TrayHidePet
        } else {
            MessageKey::TrayShowPet
        },
    ));
    let _ = handles.messages.set_text(t(
        locale,
        if state.agent_message_visible {
            MessageKey::TrayHideMessages
        } else {
            MessageKey::TrayShowMessages
        },
    ));
    let _ = handles
        .reset_position
        .set_text(t(locale, MessageKey::TrayResetPosition));
    let _ = handles.pets.set_text(t(locale, MessageKey::TrayPets));
    let _ = handles.agents.set_text(t(locale, MessageKey::TrayAgents));
    let _ = handles
        .preferences
        .set_text(t(locale, MessageKey::TrayPreferences));
    let _ = handles.about.set_text(t(locale, MessageKey::TrayAbout));
    let _ = handles
        .check_updates
        .set_text(t(locale, MessageKey::TrayCheckForUpdates));
    let _ = handles
        .language_menu
        .set_text(t(locale, MessageKey::TrayLanguageMenu));
    let _ = handles
        .language_en
        .set_text(t(locale, MessageKey::TrayLanguageEnglish));
    let _ = handles
        .language_zh
        .set_text(t(locale, MessageKey::TrayLanguageChinese));
    let _ = handles.quit.set_text(t(locale, MessageKey::TrayQuit));

    let pref = state.locale_preference;
    let _ = handles
        .language_en
        .set_checked(matches!(pref, LocalePreference::EnUs));
    let _ = handles
        .language_zh
        .set_checked(matches!(pref, LocalePreference::ZhCn));
}

fn handle_toggle_visibility(app: &AppHandle) -> Result<(), String> {
    toggle_pet_window_visibility(app.clone())?;
    Ok(())
}

fn handle_toggle_messages(app: &AppHandle) -> Result<(), String> {
    let store = ConfigStore::from_home().map_err(localize_store_error)?;
    let current = store.app_state().map_err(localize_store_error)?;
    let new_state = store
        .set_agent_message_visible(!current.agent_message_visible)
        .map_err(localize_store_error)?;
    emit_app_state_changed(app, &new_state)?;
    refresh_tray_menu(app, &new_state);
    Ok(())
}

fn handle_reset_position(app: &AppHandle) -> Result<(), String> {
    commands::reset_pet_window_position(app.clone())
}

fn handle_set_locale(app: &AppHandle, preference: LocalePreference) -> Result<(), String> {
    set_locale_preference(app.clone(), preference)?;
    Ok(())
}

fn navigate_to_settings_section(app: &AppHandle, section: &'static str) -> Result<(), String> {
    show_settings_window_with_initial_section(app, Some(section))
}

fn spawn_navigate_to_settings_section(app: &AppHandle, section: &'static str) {
    // Run on a worker thread so the tray-menu handler returns immediately
    // and the main thread isn't blocked by the paint-delay sleep.
    let app_clone = app.clone();
    std::thread::spawn(move || {
        let _ = navigate_to_settings_section(&app_clone, section);
    });
}

#[tauri::command]
fn set_agent_message_visible(app: tauri::AppHandle, visible: bool) -> Result<AppState, String> {
    let state = ConfigStore::from_home()
        .and_then(|store| store.set_agent_message_visible(visible))
        .map_err(localize_store_error)?;
    emit_app_state_changed(&app, &state)?;
    refresh_tray_menu(&app, &state);
    Ok(state)
}

#[tauri::command]
fn toggle_pet_window_visibility(app: tauri::AppHandle) -> Result<bool, String> {
    let Some(window) = app.get_webview_window("pet") else {
        return Err("pet window was not found".to_string());
    };
    let visible = window.is_visible().map_err(|error| error.to_string())?;
    if visible {
        window.hide().map_err(|error| error.to_string())?;
    } else {
        // Re-apply the full z-order policy synchronously instead of a plain
        // tauri show call. [NSWindow makeKeyAndOrderFront:] does not reliably
        // land an NSPanel onto another app's fullscreen Space; the panel
        // needs its CanJoinAllSpaces collection behavior and screen-saver
        // level re-asserted, plus orderFrontRegardless, before the user
        // sees it. The async reassertion guard scheduled below would do
        // this eventually, but the first delay-0 tick still trampolines
        // through run_on_main_thread which is too late.
        keep_pet_window_on_top(&window).map_err(|error| error.to_string())?;
        schedule_pet_window_z_order_reassertions(&app);
    }
    let state = ConfigStore::from_home()
        .and_then(|store| store.app_state())
        .map_err(localize_store_error)?;
    refresh_tray_menu(&app, &state);
    let next_visible = !visible;
    emit_pet_window_visibility_changed(&app, next_visible);
    Ok(next_visible)
}

#[tauri::command]
fn get_pet_window_visible(app: tauri::AppHandle) -> Result<bool, String> {
    let Some(window) = app.get_webview_window("pet") else {
        return Err("pet window was not found".to_string());
    };
    window.is_visible().map_err(|error| error.to_string())
}

#[tauri::command]
fn set_agent_message_display(
    app: tauri::AppHandle,
    agent_message_display: AgentMessageDisplay,
) -> Result<AppState, String> {
    let state = ConfigStore::from_home()
        .and_then(|store| store.set_agent_message_display(agent_message_display))
        .map_err(localize_store_error)?;
    emit_app_state_changed(&app, &state)?;
    Ok(state)
}

#[tauri::command]
fn set_pet_interactions(
    app: tauri::AppHandle,
    prefs: PetInteractionPrefs,
) -> Result<AppState, String> {
    let state = ConfigStore::from_home()
        .and_then(|store| store.set_pet_interactions(prefs))
        .map_err(localize_store_error)?;
    emit_app_state_changed(&app, &state)?;
    Ok(state)
}

#[tauri::command]
fn set_auto_check_updates(
    app: tauri::AppHandle,
    auto_check_updates: bool,
) -> Result<AppState, String> {
    let state = ConfigStore::from_home()
        .and_then(|store| store.set_auto_check_updates(auto_check_updates))
        .map_err(localize_store_error)?;
    emit_app_state_changed(&app, &state)?;
    if auto_check_updates {
        updater::maybe_spawn_auto_update_check(app);
    }
    Ok(state)
}

#[tauri::command]
fn get_updater_status(app: tauri::AppHandle) -> Result<UpdaterStatus, String> {
    Ok(app.state::<UpdaterCoordinator>().status())
}

#[tauri::command]
async fn check_for_update(app: tauri::AppHandle) -> Result<UpdaterStatus, String> {
    updater::run_update_check(&app, false).await
}

#[tauri::command]
async fn install_update(app: tauri::AppHandle) -> Result<UpdaterStatus, String> {
    updater::run_update_install(&app).await
}

#[tauri::command]
async fn list_pets() -> Result<Vec<PetSummary>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        ConfigStore::from_home()
            .and_then(|store| store.list_pets())
            .map_err(localize_store_error)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn list_sound_packs() -> Result<Vec<SoundPackSummary>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        ConfigStore::from_home()
            .and_then(|store| store.list_sound_packs())
            .map_err(localize_store_error)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn list_codex_pets() -> Result<Vec<PetSummary>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        ConfigStore::from_home()
            .and_then(|store| store.list_codex_pets_from_home())
            .map_err(localize_store_error)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn install_codex_pet(app: tauri::AppHandle, pet_id: String) -> Result<AppState, String> {
    let state = tauri::async_runtime::spawn_blocking(move || {
        ConfigStore::from_home()
            .and_then(|store| store.install_codex_pet_from_home(&pet_id))
            .map_err(localize_store_error)
    })
    .await
    .map_err(|error| error.to_string())??;
    emit_app_state_changed(&app, &state)?;
    Ok(state)
}

#[tauri::command]
async fn import_codex_pets() -> Result<PetImportResult, String> {
    tauri::async_runtime::spawn_blocking(|| {
        ConfigStore::from_home()
            .and_then(|store| store.import_codex_pets_from_home())
            .map_err(localize_store_error)
    })
    .await
    .map_err(|error| error.to_string())?
}

pub fn create_pet_import_session() -> Result<PetImportSession, String> {
    ConfigStore::from_home()
        .and_then(|store| pet_import::create_import_session(&store))
        .map_err(localize_store_error)
}

mod pet_import_commands {
    use super::*;

    #[tauri::command]
    pub(super) async fn create_pet_import_session() -> Result<PetImportSession, String> {
        tauri::async_runtime::spawn_blocking(super::create_pet_import_session)
            .await
            .map_err(|error| error.to_string())?
    }
}

#[tauri::command]
async fn preview_codex_pet_imports(session_id: String) -> Result<PetImportPreviewBatch, String> {
    tauri::async_runtime::spawn_blocking(move || {
        ConfigStore::from_home()
            .and_then(|store| {
                let locale = store.effective_locale()?;
                let home = dirs::home_dir().ok_or(config_store::StoreError::MissingHome)?;
                pet_import::preview_codex_imports(&store, &session_id, &home.join(".codex/pets"))
                    .map(|batch| pet_import::localize_preview_batch_partial_errors(batch, locale))
            })
            .map_err(localize_store_error)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn preview_pet_import_folders(
    session_id: String,
    folder_paths: Vec<String>,
) -> Result<PetImportPreviewBatch, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let paths = folder_paths
            .into_iter()
            .map(PathBuf::from)
            .collect::<Vec<_>>();
        ConfigStore::from_home()
            .and_then(|store| {
                let locale = store.effective_locale()?;
                pet_import::preview_folder_imports(&store, &session_id, &paths)
                    .map(|batch| pet_import::localize_preview_batch_partial_errors(batch, locale))
            })
            .map_err(localize_store_error)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn commit_pet_import_previews(
    app: tauri::AppHandle,
    session_id: String,
    preview_ids: Vec<String>,
) -> Result<PetImportCommitResult, String> {
    let result = tauri::async_runtime::spawn_blocking(move || {
        ConfigStore::from_home()
            .and_then(|store| {
                let locale = store.effective_locale()?;
                pet_import::commit_import_previews(&store, &session_id, &preview_ids)
                    .map(|result| pet_import::localize_commit_result_partial_errors(result, locale))
            })
            .map_err(localize_store_error)
    })
    .await
    .map_err(|error| error.to_string())??;
    emit_app_state_changed(&app, &result.state)?;
    Ok(result)
}

#[tauri::command]
async fn discard_pet_import_previews(session_id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        ConfigStore::from_home()
            .and_then(|store| pet_import::discard_import_session(&store, &session_id))
            .map_err(localize_store_error)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
fn get_downloads_dir() -> Option<String> {
    dirs::download_dir().map(|path| path.to_string_lossy().into_owned())
}

#[tauri::command]
async fn import_pet_files(
    app: tauri::AppHandle,
    manifest_json: String,
    sprite_file_name: String,
    sprite_bytes: Vec<u8>,
) -> Result<AppState, String> {
    let state = tauri::async_runtime::spawn_blocking(move || {
        ConfigStore::from_home()
            .and_then(|store| {
                store.import_pet_files(&manifest_json, &sprite_file_name, sprite_bytes)
            })
            .map_err(localize_store_error)
    })
    .await
    .map_err(|error| error.to_string())??;
    emit_app_state_changed(&app, &state)?;
    Ok(state)
}

#[tauri::command]
async fn import_pet_folder(app: tauri::AppHandle, folder_path: String) -> Result<AppState, String> {
    let state = tauri::async_runtime::spawn_blocking(move || {
        ConfigStore::from_home()
            .and_then(|store| store.import_pet_folder(&PathBuf::from(folder_path)))
            .map_err(localize_store_error)
    })
    .await
    .map_err(|error| error.to_string())??;
    emit_app_state_changed(&app, &state)?;
    Ok(state)
}

#[tauri::command]
async fn remove_pet(app: tauri::AppHandle, pet_id: String) -> Result<AppState, String> {
    let state = tauri::async_runtime::spawn_blocking(move || {
        ConfigStore::from_home()
            .and_then(|store| store.remove_pet(&pet_id))
            .map_err(localize_store_error)
    })
    .await
    .map_err(|error| error.to_string())??;
    emit_app_state_changed(&app, &state)?;
    Ok(state)
}

#[tauri::command]
fn get_runtime_status(app: tauri::AppHandle) -> RuntimeSnapshot {
    app.try_state::<RuntimeManager>()
        .map(|runtime| runtime.snapshot())
        .unwrap_or(RuntimeSnapshot {
            port: 0,
            endpoint: String::new(),
            current_state: runtime_state::DerivedPetState::idle(),
            messages: Vec::new(),
            accepted_events: 0,
            rejected_events: 0,
        })
}

fn emit_app_state_changed(app: &tauri::AppHandle, state: &AppState) -> Result<(), String> {
    for label in ["pet", "settings"] {
        app.emit_to(
            EventTarget::webview_window(label),
            APP_STATE_CHANGED_EVENT,
            state,
        )
        .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn emit_pet_window_visibility_changed(app: &tauri::AppHandle, visible: bool) {
    let _ = app.emit_to(
        EventTarget::webview_window("settings"),
        PET_WINDOW_VISIBILITY_CHANGED_EVENT,
        visible,
    );
}

fn emit_runtime_update(app: &tauri::AppHandle, state: RuntimeUpdate) {
    dev_log_app(
        "emit.pet-state-changed",
        serde_json::json!({
            "currentState": &state.current_state,
            "messages": &state.messages,
        }),
    );
    for label in ["pet", "settings"] {
        let _ = app.emit_to(
            EventTarget::webview_window(label),
            "pet-state-changed",
            state.clone(),
        );
    }
}

fn settings_window_not_found_message() -> String {
    t(current_locale(), MessageKey::SettingsWindowNotFound).to_string()
}

fn settings_initial_section_script(section: &str) -> String {
    let section_json = serde_json::to_string(section).unwrap_or_else(|_| "\"pets\"".to_string());
    format!("window.{SETTINGS_INITIAL_SECTION_GLOBAL} = {section_json};")
}

fn settings_window_config(
    app: &tauri::AppHandle,
) -> Result<tauri::utils::config::WindowConfig, String> {
    app.config()
        .app
        .windows
        .iter()
        .find(|config| config.label == "settings")
        .cloned()
        .ok_or_else(settings_window_not_found_message)
}

fn get_or_create_settings_window(
    app: &tauri::AppHandle,
    initial_section: Option<&str>,
) -> Result<(WebviewWindow<Wry>, bool), String> {
    if let Some(window) = app.get_webview_window("settings") {
        return Ok((window, false));
    }

    let config = settings_window_config(app)?;
    let mut builder = WebviewWindowBuilder::from_config(app, &config)
        .map_err(|error| error.to_string())?
        .visible(false);
    if let Some(section) = initial_section {
        builder = builder.initialization_script(settings_initial_section_script(section));
    }

    match builder.build() {
        Ok(window) => Ok((window, true)),
        Err(error) => app
            .get_webview_window("settings")
            .map(|window| (window, false))
            .ok_or_else(|| error.to_string()),
    }
}

fn reveal_settings_window(
    app: &tauri::AppHandle,
    window: &WebviewWindow<Wry>,
) -> Result<(), String> {
    window.show().map_err(|error| error.to_string())?;
    prepare_settings_window_for_interaction(app);
    window.set_focus().map_err(|error| error.to_string())?;
    schedule_pet_window_z_order_reassertions(app);
    Ok(())
}

fn cancel_settings_window_idle_destroy(app: &AppHandle) {
    if let Some(lifecycle) = app.try_state::<SettingsWindowLifecycle>() {
        let mut generation = lifecycle
            .hide_generation
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *generation = generation.wrapping_add(1);
    }
}

fn schedule_settings_window_idle_destroy(app: &AppHandle, timeout: Duration) {
    let Some(lifecycle) = app.try_state::<SettingsWindowLifecycle>() else {
        return;
    };
    let active_generation = {
        let mut generation = lifecycle
            .hide_generation
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *generation = generation.wrapping_add(1);
        *generation
    };

    let app_clone = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(timeout);
        let should_destroy = app_clone
            .try_state::<SettingsWindowLifecycle>()
            .is_some_and(|state| {
                *state
                    .hide_generation
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    == active_generation
            });
        if !should_destroy {
            return;
        }
        let app_for_main = app_clone.clone();
        let _ = app_clone.run_on_main_thread(move || {
            let still_idle = app_for_main
                .try_state::<SettingsWindowLifecycle>()
                .is_some_and(|state| {
                    *state
                        .hide_generation
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        == active_generation
                });
            if !still_idle {
                return;
            }
            if let Some(window) = app_for_main.get_webview_window("settings") {
                if matches!(window.is_visible(), Ok(false)) {
                    let _ = window.destroy();
                }
            }
        });
    });
}

fn show_settings_window_with_initial_section(
    app: &tauri::AppHandle,
    initial_section: Option<&str>,
) -> Result<(), String> {
    cancel_settings_window_idle_destroy(app);
    let (window, created) = get_or_create_settings_window(app, initial_section)?;
    if !created {
        let target_section = initial_section.unwrap_or(SETTINGS_SECTION_PETS);
        let already_visible = window.is_visible().unwrap_or(false);
        if initial_section.is_some() || !already_visible {
            // Existing settings webviews already have a listener. Emit before
            // showing so the target tab can paint before the OS reveals it.
            app.emit_to(
                EventTarget::webview_window("settings"),
                SETTINGS_NAVIGATE_EVENT,
                target_section,
            )
            .map_err(|error| error.to_string())?;
            std::thread::sleep(SETTINGS_NAVIGATE_PAINT_DELAY);
        }
    }
    reveal_settings_window(app, &window)
}

fn show_settings_window(app: &tauri::AppHandle) -> Result<(), String> {
    show_settings_window_with_initial_section(app, None)
}

#[tauri::command]
async fn open_settings_window(app: tauri::AppHandle) -> Result<(), String> {
    show_settings_window(&app)
}

pub fn tray_icon_asset_for_os(target_os: &str) -> (&'static [u8], bool) {
    if target_os == "macos" {
        (include_bytes!("../icons/tray.png"), true)
    } else {
        (include_bytes!("../icons/tray-color.png"), false)
    }
}

fn install_tray_menu(app: &mut tauri::App, locale: Locale) -> tauri::Result<()> {
    let brand_text = format!(
        "{} · v{}",
        t(locale, MessageKey::TrayBrand),
        env!("CARGO_PKG_VERSION")
    );
    // Brand header: disabled so it can't be clicked, just shows app name + version.
    let brand = MenuItem::with_id(
        app,
        TRAY_MENU_BRAND_HEADER_ID,
        brand_text,
        false,
        None::<&str>,
    )?;
    let visibility = MenuItem::with_id(
        app,
        TRAY_MENU_VISIBILITY_ID,
        t(locale, MessageKey::TrayHidePet),
        true,
        None::<&str>,
    )?;
    let messages = MenuItem::with_id(
        app,
        TRAY_MENU_MESSAGES_ID,
        t(locale, MessageKey::TrayHideMessages),
        true,
        None::<&str>,
    )?;
    let reset_position = MenuItem::with_id(
        app,
        TRAY_MENU_RESET_POSITION_ID,
        t(locale, MessageKey::TrayResetPosition),
        true,
        None::<&str>,
    )?;
    let pets = MenuItem::with_id(
        app,
        TRAY_MENU_PETS_ID,
        t(locale, MessageKey::TrayPets),
        true,
        None::<&str>,
    )?;
    let agents = MenuItem::with_id(
        app,
        TRAY_MENU_AGENTS_ID,
        t(locale, MessageKey::TrayAgents),
        true,
        None::<&str>,
    )?;
    let preferences = MenuItem::with_id(
        app,
        TRAY_MENU_PREFERENCES_ID,
        t(locale, MessageKey::TrayPreferences),
        true,
        None::<&str>,
    )?;
    let about = MenuItem::with_id(
        app,
        TRAY_MENU_ABOUT_ID,
        t(locale, MessageKey::TrayAbout),
        true,
        None::<&str>,
    )?;
    let check_updates = MenuItem::with_id(
        app,
        TRAY_MENU_CHECK_UPDATES_ID,
        t(locale, MessageKey::TrayCheckForUpdates),
        true,
        None::<&str>,
    )?;
    let language_en = CheckMenuItem::with_id(
        app,
        TRAY_MENU_LANG_EN_ID,
        t(locale, MessageKey::TrayLanguageEnglish),
        true,
        false,
        None::<&str>,
    )?;
    let language_zh = CheckMenuItem::with_id(
        app,
        TRAY_MENU_LANG_ZH_ID,
        t(locale, MessageKey::TrayLanguageChinese),
        true,
        false,
        None::<&str>,
    )?;
    let language_menu = Submenu::with_id(
        app,
        TRAY_MENU_LANGUAGE_SUBMENU_ID,
        t(locale, MessageKey::TrayLanguageMenu),
        true,
    )?;
    language_menu.append(&language_en)?;
    language_menu.append(&language_zh)?;
    let quit = MenuItem::with_id(
        app,
        TRAY_MENU_QUIT_ID,
        t(locale, MessageKey::TrayQuit),
        true,
        None::<&str>,
    )?;
    let separator_after_brand = PredefinedMenuItem::separator(app)?;
    let separator_after_reset = PredefinedMenuItem::separator(app)?;
    let separator_after_settings = PredefinedMenuItem::separator(app)?;
    let separator_before_quit = PredefinedMenuItem::separator(app)?;

    let menu = Menu::with_items(
        app,
        &[
            &brand,
            &separator_after_brand,
            &visibility,
            &messages,
            &reset_position,
            &separator_after_reset,
            &pets,
            &agents,
            &preferences,
            &about,
            &check_updates,
            &separator_after_settings,
            &language_menu,
            &separator_before_quit,
            &quit,
        ],
    )?;

    let (tray_icon_bytes, tray_icon_as_template) = tray_icon_asset_for_os(std::env::consts::OS);
    let tray_icon = tauri::image::Image::from_bytes(tray_icon_bytes)?;
    let tray = TrayIconBuilder::with_id("copet")
        .tooltip("CoPet")
        .icon(tray_icon)
        .icon_as_template(tray_icon_as_template)
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id().as_ref() {
            TRAY_MENU_BRAND_HEADER_ID => { /* disabled, never fires */ }
            TRAY_MENU_VISIBILITY_ID => {
                let _ = handle_toggle_visibility(app);
            }
            TRAY_MENU_MESSAGES_ID => {
                let _ = handle_toggle_messages(app);
            }
            TRAY_MENU_RESET_POSITION_ID => {
                let _ = handle_reset_position(app);
            }
            TRAY_MENU_PETS_ID => spawn_navigate_to_settings_section(app, SETTINGS_SECTION_PETS),
            TRAY_MENU_AGENTS_ID => spawn_navigate_to_settings_section(app, SETTINGS_SECTION_AGENTS),
            TRAY_MENU_PREFERENCES_ID => {
                spawn_navigate_to_settings_section(app, SETTINGS_SECTION_PREFERENCES)
            }
            TRAY_MENU_ABOUT_ID => spawn_navigate_to_settings_section(app, SETTINGS_SECTION_ABOUT),
            TRAY_MENU_CHECK_UPDATES_ID => {
                spawn_navigate_to_settings_section(app, SETTINGS_SECTION_ABOUT);
                let should_check = app
                    .try_state::<UpdaterCoordinator>()
                    .map(|coordinator| coordinator.should_trigger_check_from_tray())
                    .unwrap_or(true);
                if should_check {
                    updater::spawn_manual_update_check(app.clone());
                }
            }
            TRAY_MENU_LANG_EN_ID => {
                let _ = handle_set_locale(app, LocalePreference::EnUs);
            }
            TRAY_MENU_LANG_ZH_ID => {
                let _ = handle_set_locale(app, LocalePreference::ZhCn);
            }
            TRAY_MENU_QUIT_ID => {
                // Tauri 2's `app.exit` on macOS does not reliably reach
                // `process::exit` — NSApplication can intercept the terminate
                // event and leave the run loop alive. We release our own
                // resources, then hard-exit so the `tauri dev` parent observes
                // the child exit and can attempt to reap its before-dev tree.
                //
                // We avoid `cleanup_before_exit()` here because in Tauri 2 it
                // can re-enter window close handlers (which themselves want to
                // call cleanup_before_exit), risking either stack overflow or
                // a hang that defeats the whole point of this handler.
                if let Some(runtime) = app.try_state::<RuntimeManager>() {
                    runtime.shutdown();
                }
                std::process::exit(0);
            }
            _ => {}
        })
        .build(app)?;
    app.manage::<TrayIcon>(tray);
    app.manage::<TrayMenuHandles>(TrayMenuHandles {
        brand,
        visibility,
        messages,
        reset_position,
        pets,
        agents,
        preferences,
        about,
        check_updates,
        language_menu,
        language_en,
        language_zh,
        quit,
    });
    Ok(())
}

pub fn run_agent_auto_install_once(
    store: &ConfigStore,
    manager: &AgentManager,
) -> Result<agents::AutoInstallSummary, config_store::StoreError> {
    // Refresh cross-platform shims, clean up retired Gemini CLI hooks if left
    // behind by v1, and upgrade any existing CoPet hook configurations that have
    // drifted or need v1 -> v2 migration (respecting explicit user disables).
    manager.sync_installed_agents_on_startup();

    if store.agent_auto_install_complete()? {
        return Ok(agents::AutoInstallSummary::default());
    }

    let summary = manager.auto_install_detected_agents();
    #[cfg(debug_assertions)]
    dev_log_agent_auto_install(&summary);
    store.set_agent_auto_install_complete(true)?;
    Ok(summary)
}

#[cfg(debug_assertions)]
fn dev_log_agent_auto_install(summary: &agents::AutoInstallSummary) {
    dev_log_app(
        "agent.auto-install",
        serde_json::json!({
            "installed": &summary.installed,
            "skipped": &summary.skipped,
            "failed": summary.failed.iter().map(|failure| {
                serde_json::json!({
                    "adapterId": &failure.adapter_id,
                    "error": &failure.error,
                })
            }).collect::<Vec<_>>(),
        }),
    );
}

fn compute_agent_adapters_blocking() -> Result<Vec<AdapterSummary>, String> {
    let store = ConfigStore::from_home().map_err(localize_store_error)?;
    AgentManager::from_home(store.root())
        .and_then(|manager| manager.list())
        .map_err(localize_adapter_error)
}

fn update_cached_adapter(app: &AppHandle, updated: &AdapterSummary) {
    let Some(cache) = app.try_state::<AdapterListCache>() else {
        return;
    };
    let mut guard = cache
        .adapters
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(list) = guard.as_mut() {
        if let Some(existing) = list.iter_mut().find(|item| item.id == updated.id) {
            *existing = updated.clone();
        }
    }
}

fn invalidate_cached_adapters(app: &AppHandle) {
    if let Some(cache) = app.try_state::<AdapterListCache>() {
        *cache
            .adapters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }
}

fn spawn_refresh_cached_adapters(app: AppHandle) {
    tauri::async_runtime::spawn_blocking(move || {
        let Ok(fresh) = compute_agent_adapters_blocking() else {
            return;
        };
        let changed = if let Some(cache) = app.try_state::<AdapterListCache>() {
            let mut guard = cache
                .adapters
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let differs = guard.as_ref() != Some(&fresh);
            if differs {
                *guard = Some(fresh.clone());
            }
            differs
        } else {
            false
        };
        if changed {
            let _ = app.emit_to(
                EventTarget::webview_window("settings"),
                ADAPTERS_CHANGED_EVENT,
                &fresh,
            );
        }
    });
}

#[tauri::command]
async fn list_agent_adapters(app: tauri::AppHandle) -> Result<Vec<AdapterSummary>, String> {
    if let Some(cache) = app.try_state::<AdapterListCache>() {
        let cached = cache
            .adapters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(adapters) = cached {
            spawn_refresh_cached_adapters(app);
            return Ok(adapters);
        }
    }

    let fresh = tauri::async_runtime::spawn_blocking(compute_agent_adapters_blocking)
        .await
        .map_err(|error| error.to_string())??;
    if let Some(cache) = app.try_state::<AdapterListCache>() {
        *cache
            .adapters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(fresh.clone());
    }
    Ok(fresh)
}

#[tauri::command]
async fn install_agent_adapter(
    app: tauri::AppHandle,
    adapter_id: String,
) -> Result<AdapterOperationResult, String> {
    let result = tauri::async_runtime::spawn_blocking(move || {
        let store = ConfigStore::from_home().map_err(localize_store_error)?;
        let result = AgentManager::from_home(store.root())
            .and_then(|manager| manager.install(&adapter_id))
            .map_err(localize_adapter_error)?;
        let _ = store.set_onboarding_complete(true);
        Ok(result)
    })
    .await
    .map_err(|error| error.to_string())?;

    match result {
        Ok(ok) => {
            update_cached_adapter(&app, &ok.adapter);
            Ok(ok)
        }
        Err(err) => {
            invalidate_cached_adapters(&app);
            Err(err)
        }
    }
}

#[tauri::command]
async fn uninstall_agent_adapter(
    app: tauri::AppHandle,
    adapter_id: String,
) -> Result<AdapterOperationResult, String> {
    let id_for_worker = adapter_id.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let store = ConfigStore::from_home().map_err(localize_store_error)?;
        AgentManager::from_home(store.root())
            .and_then(|manager| manager.uninstall(&id_for_worker))
            .map_err(localize_adapter_error)
    })
    .await
    .map_err(|error| error.to_string())?;

    match result {
        Ok(ok) => {
            update_cached_adapter(&app, &ok.adapter);
            if let Some(runtime) = app.try_state::<RuntimeManager>() {
                emit_runtime_update(&app, runtime.clear_agent_messages(&adapter_id));
            }
            Ok(ok)
        }
        Err(err) => {
            invalidate_cached_adapters(&app);
            Err(err)
        }
    }
}

#[tauri::command]
async fn repair_agent_adapter(
    app: tauri::AppHandle,
    adapter_id: String,
) -> Result<AdapterOperationResult, String> {
    let result = tauri::async_runtime::spawn_blocking(move || {
        let store = ConfigStore::from_home().map_err(localize_store_error)?;
        let result = AgentManager::from_home(store.root())
            .and_then(|manager| manager.repair(&adapter_id))
            .map_err(localize_adapter_error)?;
        let _ = store.set_onboarding_complete(true);
        Ok(result)
    })
    .await
    .map_err(|error| error.to_string())?;

    match result {
        Ok(ok) => {
            update_cached_adapter(&app, &ok.adapter);
            Ok(ok)
        }
        Err(err) => {
            invalidate_cached_adapters(&app);
            Err(err)
        }
    }
}

pub fn run() {
    // CRITICAL: built-in asset dirs must be set before the Tauri app is built.
    // The webview loads and frontend JS calls get_app_state → list_pets() before
    // setup() runs. If the OnceLock for builtin dirs is empty at that point,
    // scan_builtin_pets() returns nothing, and the pet window starts with zero
    // pets — the pet sprite never renders, the startup animation never triggers,
    // and the window ends up as a tiny sliver.
    init_builtin_dirs_from_exe();
    let mut builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_updater::Builder::new().build());

    #[cfg(target_os = "macos")]
    {
        builder = builder.plugin(tauri_nspanel::init());
    }

    let app = builder
        .setup(|app| {
            configure_builtin_assets(app);
            app.manage(AdapterListCache::default());
            app.manage(SettingsWindowLifecycle::default());
            app.manage(UpdaterCoordinator::new(env!("CARGO_PKG_VERSION")));
            let store = ConfigStore::from_home()?;
            // ensure_ready already builds the complete startup snapshot. Reuse
            // it for window sizing, menus, and the initial frontend event so
            // startup does not enumerate every pet and sound pack again.
            let startup_app_state = store.ensure_ready()?;
            let manager = AgentManager::from_home(store.root())?;
            let _ = run_agent_auto_install_once(&store, &manager)?;
            spawn_refresh_cached_adapters(app.handle().clone());
            install_tray_menu(app, startup_app_state.locale)?;
            install_app_menu(app, startup_app_state.locale)?;
            let handle = app.handle().clone();
            let runtime = RuntimeManager::start(&store.runtime_dir(), move |state| {
                emit_runtime_update(&handle, state);
            })?;
            app.manage(runtime);
            if let Some(window) = app.get_webview_window("pet") {
                #[cfg(target_os = "macos")]
                {
                    let _panel = window.to_panel();
                    let _ = window_placement::disable_pet_window_native_shadow(&window);
                }
                #[cfg(target_os = "windows")]
                {
                    let _ = window.set_shadow(false);
                }
                apply_pet_window_size_for_startup(&window, startup_app_state.pet_window_size)?;
            }
            install_pet_window_z_order_guard(app.handle());
            schedule_pet_window_z_order_reassertions(app.handle());
            refresh_tray_menu(app.handle(), &startup_app_state);
            updater::start_background_update_scheduler(app.handle().clone());
            // Safety net: emit the final app state so windows that loaded before
            // setup completed (frontend JS starts before setup runs) receive the
            // correct pet list with built-in pets populated.
            let _ = emit_app_state_changed(app.handle(), &startup_app_state);
            Ok(())
        })
        .on_window_event(|window, event| {
            if pet_window_event_needs_z_order_reassertion(window.label(), event) {
                schedule_pet_window_z_order_reassertions(window.app_handle());
            }
            if window.label() == "settings" && matches!(event, tauri::WindowEvent::Focused(true)) {
                prepare_settings_window_for_interaction(window.app_handle());
                schedule_pet_window_z_order_reassertions(window.app_handle());
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                match window.label() {
                    "settings" => {
                        api.prevent_close();
                        let handle = window.app_handle();
                        let _ = window.hide();
                        let _ = handle.emit_to(
                            EventTarget::webview_window("settings"),
                            SETTINGS_WINDOW_HIDDEN_EVENT,
                            (),
                        );
                        schedule_settings_window_idle_destroy(
                            handle,
                            SETTINGS_IDLE_DESTROY_TIMEOUT,
                        );
                        schedule_pet_window_z_order_reassertions(handle);
                    }
                    "pet" => {
                        // Same rationale as the tray quit handler; see comment
                        // there. cleanup_before_exit is intentionally omitted.
                        let handle = window.app_handle();
                        if let Some(runtime) = handle.try_state::<RuntimeManager>() {
                            runtime.shutdown();
                        }
                        std::process::exit(0);
                    }
                    _ => {}
                }
            }
        })
        .on_menu_event(|app, event| {
            pet_context_menu::handle_menu_event(app, event.id().as_ref());
        })
        .invoke_handler(tauri::generate_handler![
            get_app_state,
            select_pet,
            select_sound_pack,
            set_pet_window_size,
            set_locale_preference,
            set_agent_message_display,
            set_agent_message_visible,
            set_pet_interactions,
            set_auto_check_updates,
            get_updater_status,
            check_for_update,
            install_update,
            toggle_pet_window_visibility,
            get_pet_window_visible,
            list_pets,
            list_sound_packs,
            list_codex_pets,
            install_codex_pet,
            import_codex_pets,
            pet_import_commands::create_pet_import_session,
            preview_codex_pet_imports,
            preview_pet_import_folders,
            commit_pet_import_previews,
            discard_pet_import_previews,
            get_downloads_dir,
            import_pet_files,
            import_pet_folder,
            remove_pet,
            get_runtime_status,
            open_settings_window,
            list_agent_adapters,
            install_agent_adapter,
            uninstall_agent_adapter,
            repair_agent_adapter,
            pet_context_menu::open_pet_context_menu,
            commands::reset_pet_window_position,
            commands::run_pet_startup_window_animation
        ])
        .build(tauri::generate_context!())
        .expect("failed to build CoPet");

    // Populate built-in asset directories and register them in the asset
    // protocol scope BEFORE `app.run(...)` creates any windows. On Windows,
    // creating the second window (`settings`) pumps the Win32 message loop
    // before `.setup()` runs, allowing the `pet` webview to call
    // `get_app_state` and fetch `asset://` spritesheets during window creation.
    configure_builtin_assets(&app);

    app.run(|app, event| match event {
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Reopen { .. } => {
            // macOS Dock click on the running app. The settings window
            // hides (not closes) on red-light, so the app icon stays in
            // the Dock; restore the window here so the click "reopens"
            // the app the way users expect.
            let _ = show_settings_window(app);
            schedule_pet_window_z_order_reassertions(app);
        }
        tauri::RunEvent::Resumed => {
            schedule_pet_window_z_order_reassertions(app);
        }
        _ => {}
    });
}

#[cfg(debug_assertions)]
fn dev_log_app(stage: &str, payload: serde_json::Value) {
    eprintln!("[copet:app:{stage}] {payload}");
}

#[cfg(not(debug_assertions))]
fn dev_log_app(_stage: &str, _payload: serde_json::Value) {}
