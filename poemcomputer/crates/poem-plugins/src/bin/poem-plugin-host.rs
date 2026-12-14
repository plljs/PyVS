use std::path::PathBuf;

fn main() {
    // Refuse to run plugin code unless release hardening succeeded. This also
    // checks the Unix constructor result if POEM_DISABLE_HARDENING was set.
    if !poem_hardening::may_start_process() {
        eprintln!("process hardening could not be applied; refusing to start");
        std::process::exit(1);
    }

    let mut request = None;
    let mut response = None;
    let mut arguments = std::env::args_os().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.to_string_lossy().as_ref() {
            "--request" => request = arguments.next().map(PathBuf::from),
            "--response" => response = arguments.next().map(PathBuf::from),
            _ => {
                eprintln!("invalid plugin host argument");
                std::process::exit(2);
            }
        }
    }
    let Some(request) = request else {
        eprintln!("missing --request");
        std::process::exit(2);
    };
    let Some(response) = response else {
        eprintln!("missing --response");
        std::process::exit(2);
    };
    if let Err(error) = poem_plugins::wasm::run_plugin_host_worker(&request, &response) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
