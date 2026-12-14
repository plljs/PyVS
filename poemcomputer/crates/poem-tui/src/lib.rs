//! PoemAI 终端 UI 基础库。
//!
//! 本 crate 用 Rust 重建旧 Ink UI 的核心渲染边界：节点树、文本样式、纵向/横向布局、
//! 选择列表、面板、对话框和关键屏幕快照。当前实现不进入 raw mode、不接管真实终端，
//! 先提供可测试的离屏渲染模型，供后续逐屏 1:1 迁移。
//!
//! ## 模块概述
//!
//! - [`core`] - 核心类型：颜色、文本样式、UI 节点、布局枚举
//! - [`vdom`] - 虚拟 DOM 实现
//! - [`layout`] - Flexbox 布局引擎
//! - [`screen`] - 屏幕缓冲区和差异化渲染
//! - [`output`] - 输出操作收集器
//! - [`render_node`] - 节点到输出渲染
//! - [`renderer`] - 离屏渲染器
//! - [`terminal_backend`] - crossterm 终端后端
//! - [`cursor`] - 光标管理
//! - [`clipboard`] - 剪贴板集成
//! - [`mouse`] - 鼠标事件支持
//! - [`scroll`] - 滚动支持
//! - [`event_loop`] - TUI 事件循环
//! - [`terminal`] - 终端事件和命令

pub mod agent_wizard;
pub mod agents;
pub mod ask_user_question;
pub mod background_tasks;
pub mod capability_manifest;
pub mod clipboard;
pub mod command_palette;
pub mod completion_layout;
pub mod components;
pub mod controls;
pub mod core;
pub mod cursor;
pub mod custom_select;
pub mod design_system;
pub mod diff;
pub mod elicitation_dialog;
pub mod event_loop;
pub mod expand_toggle;
pub mod export_dialog;
pub mod file_completion;
pub mod hooks;
pub mod input;
pub mod keybindings;
pub mod layout;
pub mod layout_runtime;
pub mod logo;
pub mod mcp;
pub mod mcp_legacy;
pub mod mcp_server_menu;
pub mod memory;
pub mod messages;
pub mod messages_v2;
pub mod mouse;
pub mod notifications;
pub mod output;
pub mod permission_dialog;
pub mod permission_ui;
pub mod prompt_input;
pub mod prompt_input_legacy;
pub mod prompt_input_v2;
pub mod render_node;
pub mod renderer;
pub mod request_dock;
pub mod sandbox_config;
pub mod screen;
pub mod screens;
pub mod scroll;
pub mod session_manager;
pub mod settings_help;
pub mod settings_legacy;
pub mod settings_v2;
pub mod shell_progress;
pub mod spinner;
pub mod syntax_highlight;
pub mod task_messages;
pub mod tasks_v2;
pub mod team_ui;
pub mod teams_v2;
pub mod terminal;
pub mod terminal_backend;
pub mod terminal_query;
pub mod text_width;
pub mod theme_opencode;
pub mod tool_display;
pub mod ui_color_theme;
pub mod vdom;
pub mod virtual_scroll;
pub mod widgets;
pub mod workflow_continuation;

// ── 新增模块 ──

pub mod agent_detail;
pub mod auto_mode_dialog;
pub mod compact_summary;
pub mod config_dialog;
pub mod context_visualization;
pub mod coordinator_status;
pub mod cost_threshold;
pub mod diagnostics;
pub mod diff_dialog;
pub mod effort_indicator;
pub mod exit_dialog;
pub mod file_path_link;
pub mod history_search;
pub mod ide_status;
pub mod idle_return;
pub mod input_modes;
pub mod keybinding_warnings;
pub mod language_picker;
pub mod log_selector;
pub mod markdown_table;
pub mod mcp_settings;
pub mod mcp_tool_detail;
pub mod memory_indicator;
pub mod message_actions;
pub mod message_list_legacy;
pub mod message_metadata;
pub mod message_selector;
pub mod model_picker;
pub mod model_profile_wizard;
pub mod onboarding;
pub mod ordered_list;
pub mod output_style;
pub mod permission_extras;
pub mod progress_bar;
pub mod quick_open;
pub mod search_box;
pub mod session_hint;
pub mod shortcut_hint;
pub mod slider;
pub mod stats_panel;
pub mod tabs;
pub mod theme_picker;
pub mod theme_provider;
pub mod thinking_toggle;
pub mod token_warning;
pub mod tool_loader;
pub mod tree_select;

