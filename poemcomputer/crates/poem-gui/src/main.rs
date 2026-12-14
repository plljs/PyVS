//! GUI executable. The application code is linked statically from the poem_gui rlib.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use std::process::ExitCode;

fn main() -> ExitCode {
    // Check on every release platform: Unix ctor may have returned false when
    // hardening was explicitly disabled, and Windows has no pre-main ctor.
    if !poem_hardening::may_start_process() {
        eprintln!("process hardening could not be applied; refusing to start");
        return ExitCode::from(1);
    }

    // Tauri, WebView2 and the command graph need a large stack; run on a dedicated thread.
    match std::thread::Builder::new()
        .name("poem-gui-main".into())
        .stack_size(64 * 1024 * 1024)
        .spawn(poem_gui::run)
        .map(|thread| thread.join())
    {
        Ok(Ok(code)) => code,
        Ok(Err(_)) => ExitCode::from(101),
        Err(error) => {
            eprintln!("cannot start GUI thread: {error}");
            ExitCode::from(1)
        }
    }
}
