// Prevents an extra console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if copet_lib::hook_runner::try_run_cli_from_env() {
        return;
    }
    copet_lib::run()
}