// ── 最新补全模块 ──

pub mod animation;
pub mod app_state;
pub mod grouped_tool_use;
pub mod markdown_renderer;
pub mod paste_handler;
pub mod structured_diff;
pub mod tool_use_loader;

// ── ratatui 迁移 ──

pub mod permission_modal;
pub mod ratatui_app;
pub mod ratatui_backend;
pub mod ratatui_bridge;
pub mod ratatui_host;
pub mod ratatui_scrollback;
pub mod run;
pub mod views;

// ── TUI 基础框架模块 ──

pub mod event;
pub mod repl;
pub mod state;
pub mod theme;
pub mod tui_widgets;

// ── 向后兼容导出 ──

pub use capability_manifest::render_capability_summary;
pub use components::{SelectOption, pane, permission_dialog, select};
pub use controls::{
    BoxControl, ListControl, ListItem, ModalControl, TextControl, controls_overview,
};
pub use core::{
    AlignItems, BorderStyle, Color, Direction, DisplayMode, FlexWrap, JustifyContent, LayoutEdge,
    LayoutGutter, MeasureMode, Overflow, PositionType, TextNode, TextStyle, TextWrap, TuiColor,
    TuiError, UiNode, Viewport,
};
pub use event_loop::{FocusManager, TuiApp, TuiRuntime, TuiRuntimeConfig, TuiRuntimeResult};
pub use file_completion::{
    FileCompletionEntry, FileCompletionEntryType, FileCompletionState, get_file_completions,
    parse_path_input, scan_directory,
};
pub use input::{
    KeyCode, KeyEvent, KeyModifiers, SelectState, TextInputAction, TextInputState,
    VirtualListState, parse_key_sequence,
};
pub use keybindings::{Action, KeyBinding, KeyBindingConfig, KeyBindingConflict, detect_conflicts};
pub use layout::node::{ComputedLayout, LayoutMeasureFunc, LayoutNode};
pub use layout::style::{Dimension, EdgeValues, GapValues, LayoutStyle};
pub use layout_runtime::LayoutConstraint;
pub use messages::{
    MessageBlock, MessageItem, MessageRole, MessagesState, query_events_to_messages,
    render_markdown, render_message,
};
pub use mouse::{HitTestResult, MouseButton, MouseEvent, MouseEventAction, MouseEventKind};
pub use permission_ui::{
    PermissionAddRulesUpdate, PermissionDebugReasonView, PermissionDebugSuggestionView,
    PermissionDebugUnreachableRuleView, PermissionDecisionDebugInfoView, PermissionDialogState,
    PermissionExplanationView, PermissionHandlerChoice, PermissionHandlerFeedback,
    PermissionProtocolAddRulesUpdate, PermissionRequestView, PermissionRuleUpdate,
    PermissionSessionScope, PermissionUiDecision, render_permission_debug_info_probe_like_ts,
    render_permission_dialog_shortcut_probe_like_ts,
    render_permission_per_tool_variants_probe_like_ts,
    render_permission_rule_editing_probe_like_ts, render_permission_sandbox_wording_probe_like_ts,
    resolve_permission_handler, trust_dialog,
};
pub use prompt_input::{MentionCandidate, PromptInputState, VimMode};
pub use prompt_input_legacy::{
    render_prompt_input_completion_like_ts, render_prompt_input_paste_image_like_ts,
    render_prompt_input_queued_command_like_ts,
};
pub use renderer::{RenderOptions, Renderer};
pub use request_dock::{
    DockAction, DockField, DockFocus, DockHitTarget, DockLayout, DockOption, DockRect,
    RequestDockState, RequestKind,
};
pub use screen::{Cell, CellWidth, CharPool, HyperlinkPool, Rectangle, Screen, StylePool};
pub use screens::agent_management::{AgentListEntry, AgentManagementState};
pub use screens::file_picker::{FileEntry, FileEntryType, FilePickerState};
pub use screens::global_search::{
    GlobalSearchState, SearchResult, SearchResultType, SearchScopeFilter,
};
pub use screens::help::{HelpEntry, HelpScreenState, HelpSection};
pub use screens::history_search::{HistoryEntry, HistorySearchState};
pub use screens::layout_enhanced::{
    Breakpoint, MenuItem, ModalDialog, PopupMenu, ResponsiveLayout, ResponsiveValue,
    SplitDirection, SplitLayout, SplitPane,
};
pub use screens::mcp_management::McpManagementState;
pub use screens::permission_confirm::{
    IdeDiffPrompt, PermissionConfirmState, PermissionDecision as PermissionScreenDecision,
    PermissionRequest, render_diff_ide_prompt_like_ts,
};
pub use screens::permission_panel::{
    PanelChoice, PanelField, PanelModel, PanelRow, render_permission_panel,
};
pub use screens::settings::SettingsScreenState;
pub use screens::task_management::{TaskItem, TaskManagementState, TaskStatus as ScreenTaskStatus};
pub use screens::{
    DoctorState, ReplEntryState, ReplMessageLine, ReplRuntimeState, ScreenAction, ScreenId,
    ScreenManager, doctor_screen, render_repl_color_palette_like_ts,
    render_repl_ink_wrapping_like_ts, render_repl_keyboard_flow_like_ts,
    render_repl_streaming_state_like_ts, repl_entry_screen, repl_runtime_screen,
};
pub use scroll::{ScrollState, VirtualScroll};
pub use settings_help::{SettingsState, ThemeMode, WizardStep, help_v2, settings_screen, wizard};
pub use settings_legacy::{
    render_managed_settings_security_dialog_like_ts, render_settings_full_catalog_like_ts,
    render_settings_validation_errors_like_ts,
};
pub use team_ui::{
    BackgroundNavigationState, TaskListItem, TaskUiStatus, TeammateView, render_task_list,
    render_teammates,
};
pub use terminal::{TerminalCommand, TerminalConfig, TerminalEvent, TerminalFrame};
pub use terminal_query::{
    DA1_QUERY, DECRPM_NOT_RECOGNIZED, DECRPM_PERMANENTLY_RESET, DECRPM_PERMANENTLY_SET,
    DECRPM_RESET, DECRPM_SET, TerminalResponse, XTVERSION_QUERY, cursor_position_query, da2_query,
    decrqm_query, kitty_keyboard_query, osc_color_query, parse_terminal_response,
    xtversion_is_xterm_js,
};
pub use ui_color_theme::{
    UiColorTheme, clear_ui_color_theme, load_ui_color_theme_file, set_ui_color_theme,
};
pub use widgets::{
    AgentProgressState, CommandItem, CommandPaletteState, ContextWindowState, CostTracker,
    DiffLine, DiffLineKind, EffortLevel, Notice, NoticeLevel, RateLimitState, StatusBarState,
    agent_progress_line, command_palette, diff_view, notices_view, status_bar,
};
pub use workflow_continuation::{
    action_label, execute_workflow_continuation_action, render_workflow_continuation_summary,
};

