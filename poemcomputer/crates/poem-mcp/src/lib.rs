//! PoemAI MCP 协议能力。
//!
//! 本 crate 重建 initialize、tools、resources、prompts 和 auth 的可测试协议边界。
//! 新增传输层支持，包括 stdio、SSE 和流式 HTTP 传输模式。
//!
//! ## 新增核心类型（v2.0）
//!
//! - `McpConnectionManager`: 热交换连接管理器（ArcSwap 模式）
//! - `McpToolInfo`: 双身份工具信息（原始名 + 显示名）
//! - `ToolCatalog`: 多层优先级工具目录
//! - `McpElicitationEngine`: 级联决策引擎
//! - `McpSessionState`: Session 拥有的 MCP 状态

pub mod auth;
pub mod channel;
pub mod chrome;
pub mod config_model;
pub mod connection_manager;
pub mod disk_cache;
pub mod elicitation;
pub mod elicitation_engine;
pub mod env_expansion;
pub mod error;
pub mod headers;
pub mod hybrid_transport;
pub mod ide;
pub mod initialize;
pub mod jsonrpc;
pub mod naming;
pub mod permission;
pub mod prompt;
pub mod registry;
pub mod resource;
pub mod server;
pub mod session_state;
mod sse_router;
pub mod stdio_server;
pub mod tool;
pub mod tool_catalog;
pub mod tool_info;
pub mod transport;
mod transport_network;
pub mod validation;

