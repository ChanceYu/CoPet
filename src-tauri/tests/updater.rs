use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    path::Path,
    process::Command,
    thread,
    time::Duration,
};

use copet_lib::{
    config_store::ConfigStore,
    i18n::Locale,
    updater::{
        fetch_static_release_manifest_http, is_newer_semver, localize_check_error,
        localize_install_error, parse_static_release_manifest, release_url_for_version,
        should_run_auto_update_check, AvailableUpdateInfo, UpdaterCore, UpdaterPhase,
        AUTO_UPDATE_CHECK_INTERVAL_MS, DEFAULT_RELEASE_URL,
    },
};
use serde_json::Value;

#[test]
fn config_store_persists_auto_check_updates_and_last_check_timestamp() {
    let temp = tempfile::tempdir().unwrap();
    let store = ConfigStore::new(temp.path());

    let initial = store.ensure_ready().unwrap();
    assert!(initial.auto_check_updates);
    assert_eq!(store.auto_update_check_schedule().unwrap(), (true, None));

    let updated = store.set_auto_check_updates(false).unwrap();
    assert!(!updated.auto_check_updates);
    store.record_update_check_at_ms(1_700_000_000_000).unwrap();

    let reloaded = ConfigStore::new(temp.path());
    assert!(!reloaded.app_state().unwrap().auto_check_updates);
    assert_eq!(
        reloaded.auto_update_check_schedule().unwrap(),
        (false, Some(1_700_000_000_000))
    );
}

#[test]
fn legacy_config_without_auto_check_updates_defaults_to_enabled() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(
        temp.path().join("config.json"),
        r#"{
  "currentPetId": "system:copet",
  "onboardingComplete": true,
  "localePreference": "zh-CN"
}"#,
    )
    .unwrap();

    let store = ConfigStore::new(temp.path());
    let state = store.app_state().unwrap();
    assert!(state.auto_check_updates);
    assert_eq!(store.auto_update_check_schedule().unwrap(), (true, None));
}

#[test]
fn auto_update_schedule_respects_preference_and_24h_window() {
    let t0 = 1_700_000_000_000;
    assert!(!should_run_auto_update_check(false, None, t0));
    assert!(should_run_auto_update_check(true, None, t0));
    assert!(!should_run_auto_update_check(
        true,
        Some(t0),
        t0 + AUTO_UPDATE_CHECK_INTERVAL_MS - 1
    ));
    assert!(should_run_auto_update_check(
        true,
        Some(t0),
        t0 + AUTO_UPDATE_CHECK_INTERVAL_MS
    ));
    // Recovers if stored timestamp is far in the future due to clock rollback.
    assert!(should_run_auto_update_check(
        true,
        Some(t0 + AUTO_UPDATE_CHECK_INTERVAL_MS * 2),
        t0
    ));
}

#[test]
fn semver_and_release_url_helpers_handle_tags_and_prereleases() {
    assert!(is_newer_semver("0.1.15", "0.1.16"));
    assert!(is_newer_semver("v0.1.15", "v0.2.0"));
    assert!(!is_newer_semver("0.1.15", "0.1.15"));
    assert!(!is_newer_semver("0.2.0", "0.1.99"));
    assert!(!is_newer_semver("0.2.0", "0.2.0-beta.1"));
    assert!(is_newer_semver("0.2.0-beta.1", "0.2.0"));

    assert_eq!(release_url_for_version(None), DEFAULT_RELEASE_URL);
    assert_eq!(release_url_for_version(Some("")), DEFAULT_RELEASE_URL);
    assert_eq!(
        release_url_for_version(Some("0.2.0")),
        "https://github.com/ChanceYu/CoPet/releases/tag/v0.2.0"
    );
    assert_eq!(
        release_url_for_version(Some("v0.2.0")),
        "https://github.com/ChanceYu/CoPet/releases/tag/v0.2.0"
    );
}