// ── 新增组件导出 ──

pub use agent_wizard::{
    AgentType as WizardAgentType, AgentWizardStep, CreateAgentWizardState, WizardDialogLayout,
    WizardNavigationFooter,
};
pub use agents::{
    AgentConfig, AgentEditorState, AgentListItem, AgentListState, AgentStatus, AgentType,
    ResolvedAgentListItem, ResolvedAgentListState, ResolvedAgentSource,
};
pub use background_tasks::{
    BackgroundNavigationState as BgNavigationState, BackgroundTaskEntry, BackgroundTaskStatus,
    BackgroundTaskStatusLine, BackgroundTasksDialogState,
};
pub use custom_select::{CustomSelectAction, CustomSelectState, FuzzyPickerState, SelectGroup};
pub use design_system::{
    BorderedPane, DesignListItem, DialogButton, DialogState, DividerStyle, LoadingState,
    ProgressBarState, StatusIcon, TabItem, TabsState, divider, divider_styled, divider_with_label,
    list_view, status_icon, status_icon_with_text,
};
pub use diff::{DiffLineKind as DiffLineKindV2, DiffViewMode, DiffViewState, diff_stats_summary};
pub use logo::{LogoState, logo_compact, welcome_banner};
pub use mcp::{McpServer, McpServerStatus, McpTool, McpToolParam, McpViewState, mcp_summary};
pub use mcp_legacy::{
    render_mcp_agent_server_menu_like_ts, render_mcp_approval_flow_like_ts,
    render_mcp_import_dialog_like_ts, render_mcp_reconnect_state_like_ts,
    render_mcp_remote_server_menu_like_ts, render_mcp_stdio_server_menu_like_ts,
};
pub use mcp_server_menu::{
    AgentServerMenuState, McpConnectionStatus, McpReconnectState as McpMenuReconnectState,
    McpServerInfo, McpServerMenuAction, McpServerType as McpMenuServerType, McpToolDetailViewState,
    McpToolInfo, McpToolListViewState, McpToolParamInfo, RemoteServerMenuState,
    ServerApprovalDialogState, ServerMultiselectDialogState, StdioServerMenuState,
};
pub use memory::{MemoryEntry, MemoryPanelState, MemoryType, memory_summary};
pub use messages_v2::{
    ExportFormat, ExportOptions, MessageBlockV2, MessageExporter, MessageGroup,
    MessageGroupManager, MessageGroupType, MessageItemV2, MessageOperation, MessageOperationResult,
    MessageRoleV2, MessagesStateV2, RenderedMessageLine, ToolStatus, VirtualMessageListState,
    render_markdown_compat,
};
pub use permission_dialog::{
    BashPermissionDetail, FileEditPermissionDetail, FileWritePermissionDetail,
    McpToolPermissionDetail, PermissionDecision, PermissionDialogAction, PermissionDialogStateV2,
    PermissionHistoryEntry, PermissionHistoryState, PermissionPreset, PermissionPresetPickerState,
    PermissionPresetRule, PermissionRequestDetail, PermissionRuleExplanation, PermissionType,
    WebFetchPermissionDetail, builtin_presets, redact_target,
};
pub use prompt_input_v2::{
    CommandEntry, CompletionItem as PromptCompletionItem, ImageDimensions, InputMode,
    InputSuggestion, MentionCandidateV2, PastedImageContent, PastedTextContent,
    PromptInputActionV2, PromptInputStateV2, SuggestionProvider, SuggestionSource,
    recollapse_pasted_text_content, render_input_with_line_numbers,
};
pub use settings_v2::{
    ModelInfo, ModelPickerState, SettingItem, SettingItemType, SettingsPageState, SettingsSection,
    ThemeInfo, ThemePickerState, settings_screen_simple,
};
pub use spinner::{SpinnerAction, SpinnerState, spinner_list, spinner_with_progress};
pub use tasks_v2::{
    LogLevel, TaskDetail, TaskFilter, TaskListState, TaskLogEntry, TaskStats, TaskStatus,
};
pub use teams_v2::{TeamConfig, TeamViewState, TeammateInfo, TeammateStatus};

