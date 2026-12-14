fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Check before creating the runtime on every release platform. Unix's
    // constructor can return false when POEM_DISABLE_HARDENING is set.
    if !poem_hardening::may_start_process() {
        return Err("process hardening could not be applied; refusing to start".into());
    }

    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(poem_agent_bridge::host::run(
            &std::env::args().skip(1).collect::<Vec<_>>(),
            &[],
        ))
}