#[test]
fn fetches_and_parses_static_release_manifest_over_real_http() {
    let manifest_body = r#"{
  "version": "v0.2.0",
  "notes": "Added in-app version updates.",
  "pub_date": "2026-12-30T14:00:00Z",
  "platforms": {
    "darwin-aarch64": {
      "signature": "sig-mac-universal",
      "url": "https://github.com/ChanceYu/CoPet/releases/download/v0.2.0/CoPet-macos-universal.app.tar.gz"
    },
    "darwin-x86_64": {
      "signature": "sig-mac-universal",
      "url": "https://github.com/ChanceYu/CoPet/releases/download/v0.2.0/CoPet-macos-universal.app.tar.gz"
    },
    "windows-x86_64": {
      "signature": "sig-win-x64",
      "url": "https://github.com/ChanceYu/CoPet/releases/download/v0.2.0/CoPet-windows-x64.exe"
    }
  }
}"#;

    let (addr, handle) = serve_single_http_response("200 OK", manifest_body);
    let found = fetch_static_release_manifest_http(
        addr,
        "/latest.json",
        "0.1.15",
        "darwin-aarch64",
        Duration::from_secs(2),
    )
    .unwrap()
    .expect("newer version should return AvailableUpdateInfo");
    handle.join().unwrap();

    assert_eq!(found.version, "0.2.0");
    assert_eq!(found.current_version, "0.1.15");
    assert_eq!(
        found.notes.as_deref(),
        Some("Added in-app version updates.")
    );
    assert_eq!(found.pub_date.as_deref(), Some("2026-12-30T14:00:00Z"));

    // Both macOS architectures and Windows x64 resolve cleanly, while same version returns None.
    assert!(
        parse_static_release_manifest(manifest_body.as_bytes(), "0.1.15", "darwin-x86_64")
            .unwrap()
            .is_some()
    );
    assert!(
        parse_static_release_manifest(manifest_body.as_bytes(), "0.1.15", "windows-x86_64")
            .unwrap()
            .is_some()
    );
    assert!(
        parse_static_release_manifest(manifest_body.as_bytes(), "0.2.0", "darwin-aarch64")
            .unwrap()
            .is_none()
    );

    let (err_addr, err_handle) = serve_single_http_response("503 Service Unavailable", "offline");
    let http_err = fetch_static_release_manifest_http(
        err_addr,
        "/latest.json",
        "0.1.15",
        "darwin-aarch64",
        Duration::from_secs(2),
    )
    .unwrap_err();
    err_handle.join().unwrap();
    assert!(http_err.contains("503"), "unexpected error: {http_err}");
}

#[test]
fn updater_core_transitions_handle_silent_errors_progress_and_fallback() {
    let mut core = UpdaterCore::new("0.1.15");
    assert_eq!(core.status().phase, UpdaterPhase::Idle);

    // Silent background check failure stays quiet and does not enter Error phase.
    assert!(core.begin_check(true).is_some());
    assert!(
        core.begin_check(false).is_none(),
        "concurrent check must be deduplicated"
    );
    let after_silent_err = core.finish_check_err("network down".to_string(), true);
    assert_eq!(after_silent_err.phase, UpdaterPhase::Idle);
    assert_eq!(after_silent_err.error_message, None);

    // Silent background check when up-to-date stays Idle.
    assert!(core.begin_check(true).is_some());
    assert_eq!(core.finish_check_ok(None, true).phase, UpdaterPhase::Idle);

    // Manual check when up-to-date enters UpToDate.
    assert_eq!(
        core.begin_check(false).unwrap().phase,
        UpdaterPhase::Checking
    );
    assert_eq!(
        core.finish_check_ok(None, false).phase,
        UpdaterPhase::UpToDate
    );

    // Manual check finding an update enters Available and points release_url to the tag.
    assert!(core.begin_check(false).is_some());
    let available = core.finish_check_ok(
        Some(AvailableUpdateInfo {
            version: "v0.2.0".to_string(),
            current_version: "0.1.15".to_string(),
            notes: Some("Faster startup".to_string()),
            pub_date: Some("2026-12-30T14:00:00Z".to_string()),
        }),
        false,
    );
    assert_eq!(available.phase, UpdaterPhase::Available);
    assert_eq!(
        available.release_url,
        "https://github.com/ChanceYu/CoPet/releases/tag/v0.2.0"
    );

    // Download accumulates chunk deltas monotonically; install failure preserves available_update for GitHub fallback.
    let downloading = core.begin_install(None, Locale::EnUs).unwrap();
    assert_eq!(downloading.phase, UpdaterPhase::Downloading);
    let chunk1 = core.record_download_chunk(400, Some(1_000));
    assert_eq!(chunk1.progress.unwrap().downloaded_bytes, 400);
    let chunk2 = core.record_download_chunk(600, Some(1_000));
    assert_eq!(chunk2.progress.unwrap().downloaded_bytes, 1_000);
    assert_eq!(
        core.begin_installing_bytes().phase,
        UpdaterPhase::Installing
    );

    let failed_install =
        core.finish_install_err(localize_install_error(Locale::ZhCn, "permission denied"));
    assert_eq!(failed_install.phase, UpdaterPhase::Error);
    assert_eq!(
        failed_install
            .available_update
            .as_ref()
            .map(|info| info.version.as_str()),
        Some("0.2.0")
    );
    assert_eq!(
        failed_install.release_url,
        "https://github.com/ChanceYu/CoPet/releases/tag/v0.2.0"
    );
    assert!(failed_install
        .error_message
        .as_deref()
        .unwrap()
        .contains("安装更新失败"));

    // Retrying install succeeds into ReadyToRestart.
    assert!(core.begin_install(None, Locale::ZhCn).is_ok());
    let ready = core.finish_install_ok();
    assert_eq!(ready.phase, UpdaterPhase::ReadyToRestart);
    assert_eq!(ready.error_message, None);
}