// ── 新增 UI 组件导出 ──

pub use command_palette::{
    CommandEntry as PaletteCommandEntry, CommandPaletteState as PaletteState, default_commands,
};
pub use expand_toggle::{ExpandableContent, ExpandableType, FullscreenState, handle_expand_key};
pub use export_dialog::{ExportDialogState, ExportFormat as ExportDialogFormat, ExportTarget};
pub use notifications::{
    APP_NOTIFICATION_DEFAULT_TIMEOUT_MS, AppNotification, AppNotificationPriority,
    AppNotificationQueueState, Notification, NotificationChannel, NotificationLevel,
    NotificationManager, NotificationMethod, NotificationSendPlan, NotificationTerminal,
    TERMINAL_BEL, TERMINAL_NOTIFICATION_DEFAULT_TITLE, TerminalMultiplexer,
    TerminalNotificationRequest, TerminalNotificationTarget, TerminalProgressState,
    build_notification_send_plan, build_terminal_notification_sequence,
    build_terminal_progress_sequence, next_app_notification_index,
};
pub use session_manager::{SessionInfo, SessionManagerState, SessionStatus};
pub use syntax_highlight::{
    HighlightToken, Language, SyntaxHighlighter, TokenKind, render_code_block,
};
pub use tool_display::{
    CollapsedContent, GroupedToolCalls, ToolCall, ToolCallStatus, ToolProgressIndicator,
};