pub use auth::{
    AuthDecision, AuthError, AuthPolicy, AuthServerMetadataDiscoveryStep, OAuthAuthenticator,
    OAuthConfig, OAuthToken, auth_server_metadata_discovery_step, get_scope_from_metadata,
};
pub use channel::{
    CHANNEL_MESSAGE_METHOD, CHANNEL_PERMISSION_METHOD, CHANNEL_PERMISSION_REQUEST_METHOD,
    ChannelAllowlistEntry, ChannelClientSummary, ChannelEntry, ChannelEntryKind,
    ChannelGateContext, ChannelGateResult, ChannelGateSkipKind, ChannelInboundMessage,
    ChannelPermissionBehavior, ChannelPermissionReply, ChannelPermissionResponse, ChannelRuntime,
    SubscriptionType, effective_channel_allowlist, filter_permission_relay_clients,
    find_channel_entry, gate_channel_server, is_channel_allowlisted, parse_channel_entries,
    parse_permission_reply, parse_plugin_identifier, short_request_id, truncate_for_preview,
    wrap_channel_message,
};
pub use chrome::{
    BASE_CHROME_PROMPT, CHROME_DEV_EXTENSION_ID, CHROME_EXTENSION_URL,
    CHROME_INTERNAL_EXTENSION_ID, CHROME_NATIVE_HOST_IDENTIFIER, CHROME_NATIVE_HOST_MANIFEST_NAME,
    CHROME_NATIVE_HOST_VERSION, CHROME_NATIVE_MAX_MESSAGE_SIZE, CHROME_PROD_EXTENSION_ID,
    CHROME_TOOL_SEARCH_INSTRUCTIONS, ChromeAutoEnableContext, ChromeBrowserDataPath,
    ChromeBrowserLoopEvidenceInput, ChromeBrowserLoopEvidenceReport,
    ChromeBrowserLoopObservedEvents, ChromeBrowserProfileSnapshot, ChromeEnableContext,
    ChromeExtensionDetectionPlatform, ChromeExtensionDetectionResult,
    ChromeInstalledExtensionSnapshot, ChromeMcpBridgeOutput, ChromeMcpBridgeState, ChromeMcpSetup,
    ChromeNativeHostInstallAction, ChromeNativeHostInstallPlan, ChromeNativeHostInstallPlatform,
    ChromeNativeHostInstallTarget, ChromeNativeHostManifest, ChromeNativeHostOutput,
    ChromeNativeHostPlatform, ChromeNativeHostState, ChromeNativeMessageBuffer,
    ChromeSocketDirEntry, ChromeSocketLifecycleAction, ChromeSocketLifecycleApplyResult,
    ChromeSocketListener, ChromeSocketPathKind, ChromeSocketPlatform, ChromeSocketStream,
    ChromiumBrowser, POEM_IN_CHROME_MCP_SERVER_NAME, POEM_IN_CHROME_SKILL_HINT,
    POEM_IN_CHROME_TOOL_NAMES, POEM_IN_CHROME_TOOL_SERVER_NAME, SKILL_ACTIVATION_MESSAGE,
    apply_chrome_socket_lifecycle_actions, bind_current_chrome_native_host_listener,
    chrome_all_socket_paths_from_entries, chrome_browser_data_paths_portable,
    chrome_extension_ids_for_user, chrome_native_host_install_plan,
    chrome_native_host_install_targets, chrome_native_host_manifest,
    chrome_native_host_manifest_json, chrome_native_host_wrapper_script, chrome_secure_socket_path,
    chrome_skill_prompt, chrome_socket_dir, chrome_socket_name, chrome_socket_start_plan,
    chrome_socket_stop_plan, decode_chrome_native_message, decode_chrome_native_message_stream,
    detect_chrome_extension_installation_portable, encode_chrome_native_message,
    is_poem_in_chrome_mcp_server, is_poem_in_chrome_tool_name, poem_in_chrome_allowed_tools,
    render_chrome_browser_loop_evidence_template_json,
    render_chrome_browser_loop_probe_evidence_json, run_chrome_mcp_bridge_frame_loop,
    run_chrome_mcp_bridge_scripted_frame_loop, run_chrome_mcp_bridge_stream,
    run_chrome_native_host_frame_loop, run_chrome_native_host_stream,
    run_chrome_native_host_transport, setup_poem_in_chrome_mcp, should_auto_enable_poem_in_chrome,
    should_enable_poem_in_chrome, validate_chrome_native_host_install_plan,
    verify_chrome_browser_loop_evidence_json, verify_chrome_browser_loop_evidence_value,
};
pub use config_model::{
    ConfigScope, DedupPluginMcpServersResult, McpCliState, McpConfig, McpConfigOAuth,
    McpConfigTransport, McpJsonConfig, NamedMcpItem, SerializedClient, SerializedTool,
    ServerResourceSummary, SuppressedMcpServer, command_arrays_match, command_belongs_to_server,
    dedup_plugin_mcp_servers, encode_mcp_query_value, exclude_commands_by_server,
    exclude_resources_by_server, exclude_tools_by_server, filter_commands_by_server,
    filter_mcp_prompts_by_server, filter_resources_by_server, filter_tools_by_server,
    is_mcp_command, is_mcp_tool, is_tool_from_mcp_server, logging_safe_mcp_base_url,
    mcp_config_to_server_config, mcp_configs_to_server_manager, mcp_server_scope_from_tool_name,
    mcp_server_signature, parse_headers, serialized_tool_schema, server_command_array, server_url,
    stable_config_json_without_scope, unwrap_ccr_proxy_url,
};
pub use elicitation::{
    ElicitationAction, ElicitationCompletionRegistry, ElicitationHookDecision, ElicitationMode,
    ElicitationParams, ElicitationRequest, ElicitationResult, ElicitationResultHookDecision,
    FnElicitationResponder, McpElicitationHandler, McpElicitationHookRuntime,
    McpElicitationResponder, McpElicitationRuntime, NoopElicitationHookRuntime,
    SharedMcpElicitationRuntime,
};
pub use env_expansion::{EnvExpansionResult, expand_env_vars_in_string, expand_env_vars_with};
pub use error::{McpError, redact_diagnostic};
pub use headers::{McpHeaders, merge_mcp_server_headers, parse_headers_helper_output};
pub use ide::{
    ConnectedIdeClientSummary, DetectedIdeInfo, IDE_CLOSE_TAB_TOOL_NAME, IDE_MCP_SERVER_NAME,
    IDE_OPEN_DIFF_TOOL_NAME, IdeDiffOpenRequest, IdeLockfileCleanupState, IdeLockfileInfo,
    IdeWindowsUserDirEntry, IdeWorkspacePlatform, check_wsl_distro_match,
    cleanup_stale_ide_lockfiles_from_dirs, connected_ide_client_summary,
    connected_ide_display_name, connected_ide_server, detected_ide_from_lockfile_info,
    detected_ide_to_mcp_config, detected_ides_from_lockfile_infos,
    has_access_to_ide_extension_diff_feature, ide_close_tab_request, ide_config_home_dir_from_env,
    ide_lockfile_candidate_dirs, ide_lockfile_candidate_dirs_from_fs,
    ide_lockfile_matches_workspace, ide_open_diff_request, ide_server_has_diff_tools,
    ide_server_running_in_windows, parse_ide_lockfile_info, parse_ide_tool_result_response,
    parse_ide_tool_result_value, read_sorted_ide_lockfile_infos_from_dirs,
    resolve_ide_host_from_route, should_delete_ide_lockfile, should_show_diff_in_ide,
    sorted_ide_lockfiles_from_dirs, stale_ide_lockfiles_to_delete, terminal_to_ide_display_name,
    windows_path_to_wsl_local_path_fallback, wsl_path_to_windows_ide_path,
};
pub use initialize::{
    ClientCapabilities, InitializeRequest, InitializeResponse, ServerCapabilities,
};
pub use jsonrpc::{
    McpJsonRpcErrorObject, McpJsonRpcHandler, McpJsonRpcId, McpJsonRpcMessage, McpJsonRpcRequest,
    McpJsonRpcResponse, McpJsonRpcWireNotification, McpJsonRpcWireRequest, McpJsonRpcWireResponse,
    McpServerToClientDispatch, dispatch_server_to_client_elicitation,
    dispatch_server_to_client_elicitation_json,
};
pub use naming::{
    McpNameInfo, McpPermissionToolName, McpToolIdentity, build_mcp_tool_name,
    extract_mcp_tool_display_name, get_mcp_display_name, get_mcp_prefix,
    get_tool_name_for_permission_check, mcp_info_from_string, normalize_name_for_mcp,
};
pub use permission::{McpPermissionGate, McpPermissionMode};
pub use prompt::{McpPrompt, PromptArgument, PromptMessage};
pub use registry::{
    FixtureMcpProvider, McpCancellationToken, McpConnectionIdentity, McpProvider, McpRegistry,
    McpRequestControl, McpRoutingCatalog, PermissionCheck, RealMcpProvider, SUPPORTED_PROTOCOLS,
    UnconfiguredMcpProvider, catalog_pagination_limits,
};
pub use resource::{McpResource, ResourceContent, ResourceTemplate};
pub use server::{McpServerConfig, McpServerInstance, McpServerManager, ServerEvent, ServerState};
pub use stdio_server::{
    StdioServerConfig, StdioToolService, run_stdio_server, run_stdio_server_io_with_service,
    run_stdio_server_with_registry, run_stdio_server_with_service,
};
pub use tool::{McpTool, ToolAnnotations, ToolCallResult, ToolResultContent};
pub use transport::{
    McpMetadataChangeKind, McpMetadataChangeObserver, McpNotificationObserver, TransportConfig,
    TransportConnection, TransportState, TransportType, stdio_process_lifetime,
};
pub use validation::{
    ValidationResult, get_enum_label, get_enum_labels, get_enum_values, get_format_hint,
    get_multi_select_label, get_multi_select_labels, get_multi_select_values, is_date_time_schema,
    is_enum_schema, is_multi_select_enum_schema, looks_like_iso8601, validate_elicitation_input,
    validate_json_schema_document, validate_json_schema_instance,
};