#[test]
fn error_labels_localize_for_english_and_chinese() {
    assert!(localize_check_error(Locale::EnUs, "timeout").contains("Couldn't check for updates"));
    assert!(localize_check_error(Locale::ZhCn, "timeout").contains("检查更新失败"));
}

#[test]
fn tauri_updater_config_and_restart_guardrails_are_wired() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir.parent().unwrap();

    let tauri_conf: Value =
        serde_json::from_str(&fs::read_to_string(manifest_dir.join("tauri.conf.json")).unwrap())
            .unwrap();
    let updater_conf = &tauri_conf["plugins"]["updater"];
    let pubkey = updater_conf["pubkey"]
        .as_str()
        .expect("plugins.updater.pubkey must be configured");
    assert!(!pubkey.trim().is_empty());
    let endpoints = updater_conf["endpoints"]
        .as_array()
        .expect("plugins.updater.endpoints must be an array");
    assert!(endpoints.iter().any(|endpoint| {
        endpoint.as_str()
            == Some("https://github.com/ChanceYu/CoPet/releases/latest/download/latest.json")
    }));

    let release_bundle_conf: Value = serde_json::from_str(
        &fs::read_to_string(manifest_dir.join("tauri.updater.conf.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        release_bundle_conf["bundle"]["createUpdaterArtifacts"],
        Value::Bool(true)
    );

    let workflow = fs::read_to_string(repo_root.join(".github/workflows/release.yml")).unwrap();
    assert!(workflow.contains("darwin-aarch64"));
    assert!(workflow.contains("darwin-x86_64"));
    assert!(workflow.contains("windows-x86_64"));
    assert!(workflow.contains("dist-release/latest.json"));
    assert!(workflow.contains("node scripts/prepare-tauri-signing-key.mjs --write-github-env"));
    assert!(workflow.contains("TAURI_SIGNING_PRIVATE_KEY: ${{ env.TAURI_SIGNING_PRIVATE_KEY }}"));

    let updater_source = fs::read_to_string(manifest_dir.join("src/updater.rs")).unwrap();
    assert!(
        updater_source.contains("runtime.shutdown()"),
        "updater must shut down RuntimeManager before restarting or exiting into installer"
    );
    assert!(
        updater_source.contains("tauri::process::restart"),
        "updater must use tauri::process::restart instead of cleanup_before_exit"
    );
    assert!(
        !updater_source.contains("refresh_tray_menu"),
        "updater must not mutate tray menu labels when updates are detected"
    );
    let lib_source = fs::read_to_string(manifest_dir.join("src/lib.rs")).unwrap();
    assert!(
        lib_source.contains("MessageKey::TrayCheckForUpdates")
            && !lib_source.contains("format_tray_update_label"),
        "tray menu item must keep a static Check for Updates label when updates are detected"
    );
}

#[test]
fn tauri_signing_key_script_normalizes_zsh_percent_and_validates_keypair() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir.parent().unwrap();
    let script_path = repo_root.join("scripts/prepare-tauri-signing-key.mjs");
    let tauri_cli_js = repo_root.join("node_modules/@tauri-apps/cli/tauri.js");
    assert!(script_path.is_file(), "missing {}", script_path.display());
    assert!(tauri_cli_js.is_file(), "missing {}", tauri_cli_js.display());

    let temp = tempfile::tempdir().unwrap();
    let key_path = temp.path().join("copet.key");
    let pub_path = temp.path().join("copet.key.pub");
    let other_key_path = temp.path().join("other.key");

    let gen = Command::new("node")
        .arg(&tauri_cli_js)
        .args(["signer", "generate", "-w"])
        .arg(&key_path)
        .args(["-p", "release-secret", "--force"])
        .output()
        .expect("run tauri signer generate");
    assert!(
        gen.status.success(),
        "tauri signer generate failed: {}",
        String::from_utf8_lossy(&gen.stderr)
    );

    let gen_other = Command::new("node")
        .arg(&tauri_cli_js)
        .args(["signer", "generate", "-w"])
        .arg(&other_key_path)
        .args(["-p", "release-secret", "--force"])
        .output()
        .expect("run second tauri signer generate");
    assert!(gen_other.status.success());

    let clean_key = fs::read_to_string(&key_path).unwrap();
    assert_eq!(
        clean_key.len(),
        348,
        "tauri signer generate writes a 348-byte base64 key without trailing newline"
    );
    let pubkey = fs::read_to_string(&pub_path).unwrap();
    let other_key = fs::read_to_string(&other_key_path).unwrap();

    let temp_conf = temp.path().join("tauri.conf.json");
    fs::write(
        &temp_conf,
        serde_json::json!({
            "plugins": {
                "updater": {
                    "pubkey": pubkey.trim(),
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    // 1. Exact GitHub Actions failure case: trailing `%` at offset 348 from macOS zsh `cat` + CRLF.
    let github_env = temp.path().join("github.env");
    fs::write(&github_env, "").unwrap();
    let polluted_key = format!("  \"{clean_key}%\"\r\n");
    let ok = Command::new("node")
        .arg(&script_path)
        .arg("--write-github-env")
        .arg("--tauri-conf")
        .arg(&temp_conf)
        .env("GITHUB_ACTIONS", "true")
        .env("GITHUB_ENV", &github_env)
        .env("TAURI_SIGNING_PRIVATE_KEY", &polluted_key)
        .env("TAURI_SIGNING_PRIVATE_KEY_PASSWORD", "release-secret")
        .output()
        .unwrap();
    assert!(
        ok.status.success(),
        "expected polluted key with trailing % to normalize cleanly, stderr: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let stdout = String::from_utf8_lossy(&ok.stdout);
    assert!(
        stdout.contains(&format!("::add-mask::{clean_key}")),
        "normalized key must be registered with GitHub Actions log masker"
    );

    let exported = fs::read_to_string(&github_env).unwrap();
    let exported_key = exported
        .trim()
        .strip_prefix("TAURI_SIGNING_PRIVATE_KEY=")
        .expect("GITHUB_ENV should contain TAURI_SIGNING_PRIVATE_KEY");
    assert_eq!(exported_key, clean_key);

    // Prove `@tauri-apps/cli` actually signs a payload using the exported key without base64 errors.
    let payload_path = temp.path().join("CoPet-windows-x64.exe");
    fs::write(&payload_path, b"dummy installer payload").unwrap();
    let sign = Command::new("node")
        .arg(&tauri_cli_js)
        .args(["signer", "sign"])
        .arg(&payload_path)
        .env("TAURI_SIGNING_PRIVATE_KEY", exported_key)
        .env("TAURI_SIGNING_PRIVATE_KEY_PASSWORD", "release-secret")
        .output()
        .unwrap();
    assert!(
        sign.status.success(),
        "tauri signer sign failed with normalized key: {}",
        String::from_utf8_lossy(&sign.stderr)
    );
    assert!(temp.path().join("CoPet-windows-x64.exe.sig").is_file());

    // 2. Empty secret fails fast.
    let missing = Command::new("node")
        .arg(&script_path)
        .arg("--tauri-conf")
        .arg(&temp_conf)
        .env("TAURI_SIGNING_PRIVATE_KEY", "   ")
        .env("TAURI_SIGNING_PRIVATE_KEY_PASSWORD", "")
        .output()
        .unwrap();
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("not configured"));

    // 3. Accidentally uploading `.pub` instead of `.key` fails with an explicit message.
    let wrong_kind = Command::new("node")
        .arg(&script_path)
        .arg("--tauri-conf")
        .arg(&temp_conf)
        .env("TAURI_SIGNING_PRIVATE_KEY", &pubkey)
        .env("TAURI_SIGNING_PRIVATE_KEY_PASSWORD", "release-secret")
        .output()
        .unwrap();
    assert!(!wrong_kind.status.success());
    assert!(String::from_utf8_lossy(&wrong_kind.stderr).contains("public key"));

    // 4. Wrong password fails fast in `prepare` before compiling Tauri bundles.
    let bad_pw = Command::new("node")
        .arg(&script_path)
        .arg("--tauri-conf")
        .arg(&temp_conf)
        .env("TAURI_SIGNING_PRIVATE_KEY", &clean_key)
        .env("TAURI_SIGNING_PRIVATE_KEY_PASSWORD", "wrong-password")
        .output()
        .unwrap();
    assert!(!bad_pw.status.success());
    assert!(String::from_utf8_lossy(&bad_pw.stderr).contains("TAURI_SIGNING_PRIVATE_KEY_PASSWORD"));

    // 5. Keypair mismatch against `plugins.updater.pubkey` in `tauri.conf.json` fails fast.
    let mismatch = Command::new("node")
        .arg(&script_path)
        .arg("--tauri-conf")
        .arg(&temp_conf)
        .env("TAURI_SIGNING_PRIVATE_KEY", &other_key)
        .env("TAURI_SIGNING_PRIVATE_KEY_PASSWORD", "release-secret")
        .output()
        .unwrap();
    assert!(!mismatch.status.success());
    assert!(
        String::from_utf8_lossy(&mismatch.stderr).contains("does not match plugins.updater.pubkey")
    );
}

fn serve_single_http_response(
    status: &'static str,
    body: &'static str,
) -> (std::net::SocketAddr, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut req_buf = [0_u8; 1024];
        let _ = stream.read(&mut req_buf);
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).unwrap();
    });
    (addr, handle)
}