// ── 新增 UI 组件导出（续） ──

pub use diagnostics::{Diagnostic, DiagnosticLevel, DiagnosticsState, FileDiagnostics};
pub use elicitation_dialog::{
    DevelopmentChannelsDialogState, ElicitationDialogState, ElicitationFormButton,
    ElicitationFormField, ElicitationFormFieldType, ElicitationType, FeedbackSurveyState,
    FilePermissionDialogState, PrBadgeState, QuestionOption, QuestionViewState,
    RemoteSessionDialogState, RemoteSessionStatus, SkillEntry, SkillsMenuState, TrustDialogState,
};
pub use exit_dialog::{ExitDialogState, ExitReason};
pub use history_search::{
    HistoryEntry as HistorySearchEntry, HistorySearchInputState,
    HistorySearchState as HistorySearchDialogState,
};
pub use markdown_table::{MarkdownTable, TableAlignment, TableColumn, parse_markdown_table};
pub use model_picker::{
    EffortLevel as ModelEffortLevel, ModelOption, ModelPickerState as ModelPickerDialogState,
    default_models,
};
pub use model_profile_wizard::{
    ProfileWizardOutcome, ProfileWizardState, ProfileWizardStep, WizardGroup, WizardProfile,
};
pub use onboarding::{OnboardingState, OnboardingStep, PermissionMode};
pub use theme_picker::{Theme, ThemePickerState as ThemePickerDialogState, default_themes};
pub use token_warning::{TokenWarningAction, TokenWarningLevel, TokenWarningState};
pub use virtual_scroll::{VirtualScrollState, handle_scroll_key};

// ── 更多新增 UI 组件导出 ──

pub use context_visualization::{
    ContextSuggestion, ContextSuggestionType, ContextVisualizationState, TokenCategory,
};
pub use cost_threshold::CostThresholdState;
pub use file_path_link::{FilePathLink, FilePathLinkState, extract_file_paths};
pub use language_picker::{LanguageDef, LanguagePickerState, default_languages};
pub use mcp_tool_detail::{McpToolDetailState, McpToolParamDetail, McpToolResult};
pub use message_actions::{MessageAction, MessageActionsState, MessageRole as MessageActionRole};
pub use message_list_legacy::{
    render_message_list_grouped_tool_rendering_like_ts,
    render_message_list_markdown_wrapping_like_ts, render_message_list_redacted_thinking_like_ts,
    render_message_list_timestamp_like_ts, render_message_list_virtual_list_like_ts,
};
pub use message_metadata::{MessageMetadata, MessageTimestamp, MessageTokenUsage, ModelLabel};
pub use message_selector::{MessageSelectorState, SelectableMessage, SelectorMode};
pub use output_style::{OutputStyle, OutputStyleState, default_output_styles};
pub use quick_open::{QuickOpenItem, QuickOpenItemType, QuickOpenState};
pub use shortcut_hint::{HintMode, Shortcut, ShortcutHintState, common_shortcuts, repl_shortcuts};
pub use slider::{RatchetState, SliderState};
pub use stats_panel::{SessionStats, StatsPanelState};
pub use thinking_toggle::{ThinkingPreset, ThinkingToggleState, default_thinking_presets};

