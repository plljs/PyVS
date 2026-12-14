fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Check before creating the runtime on every release platform. This also
    // prevents POEM_DISABLE_HARDENING from bypassing the Unix constructor.
    if !poem_hardening::may_start_process() {
        return Err("process hardening could not be applied; refusing to start".into());
    }

    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(poem_app_server::entrypoints::run_memory_http(
            &std::env::args().skip(1).collect::<Vec<_>>(),
        ))
}
