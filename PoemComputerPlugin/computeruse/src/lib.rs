//! Computer Use plugin: backends (cua-driver / python bridge), hidden desktop, MCP stdio server and
//! the untrusted-app approval channel. Self-contained: no dependency on the host's crates.

pub mod computer_use;
pub mod degraded;
pub mod emergency_stop;
mod cdp;
mod elevation;
mod computer_use_cua;
mod computer_use_vdesk;
#[cfg(test)]
mod back_to_back_tests;
#[cfg(all(windows, test))]
mod computer_use_e2e_tests;
pub mod host_shim;
pub mod jsonrpc;
pub mod live_gate;
pub mod screenshot_store;
pub mod server_requests;
pub mod status_report;
pub mod settings;
pub mod untrusted_app_prompt;

pub(crate) use jsonrpc::{
    McpJsonRpcId, McpJsonRpcMessage, McpJsonRpcWireRequest, McpJsonRpcWireResponse,
};

pub use computer_use::{
    cua_backend_label_from_env,
    COMPUTER_USE_ALLOW_DESKTOP_SCOPE_ENV, COMPUTER_USE_AUTO_UNHIDE_ENV, COMPUTER_USE_HELPER_ENV,
    COMPUTER_USE_HOST_BUNDLE_ID_ENV, COMPUTER_USE_LOCK_PATH_ENV, COMPUTER_USE_MCP_SERVER_NAME,
    COMPUTER_USE_NOT_WIRED_MESSAGE, COMPUTER_USE_PERMISSION_COMMAND_ENV,
    COMPUTER_USE_PERMISSION_SCRIPT_ENV, COMPUTER_USE_PYTHON_ENV,
        COMPUTER_USE_TEACH_STEP_COMMAND_ENV, COMPUTER_USE_TEACH_WORKING_COMMAND_ENV,
    COMPUTER_USE_USER_DENIED_BUNDLE_IDS_ENV, ComputerUseAccessDeniedApp, ComputerUseAccessRequest,
    ComputerUseAction, ComputerUseActionKind, ComputerUseAppGrant, ComputerUseAppTier,
    ComputerUseApplicationProvider, ComputerUseClipboardProvider, ComputerUseCoordinate,
    ComputerUseDesktopProvider, ComputerUseDetectedApp, ComputerUseDisplayGeometry,
    ComputerUseGrantFlags, ComputerUseInputProvider, ComputerUseInstalledApp, ComputerUseLockState,
    ComputerUseMouseButton, ComputerUseOsPermissionState, ComputerUseOsPermissions,
    ComputerUsePixelStalenessResult, ComputerUsePlatform, ComputerUseProviderParts,
    ComputerUsePythonBridgeConfig, ComputerUsePythonBridgeEnvStatus,
    ComputerUsePythonBridgeProvider, ComputerUseResolvedAppRequest, ComputerUseRuntime,
    ComputerUseRuntimeCapabilities, ComputerUseScreenshotProvider, ComputerUseScreenshotSnapshot,
    ComputerUseScrollDirection, ComputerUseSessionRuntime, ComputerUseSessionState,
    ComputerUseTeachDecision, ComputerUseTeachStep, ComputerUseToolCallOutput,
    ComputerUseToolRequest, ComputerUseWindowDisplay, ComputerUseWindowLocation,
    NotWiredComputerUseRuntime, computer_use_python_bridge_config_from_env,
    computer_use_provider_choice_from_env, computer_use_provider_health_from_env,
    computer_use_python_bridge_env_status, computer_use_python_bridge_health_from_env,
    computer_use_tools, ComputerUseProviderChoice, dispatch_computer_use_action_to_provider,
    handle_computer_use_mcp_json_line, handle_computer_use_mcp_json_line_with_runtime,
    is_system_key_combo, parse_computer_use_tool_request, run_computer_use_mcp_stdio_loop,
    run_computer_use_mcp_stdio_loop_with_runtime, run_computer_use_mcp_stdio_loop_with_server_requests,
    scale_computer_use_coordinate,
};
pub use computer_use_cua::{
    AppLauncher, CUA_DRIVER_EXE_ENV, CuaDriverBackend, CuaHealth, CuaToolResult, CuaToolTransport,
    IsolationMode, ScreenshotMode, StdioCuaTransport, screenshot_mode_from_env, cua_driver_exe_search_list, isolation_mode_from_env,
    isolation_mode_from_env_value, resolve_cua_driver_exe,
};
pub use computer_use_vdesk::{
    DesktopChild, HiddenDesktop, HiddenDesktopCuaTransport, UntrustedAppDecision,
};
pub use server_requests::{
    ELICITATION_TIMEOUT, ServerRequestError, ServerRequestHub, ask_access, ask_focus, decide_access_via_client, decide_focus_via_client, set_focus_prompt_handler,
    decide_untrusted_app_via_client, set_access_prompt_handler,
};
pub use untrusted_app_prompt::{
    UntrustedAppPrompt, UntrustedAppPromptHandler, sanitize_for_display,
    set_untrusted_app_prompt_handler,
};