// ── 更多新增组件导出 ──

pub use ide_status::{IdeConnectionStatus, IdeStatusState, IdeType};
pub use progress_bar::{ProgressBarState as SimpleProgressBarState, ProgressBarStyle};
pub use tabs::{Tab, TabsState as TabsComponentState, TabsStyle, handle_tab_key};
pub use theme_provider::{
    ThemeProvider, dark_theme, default_themes as default_theme_providers, dracula_theme,
    light_theme, solarized_dark_theme,
};

// ── Hooks 导出 ──

pub use hooks::{
    ArrowKeyHistoryState, BlinkState, CommandQueueState, CopyOnSelectState, DebounceState,
    DoublePressState, ElapsedTimer, InputBufferState, MinDisplayTimeState, QueueProcessorState,
    RetryState, ScheduledTaskEntry, ScheduledTasksState, ThrottleState, TimeoutState,
};

// ── 最终新增组件导出 ──

pub use compact_summary::CompactSummaryState;
pub use effort_indicator::{
    EffortIndicatorState, EffortLevel as EffortLevelIndicator, render_effort_selector,
};
pub use idle_return::{IdleReturnAction, IdleReturnState};
pub use keybinding_warnings::{
    KeybindingWarning, KeybindingWarningState, ValidationError, ValidationErrorsState, WarningLevel,
};
pub use log_selector::{LogEntry, LogLevel as LogEntryLevel, LogSelectorState};
pub use memory_indicator::MemoryUsageState;
pub use ordered_list::{OrderedList, OrderedListItem, UnorderedList, UnorderedListItem};
pub use search_box::{SearchBoxState, handle_search_key as handle_search_box_key};
pub use session_hint::{HintType as SessionHintType, SessionHint, SessionHintState};
pub use tool_loader::{ToolLoaderState, ToolProgressState};
pub use tree_select::{TreeNode, TreeSelectState};

// ── 最终补全组件导出 ──

pub use agent_detail::{AgentDetailState, ColorPickerState, ModelSelectorState, ToolSelectorState};
pub use auto_mode_dialog::{AutoModeDialogState, BypassPermissionsDialogState};
pub use config_dialog::{
    ConfigError, InvalidConfigDialogState, InvalidSettingsDialogState,
    WorkflowMultiselectDialogState, WorktreeExitDialogState,
};
pub use coordinator_status::{
    AgentStatusType, CoordinatorAgentStatus, CoordinatorState, InterruptedByUserState,
};
pub use diff_dialog::{
    DiffDetailState, DiffFileEntry, DiffFileListState, HookEntry, HooksConfigState,
};
pub use input_modes::{
    InputMode as PromptInputMode, InputModeState, PressEnterState, PromptFooterState,
    render_prompt_input_queued_commands_probe_like_ts,
};
pub use mcp_settings::{
    McpCapabilitiesState, McpCapability, McpParsingWarning, McpParsingWarningsState,
    McpReconnectState, McpServerType,
};
pub use permission_extras::{
    PermissionDebugInfo, PermissionExplanation, RiskLevel, SandboxPermissionRequest,
    WorkerBadgeState,
};
pub use sandbox_config::{
    SandboxConfigState, SandboxDependenciesState, SandboxDependency, SandboxOverride,
    SandboxOverridesState, SandboxPromptFooterHint, SandboxViolation, SandboxViolationState,
};
pub use shell_progress::{
    BashModeProgressState, ShellDetailState, ShellProgressState, ShellTimeState,
};

