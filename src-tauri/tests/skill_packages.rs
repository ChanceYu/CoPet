//! End-to-end tests for the standalone skill scripts and the application's package readers.
//! See skills/README.md for the optional Python and FFmpeg test environment.

use copet_lib::config_store::ConfigStore;
use serde_json::{json, Value};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn assets() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("assets")
}

fn script(tmp: &Path, name: &str, args: &[&str], success: bool) -> Value {
    let skill = if name == "install-copet-pet" {
        "copet-gen"
    } else {
        "copet-sound"
    };
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../skills")
        .join(skill)
        .join("scripts")
        .join(format!("{name}.py"));
    let output = Command::new(if cfg!(windows) { "python" } else { "python3" })
        .current_dir(tmp)
        .env("CODEX_HOME", tmp.join("codex"))
        .env("COPET_CONFIG_DIR", tmp.join("config"))
        .env("TMPDIR", tmp)
        .env("PYTHONUTF8", "1")
        .arg("-B")
        .arg(script)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.success(), success, "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"))
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
#[ignore = "requires Python with Pillow WebP and pypinyin"]
fn hatch_run_is_checked_before_install_and_discovered_by_copet() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let config = root.join("config");
    let pet = |args: &[&str], ok| script(root, "install-copet-pet", args, ok);
    let source = root.join("codex/pets/xiao-ju");
    fs::create_dir_all(&source).unwrap();
    let plan = pet(&["--plan-name", "小橘", "--json"], true);
    assert_eq!(plan["pet_id"], "xiao-ju-2");
    assert_eq!(plan["display_name"], "小橘");

    let metadata = source.join("pet.json");
    let sprite = source.join("spritesheet.webp");
    let args = ["--source-pet-dir", source.to_str().unwrap(), "--json"];
    let valid = json!({"id":"xiao-ju","displayName":"小橘","spritesheetPath":"spritesheet.webp"});
    fs::write(&metadata, valid.to_string()).unwrap();
    pet(&args, false);
    fs::write(&sprite, b"not WebP").unwrap();
    pet(&args, false);
    let original = assets().join("pets/orange-cat/spritesheet.webp");
    fs::copy(&original, &sprite).unwrap();
    for invalid in [
        json!({"id":"xiao-ju"}),
        json!({"id":"../bad","displayName":"小橘"}),
        json!({"id":"xiao-ju","displayName":"小橘","gridRows":11}),
    ] {
        fs::write(&metadata, invalid.to_string()).unwrap();
        pet(&args, false);
    }
    fs::write(&metadata, valid.to_string()).unwrap();
    fs::write(source.join("scratch.txt"), "private").unwrap();
    let review = root.join("review.json");
    let validation = root.join("validation.json");
    fs::write(&validation, r#"{"ok":true,"errors":[]}"#).unwrap();
    fs::write(&review, r#"{"ok":false,"errors":["wrong pose"]}"#).unwrap();
    let summary = json!({"ok":true,"package":source,"spritesheet":original,
                         "validation":validation,"review":review});
    fs::write(root.join("summary.json"), summary.to_string()).unwrap();
    let resume = ["--run-summary", "summary.json", "--json"];
    pet(&resume, false);
    fs::write(&review, r#"{"ok":true,"errors":[]}"#).unwrap();
    pet(
        &["--run-summary", "summary.json", "--dry-run", "--json"],
        true,
    );
    assert!(!config.exists());

    pet(&resume, true);
    let store = ConfigStore::new(&config);
    store.select_pet("user:xiao-ju").unwrap();
    let second = pet(&resume, true);
    assert_eq!(second["collision"], true);
    assert_eq!(store.app_state().unwrap().current_pet_id, "user:xiao-ju");
    let installed = config.join("pets/xiao-ju-2");
    assert_eq!(read_json(&installed.join("pet.json"))["id"], "xiao-ju-2");
    assert_eq!(fs::read_dir(installed).unwrap().count(), 2);
    assert_eq!(read_json(&metadata), valid);
    assert!(source.join("scratch.txt").is_file());

    let state = store.select_pet("user:xiao-ju-2").unwrap();
    assert_eq!(state.current_pet_id, "user:xiao-ju-2");
    assert_eq!(state.pets.len(), 2);
    assert!(state.pets.iter().all(|p| p.display_name == "小橘"));
}

#[test]
#[ignore = "requires Python, Pillow, pypinyin, FFmpeg with libmp3lame and ffprobe"]
fn sound_run_resumes_one_clip_and_installs_all_eleven_under_a_unique_id() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let config = root.join("config");
    let prepare = |args: &[&str], ok| script(root, "prepare-sound-pack", args, ok);
    let image = assets().join("../icons/128x128.png");
    let run = prepare(
        &[
            "--display-name",
            "小橘",
            "--profile",
            "Warm soft cat",
            "--image",
            image.to_str().unwrap(),
        ],
        true,
    );
    assert_eq!(run["id"], "xiao-ju");
    assert_eq!(run["pending"].as_object().unwrap().len(), 11);
    let run_dir = run["run_dir"].as_str().unwrap();
    let pack_path = run["pack_dir"].as_str().unwrap();
    let pack = Path::new(pack_path);
    let manifest = read_json(&pack.join("sound.json"));
    let install = |ok| script(root, "install-sound-pack", &["--pack-dir", pack_path], ok);
    let original = assets().join("sounds/copet");
    let fixture = read_json(&original.join("sound.json"));
    let mut invalid = manifest.clone();
    invalid["agentSounds"]["failed"] = json!("../escape.mp3");
    fs::write(pack.join("sound.json"), invalid.to_string()).unwrap();
    assert_eq!(install(false)["status"], "error");
    fs::write(pack.join("sound.json"), manifest.to_string()).unwrap();
    fs::write(pack.join("tap.mp3"), b"corrupt").unwrap();
    fs::File::create(pack.join("yay.mp3"))
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    let rejected = install(false);
    assert!(rejected["errors"]["editing"].is_string());
    assert!(rejected["errors"]["celebrating"].is_string());
    for group in ["interactionSounds", "agentSounds"] {
        assert_eq!(manifest[group], fixture[group]);
        for file in fixture[group].as_object().unwrap().values() {
            let file = file.as_str().unwrap();
            if file != "click.mp3" {
                fs::copy(original.join(file), pack.join(file)).unwrap();
            }
        }
    }
    let pending = prepare(&["--resume", run_dir], true);
    assert_eq!(pending["ready"].as_array().unwrap().len(), 10);
    assert!(pending["pending"]["click"].is_string());
    install(false);
    let source = original.join("click.mp3");
    let clip = [
        "--resume",
        run_dir,
        "--clip",
        "click",
        "--source",
        source.to_str().unwrap(),
    ];
    let processed = prepare(&clip, true);
    assert!(processed["dbtp"].as_f64().unwrap() <= -1.0);
    prepare(&clip, false);
    let good = fs::read(pack.join("click.mp3")).unwrap();
    prepare(
        &[
            "--resume",
            run_dir,
            "--clip",
            "click",
            "--source",
            run["plan"].as_str().unwrap(),
            "--replace",
        ],
        false,
    );
    assert_eq!(fs::read(pack.join("click.mp3")).unwrap(), good);
    let tap = pack.join("tap.mp3");
    fs::copy(pack.join("yay.mp3"), &tap).unwrap();
    let invalid = install(false);
    assert!(invalid["errors"]["celebrating"].is_string());
    fs::copy(original.join("tap.mp3"), tap).unwrap();
    script(
        root,
        "install-sound-pack",
        &["--pack-dir", pack_path, "--dry-run"],
        true,
    );
    assert!(!config.exists());

    install(true);
    let store = ConfigStore::new(&config);
    store.select_sound_pack("user:xiao-ju").unwrap();
    let second = install(true);
    assert_eq!(second["installed_sound_pack_id"], "xiao-ju-2");
    assert_eq!(
        store.app_state().unwrap().current_sound_pack_id,
        "user:xiao-ju"
    );
    assert_eq!(read_json(&pack.join("sound.json")), manifest);
    let installed = config.join("sounds/xiao-ju-2");
    assert_eq!(fs::read_dir(&installed).unwrap().count(), 12);
    script(
        root,
        "validate-sound-pack",
        &["--pack-dir", installed.to_str().unwrap(), "--installed"],
        true,
    );

    let state = store.select_sound_pack("user:xiao-ju-2").unwrap();
    assert_eq!(state.current_sound_pack_id, "user:xiao-ju-2");
    assert_eq!(state.sound_packs.len(), 2);
    for pack in state.sound_packs {
        assert_eq!(pack.display_name, "小橘");
        let sounds = serde_json::to_value(pack.sounds).unwrap();
        for group in ["interactionSounds", "agentSounds"] {
            for (key, file) in manifest[group].as_object().unwrap() {
                assert!(Path::new(sounds[group][key].as_str().unwrap())
                    .ends_with(file.as_str().unwrap()));
            }
        }
    }
}
