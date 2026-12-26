#![allow(dead_code)]

use copet_lib::agents::AgentManager;
use serde_json::Value;
use std::{env, ffi::OsString, fs, path::PathBuf, sync::Mutex};

pub static OPENCODE_ENV_LOCK: Mutex<()> = Mutex::new(());
pub static COPILOT_ENV_LOCK: Mutex<()> = Mutex::new(());
pub static CODEX_ENV_LOCK: Mutex<()> = Mutex::new(());
pub static GROK_ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvRestore {
    key: &'static str,
    value: Option<OsString>,
}

impl Drop for EnvRestore {
    fn drop(&mut self) {
        restore_env_var(self.key, self.value.clone());
    }
}

pub fn copet_test_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_CoPet"))
}

pub fn decoded_hook_command(command: &str) -> String {
    copet_lib::agents::decode_windows_powershell_encoded_command(command)
        .unwrap_or_else(|| command.to_string())
}

pub fn platform_helper_rel_path() -> &'static str {
    if cfg!(windows) {
        "hooks/copet-hook.ps1"
    } else {
        "hooks/copet-hook.sh"
    }
}

pub fn platform_helper_name() -> &'static str {
    if cfg!(windows) {
        "copet-hook.ps1"
    } else {
        "copet-hook.sh"
    }
}

pub fn shell_command(command_str: &str) -> std::process::Command {
    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new("cmd.exe");
        cmd.args(["/C", command_str]);
        cmd
    }
    #[cfg(not(windows))]
    {
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", command_str]);
        cmd
    }
}

pub fn direct_helper_command(root: &std::path::Path, args: &[&str]) -> std::process::Command {
    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ]);
        cmd.arg(root.join("hooks/copet-hook.ps1"));
        cmd.args(args);
        cmd
    }
    #[cfg(not(windows))]
    {
        let mut cmd = std::process::Command::new(root.join("hooks/copet-hook.sh"));
        cmd.args(args);
        cmd
    }
}

pub fn normalize_stdout(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

pub fn read_json(path: impl AsRef<std::path::Path>) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

pub fn manager_with_fake_agents(
    root: impl Into<PathBuf>,
    home: impl Into<PathBuf>,
) -> AgentManager {
    manager_with_fake_agent_names(
        root,
        home,
        &[
            "claude", "codex", "agy", "grok", "opencode", "copilot", "cursor", "pi",
        ],
    )
}

pub fn manager_with_fake_agent_names(
    root: impl Into<PathBuf>,
    home: impl Into<PathBuf>,
    executables: &[&str],
) -> AgentManager {
    let temp = tempfile::tempdir().unwrap();
    let bin = temp.keep().join("bin");
    fs::create_dir_all(&bin).unwrap();
    for executable in executables {
        let path = bin.join(executable);
        fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&path).unwrap().permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&path, permissions).unwrap();
        }
    }
    AgentManager::new_with_exact_executable_search_paths(root, home, vec![bin])
        .with_hook_binary(copet_test_binary())
}

pub fn with_opencode_config_dir(test: impl FnOnce(&std::path::Path)) {
    let _guard = OPENCODE_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let opencode_config_dir = temp.path().join("opencode-config");
    let _restore = EnvRestore {
        key: "OPENCODE_CONFIG_DIR",
        value: env::var_os("OPENCODE_CONFIG_DIR"),
    };

    env::set_var("OPENCODE_CONFIG_DIR", &opencode_config_dir);
    test(&opencode_config_dir);
}

pub fn with_copilot_home(test: impl FnOnce(&std::path::Path)) {
    let _guard = COPILOT_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let copilot_home = temp.path().join("copilot-home");
    let _restore = EnvRestore {
        key: "COPILOT_HOME",
        value: env::var_os("COPILOT_HOME"),
    };

    env::set_var("COPILOT_HOME", &copilot_home);
    test(&copilot_home);
}

pub fn with_cleared_copilot_home(test: impl FnOnce()) {
    let _guard = COPILOT_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _restore = EnvRestore {
        key: "COPILOT_HOME",
        value: env::var_os("COPILOT_HOME"),
    };

    env::remove_var("COPILOT_HOME");
    test();
}

pub fn with_empty_copilot_home(test: impl FnOnce()) {
    let _guard = COPILOT_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _restore = EnvRestore {
        key: "COPILOT_HOME",
        value: env::var_os("COPILOT_HOME"),
    };

    env::set_var("COPILOT_HOME", "");
    test();
}

pub fn with_codex_home(test: impl FnOnce(&std::path::Path)) {
    let _guard = CODEX_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let codex_home = temp.path().join("codex-home");
    let _restore = EnvRestore {
        key: "CODEX_HOME",
        value: env::var_os("CODEX_HOME"),
    };

    env::set_var("CODEX_HOME", &codex_home);
    test(&codex_home);
}

pub fn with_cleared_codex_home(test: impl FnOnce()) {
    let _guard = CODEX_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _restore = EnvRestore {
        key: "CODEX_HOME",
        value: env::var_os("CODEX_HOME"),
    };

    env::remove_var("CODEX_HOME");
    test();
}

pub fn with_grok_home(test: impl FnOnce(&std::path::Path)) {
    let _guard = GROK_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let grok_home = temp.path().join("grok-home");
    let _restore = EnvRestore {
        key: "GROK_HOME",
        value: env::var_os("GROK_HOME"),
    };

    env::set_var("GROK_HOME", &grok_home);
    test(&grok_home);
}

pub fn with_cleared_grok_home(test: impl FnOnce()) {
    let _guard = GROK_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _restore = EnvRestore {
        key: "GROK_HOME",
        value: env::var_os("GROK_HOME"),
    };

    env::remove_var("GROK_HOME");
    test();
}

pub fn with_empty_grok_home(test: impl FnOnce()) {
    let _guard = GROK_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _restore = EnvRestore {
        key: "GROK_HOME",
        value: env::var_os("GROK_HOME"),
    };

    env::set_var("GROK_HOME", "");
    test();
}

pub fn restore_env_var(key: &str, value: Option<OsString>) {
    if let Some(value) = value {
        env::set_var(key, value);
    } else {
        env::remove_var(key);
    }
}
