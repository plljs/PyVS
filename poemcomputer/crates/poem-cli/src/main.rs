//! CLI executable. The application code is linked statically from the poem_cli rlib.
use std::process::ExitCode;

fn main() -> ExitCode {
    if std::env::args()
        .skip(1)
        .any(|arg| arg == "--launcher-version")
    {
        println!("PoemAI CLI 1.0");
        return ExitCode::SUCCESS;
    }
    let code = std::panic::catch_unwind(poem_cli::run_process_entry).unwrap_or(101);
    ExitCode::from(code.clamp(0, u8::MAX as i32) as u8)
}
