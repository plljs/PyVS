//! Computer Use MCP server (stdio). Started by the host from `plugin.json`.
//!
//! Settings come from `${PLUGIN_DATA}/settings.json` (written by this plugin's settings page).
//! While Computer Use is disabled (or cannot start) the server does not expose any desktop tool:
//! it stays up as a degraded server that only reports why, so the reason reaches the user and the
//! model instead of a bare "server failed to start".

use poem_computer_use as cu;
use std::io::BufReader;

fn main() {
    match run() {
        Ok(()) => {}
        Err(reason) => {
            eprintln!("{reason}");
            let stdin = std::io::stdin();
            // The user can flip the switch in Settings while this process is running. The change
            // only takes effect on the next start, so say that instead of repeating "turned off".
            let recheck = || match cu::settings::settings_path().map(|path| cu::settings::load(&path)) {
                Some(Ok(settings)) if settings.enabled && reason.contains("turned off") => Some(
                    "Computer Use has been turned on in Settings, but this server started before that and must be restarted to pick it up. Ask the user to restart Poem (or disable and re-enable the Computer Use plugin), then start a new conversation."
                        .to_string(),
                ),
                _ => None,
            };
            if let Err(error) = cu::degraded::run_with_recheck(&reason, stdin.lock(), std::io::stdout(), recheck) {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
    }
}

/// Starts the real server. `Err` carries the reason it cannot run; the caller then serves the
/// degraded protocol so that reason is visible.
fn run() -> Result<(), String> {
    let Some(path) = cu::settings::settings_path() else {
        return Err("PLUGIN_DATA is not set; this server must be started by the Poem plugin host".to_string());
    };
    let settings = match cu::settings::load(&path) {
        Ok(settings) => settings,
        Err(error) => {
            return Err(format!("computer-use settings are unreadable: {error}"));
        }
    };
    // A switch that is off does not stop the server from starting: the live gate below refuses
    // every desktop call until the user turns it on, and that takes effect without a restart.
    // (Starting while off creates the private desktop and driver, which is cheap and invisible.)
    // Isolation and desktop scope come only from the settings file, never from the parent
    // environment, so the model-visible environment cannot widen them.
    for key in [
        cu::computer_use::COMPUTER_USE_ISOLATION_ENV,
        cu::computer_use::COMPUTER_USE_ALLOW_DESKTOP_SCOPE_ENV,
        cu::computer_use::COMPUTER_USE_VIRTUAL_SCREEN_ENV,
        cu::computer_use::COMPUTER_USE_SCREENSHOT_MODE_ENV,
    ] {
        // SAFETY: called at start-up before any other thread exists.
        unsafe { std::env::remove_var(key) };
    }
    for (key, value) in settings.backend_env() {
        // SAFETY: as above.
        unsafe { std::env::set_var(key, value) };
    }

    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let Some(choice) = cu::computer_use_provider_choice_from_env() else {
        let searched = cu::cua_driver_exe_search_list()
            .into_iter()
            .map(|(label, path)| format!("{label}: {}", path.display()))
            .collect::<Vec<_>>()
            .join("; ");
        return Err(format!(
            "no cua-driver found (the plugin package should contain bin/cua-driver/cua-driver.exe). Searched: {searched}"
        ));
    };
    let teach_mode = match &choice {
        cu::ComputerUseProviderChoice::PythonBridge(config) => config.teach_overlay_enabled(),
        cu::ComputerUseProviderChoice::CuaDriver(_) => false,
    };
    let isolation = match cu::isolation_mode_from_env() {
        Ok(isolation) => isolation,
        Err(error) => return Err(error),
    };
    let provider = match choice.try_into_provider_with_isolation(isolation) {
        Ok(provider) => provider,
        Err(error) => return Err(error),
    };
    // Ends the cua-driver session on every exit (EOF, error, early return).
    let _session_guard = provider.cua_session_guard();
    // Hidden-desktop teardown: dropping this terminates the driver and every app on the private
    // desktop. Declared after the session guard so the session ends first.
    let _hidden_desktop_guard = provider.hidden_desktop_guard();
    let health = provider.health_check();
    if !health.ready {
        return Err(format!(
            "computer-use bridge health check failed: {}",
            health.error.as_deref().unwrap_or("unknown health failure")
        ));
    }
    let screenshot_mode = cu::screenshot_mode_from_env();
    let runtime = cu::ComputerUseSessionRuntime::new(
        provider,
        cu::ComputerUseRuntimeCapabilities {
            teach_mode,
            desktop_provider: true,
            screenshot_filtering: true,
            screenshot_image_disabled: !screenshot_mode.includes_image(),
            os_permissions: health.os_permissions,
            ..Default::default()
        },
    );
    // Untrusted-app questions go to the client as `elicitation/create` over this same stdio channel.
    let server_requests = cu::ServerRequestHub::new();
    let prompt_hub = server_requests.clone();
    cu::set_untrusted_app_prompt_handler(move |prompt| {
        cu::decide_untrusted_app_via_client(&prompt_hub, &prompt, cu::ELICITATION_TIMEOUT)
    });
    // `request_access` is asked in the client's own dialog when it supports that; otherwise the
    // PowerShell dialog is used.
    let access_hub = server_requests.clone();
    cu::set_access_prompt_handler(move |payload| {
        cu::decide_access_via_client(&access_hub, payload, cu::ELICITATION_TIMEOUT)
    });
    // Apps that drop background input may ask the user for a short, one-app focus grant.
    let focus_hub = server_requests.clone();
    cu::set_focus_prompt_handler(move |app, action| {
        cu::decide_focus_via_client(&focus_hub, app, action, cu::ELICITATION_TIMEOUT)
    });
    // The on/off switch is re-read before every call, so Settings takes effect without a restart.
    // Publish read-only status next to the settings so the settings page can show it.
    let publisher = std::sync::Arc::new(cu::status_report::StatusPublisher::new(
        path.clone(),
        cu::status_report::Status {
            state: "running",
            detail: String::new(),
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION"),
            isolation: std::env::var(cu::computer_use::COMPUTER_USE_ISOLATION_ENV).unwrap_or_default(),
            screenshot_mode: settings.screenshot_mode.clone(),
            allow_desktop_scope: settings.allow_desktop_scope,
            apps: Vec::new(),
            recent: Vec::new(),
        },
    ));
    publisher.publish_now();
    let runtime = std::sync::Arc::new(runtime);
    // Emergency stop (Ctrl+Alt+Esc): the same stop as the settings page, plus cancelling the
    // helper processes of the current call and forgetting remembered approvals.
    let stop_path = path.clone();
    let stop_hub = server_requests.clone();
    let stop_runtime = std::sync::Arc::clone(&runtime);
    cu::emergency_stop::start(std::sync::Arc::new(move || {
        if !cu::settings::switch_off(&stop_path) {
            eprintln!("computer-use: could not write the switch off to {}; the emergency stop still cancels the current work", stop_path.display());
        }
        stop_hub.forget_access_approvals();
        stop_runtime.cancel_pending_processes();
    }));
    // Old screenshots are removed at start-up too, not only when a new one is saved.
    cu::screenshot_store::prune_root();
    let observed = std::sync::Arc::clone(&runtime);
    let observer_publisher = std::sync::Arc::clone(&publisher);
    let gated = cu::live_gate::LiveGatedRuntime::new(
        cu::live_gate::Shared(std::sync::Arc::clone(&runtime)),
        cu::live_gate::SettingsFileSource::new(path),
    )
    .with_observer(Box::new(move |tool, ok| {
        let apps = observed
            .session_state()
            .allowed_apps
            .iter()
            .map(|grant| (grant.display_name.clone(), grant.tier.clone()))
            .collect();
        observer_publisher.record(tool, ok, apps);
    }));
    let runtime = gated;
    match cu::run_computer_use_mcp_stdio_loop_with_server_requests(
        BufReader::new(stdin.lock()),
        stdout,
        &runtime,
        &server_requests,
    ) {
        Ok(()) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}
