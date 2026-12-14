//! `poem-apiclub`             : MCP stdio server started by the Poem host (watches import requests).
//! `poem-apiclub login <dir>` : login window helper; prints one JSON line (the session) on stdout.

fn main() {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("login") => {
            let dir = args.next().map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
            match poem_apiclub::login::run_window(&dir) {
                Ok(session) => println!("{}", serde_json::to_string(&session).unwrap_or_default()),
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(2);
                }
            }
        }
        _ => poem_apiclub::server::run(),
    }
}