// ── 最新补全模块导出 ──

pub use animation::{
    FlashingState, GlimmerState, ProgressBarAnimationState, PulseState, TypewriterState,
    WaitingDotsState,
};
pub use app_state::{
    AppPhase, AppState, ModelInfo as AppModelInfo, PermissionMode as AppPermissionMode,
    SessionInfo as AppSessionInfo, StateListener, StateManager, TokenUsage, selectors,
};
pub use ask_user_question::render_ask_user_question_result_message_like_ts;
pub use clipboard::{
    ClipboardCopyResult, ClipboardImageCommands, ClipboardPlatform, clipboard_image_commands,
    read_image_from_clipboard, read_image_from_clipboard_with_commands,
};
pub use grouped_tool_use::{
    CollapsedReadSearchState, ExpandShellOutputState, GroupedToolItem, GroupedToolUseState,
    ToolGroupType, ToolItemStatus,
};
pub use paste_handler::{
    PASTE_THRESHOLD, PasteContent, PasteContentType, PasteHandlerState, PastedImageFile,
    as_image_file_path, format_image_ref, format_pasted_text_ref, get_pasted_text_num_lines,
    is_image_file_path, legacy_text_length, normalize_pasted_text, pasted_image_from_bytes,
    split_pasted_path_candidates, try_read_image_from_path,
};
pub use structured_diff::{
    DiffLineType, DiffViewMode as StructuredDiffViewMode, InlineDiff, SideBySideDiffState,
    StructuredDiffLine, StructuredDiffListState, StructuredDiffState, StructuredPatchHunk,
    diff_stats_summary as structured_diff_stats_summary, render_diff_file_list_like_ts,
    render_diff_hunk_controls_like_ts, render_diff_side_by_side_sizing_like_ts,
    render_diff_syntax_color_like_ts, render_hunk_controls_like_ts,
    render_side_by_side_sizing_like_ts, render_structured_patch_hunk_list_like_ts,
    render_syntax_color_like_ts,
};
pub use task_messages::{
    render_shutdown_message_like_ts, render_system_api_error_retry_like_ts,
    render_task_agent_team_status_like_ts, render_task_background_footer_like_ts,
    render_task_error_state_like_ts, render_task_resume_probe_like_ts,
    render_task_shutdown_state_like_ts,
};
pub use tool_use_loader::{ToolActivityState, ToolActivityStatus, ToolUseLoaderState};

// ── Markdown 渲染器导出 ──

pub use markdown_renderer::{
    MarkdownRenderOptions, MarkdownRenderer, render_markdown_nodes,
    render_markdown_nodes_with_width, render_markdown_styled,
};

// ── ratatui scrollback 后端导出 ──

pub use ratatui_scrollback::{
    ScrollbackBackend, ScrollbackTerminal, restore_scrollback_terminal, setup_scrollback_terminal,
};

// ── ratatui 桥接导出 ──

pub use ratatui_app::{App as RatatuiApp, RunState as RatatuiRunState};
pub use ratatui_backend::{
    restore_terminal as ratatui_restore_terminal, setup_terminal as ratatui_setup_terminal,
};
pub use ratatui_bridge::{
    BridgeAction, BridgeEvent, RatatuiBridgeRunner, is_ratatui_backend_enabled,
    run_interactive_session,
};
pub use ratatui_host::{HostEvent, InjectedEvent, RatatuiHost};
pub use run::{
    RunConfig as RatatuiRunConfig, run as ratatui_run, run_scrollback as ratatui_run_scrollback,
};

mod tool_details;