// ── 新增 v2.0 类型导出 ──────────────────────────────────────────────

pub use connection_manager::{
    ConnectionManagerBuilder, ConnectionManagerConfig, ConnectionManagerStats,
    MCP_METADATA_SCHEMA_VERSION, McpCacheScope, McpConnectionManager, PromptCacheEntry,
    ResourceCacheEntry, ServerStatus, ToolCacheEntry,
};
pub use disk_cache::{
    DiskCache, DiskCacheConfig, DiskCacheError, DiskCacheStats, FileSystemDiskCache,
    InMemoryDiskCache,
};
pub use elicitation_engine::{
    CascadeMode, DecisionPattern, DecisionRule, DecisionStep, ElicitationDecision,
    ElicitationRequestType, ElicitationResponse, ElicitationResponseDecision, McpElicitationEngine,
    PolicyDecision,
};
pub use session_state::{
    EventStreamSubscription, McpSessionState, RequestTracker, ServerConnectionState,
    ServerConnectionStatus, SessionStats,
};
pub use tool_catalog::{Tier, ToolCatalog, ToolCatalogBuilder, ToolConflict};
pub use tool_info::{McpToolInfo, ToolInfoNormalizer, ToolSource, ToolTier};

/// Escapes control characters and bidi overrides as `\u{..}` so text from an MCP server is shown
/// exactly as received (no hidden characters, no right-to-left spoofing).
pub fn sanitize_for_display(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_control() || is_bidi_control(ch) {
            out.push_str(&format!("\\u{{{:04x}}}", ch as u32));
        } else {
            out.push(ch);
        }
    }
    out
}

fn is_bidi_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

#[cfg(test)]
mod sanitize_for_display_tests {
    use super::sanitize_for_display;

    #[test]
    fn escapes_control_and_bidi_characters_and_keeps_plain_text() {
        assert_eq!(sanitize_for_display("evil\u{202e}gpj"), "evil\\u{202e}gpj");
        assert_eq!(sanitize_for_display("a\u{1b}[31mb"), "a\\u{001b}[31mb");
        assert_eq!(sanitize_for_display("plain-server_1"), "plain-server_1");
    }
}
