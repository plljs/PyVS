use crate::{
    CliError, add_dir, advisor, agents, auth, branch, bridge, bridge_kick, btw, buddy, chrome,
    clear, color, commit, compact, config, context, copy, cost, desktop, diff, doctor, effort,
    exit, export, extra_usage, fast, feedback, files, heapdump, hooks, ide, init, init_verifiers,
    insights, install, install_github_app, install_slack_app, issue, keybindings, mcp, memory,
    mobile, model, output_style, passes, permissions, plan, plugin, pr_comments, privacy_settings,
    rate_limit_options, release_notes, reload_plugins, remote_env, rename, resume, review, rewind,
    runtime, sandbox_toggle, security_review, session, share, skills, stats, status, statusline,
    stickers, summary, tag, tasks, teleport, terminal_setup, theme, typed_plan_runtime,
    ultrareview, upgrade, usage, vim, voice,
};
use poem_config::{ConfigOverrides, ResolvedConfig};
use poem_i18n::t;
use poem_mcp::{McpRegistry, McpServerConfig, McpServerManager};
use poem_session::PlanSlugCache;
use poem_task::{RemoteAgentMetadataStore, TaskManager, TaskOutputDiskStore};
use poem_tools::ToolReadFileState;

use crate::session_agent_state::SessionAgentStateRegistry;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

/// CLI 命令。
///
/// 枚举覆盖当前阶段的 doctor、config、mcp、plugin 和 session 子命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliCommand {
    /// 帮助。
    Help,
    Goal {
        args: Vec<String>,
        compose: bool,
    },
    /// 版本。
    Version,
    /// 非交互式查询。
    Query {
        /// 用户输入文本。
        prompt: String,
        /// 可选恢复会话 ID。
        resume: Option<String>,
    },
    /// 交互式 REPL 模式。
    Interactive,
    /// 诊断。
    Doctor,
    DoctorAssist {
        issue: String,
        prompt_audit: bool,
    },
    DebugAssist {
        issue: String,
    },
    StuckAssist {
        issue: String,
        session: Option<String>,
    },
    /// 登录。
    Login {
        /// API key。
        api_key: String,
        /// Base URL。
        base_url: Option<String>,
        /// Provider 名称。
        provider: Option<String>,
        /// 仅请求 inference scope。
        inference_only: bool,
        /// 手动授权流程（不自动打开浏览器）。
        manual: bool,
        /// 预填充登录邮箱。
        login_hint: Option<String>,
    },
    /// 登出。
    Logout,
    /// 认证状态。
    AuthStatus,
    /// 状态。
    Status,
    /// 权限状态。
    Permissions,
    /// 用量汇总。
    Usage,
    /// Explain observed local transcript accounting without changing files.
    UsageExplain,
    /// 使用洞察报告。
    Insights {
        /// 原始 insights 参数；支持 `--homespaces`。
        args: Option<String>,
    },
    /// 记忆列表。
    MemoryList,
    MemoryValidate {
        path: std::path::PathBuf,
    },
    /// 写入 workspace 记忆。
    MemoryPut {
        key: String,
        value: String,
        ttl_seconds: Option<u64>,
    },
    /// 软删除 workspace 记忆。
    MemoryDelete {
        key: String,
        reason: String,
    },
    MemoryExtract {
        text: String,
    },
    MemoryEvents {
        after: i64,
        limit: u32,
    },
    MemoryReindex,
    MemoryVectorSync,
    MemoryRecall {
        request: String,
    },
    MemorySearch {
        request: String,
    },
    MemoryTree {
        request: String,
    },
    MemoryCube {
        request: String,
    },
    MemoryGraph {
        source: String,
        target: String,
        relation: Option<String>,
    },
    /// 技能列表。
    SkillsList,
    /// 使用生产运行时解析器校验技能文件或目录。
    SkillsValidate {
        path: PathBuf,
    },
    /// 任务列表。
    TasksList,
    /// 创建任务。
    TasksCreate {
        /// 任务 ID。
        id: String,
        /// 任务标题。
        title: String,
    },
    /// 停止任务。
    TasksStop {
        /// 任务 ID。
        id: String,
    },
    /// Advisor 模型配置。
    Advisor {
        /// 可选模型或 off/unset。
        arg: Option<String>,
    },
    /// Brief-only 模式切换。
    Brief,
    /// 配置列表。
    ConfigList,
    ConfigSchema {
        key: Option<String>,
    },
    ConfigValidate,
    ConfigAssist {
        request: String,
        read_only: bool,
    },
    /// 配置读取。
    ConfigGet {
        /// 配置键。
        key: String,
    },
    /// 配置写入。
    ConfigSet {
        /// 配置键。
        key: String,
        /// 配置值。
        value: String,
        /// 配置来源（user/project/local）。
        source: Option<String>,
    },
    /// 配置重置。
    ConfigReset {
        /// 配置键。
        key: String,
        /// 配置来源（user/project/local）。
        source: Option<String>,
    },
    /// MCP 列表。
    McpList,
    /// MCP 工具列表。
    McpTools,
    /// MCP 资源列表。
    McpResources,
    /// MCP Prompt 列表。
    McpPrompts,
    /// MCP server 启用。
    McpEnable {
        /// Server 名称。
        name: String,
        /// 配置来源（user/project/local）。
        source: Option<String>,
    },
    /// 批准项目 `.mcp.json` 中的 server：写入用户级授权（允许加载并允许在沙箱外运行）。
    McpApprove {
        /// Server 名称。
        name: String,
    },
    /// MCP server 禁用。
    McpDisable {
        /// Server 名称。
        name: String,
        /// 配置来源（user/project/local）。
        source: Option<String>,
    },
    /// MCP 工具调用。
    McpCall {
        /// 工具名称。
        name: String,
        /// 输入 JSON。
        input_json: String,
    },
    /// MCP 资源读取。
    McpRead {
        /// 资源 URI。
        uri: String,
        /// 可选 MCP server 名称。
        server: Option<String>,
    },
    /// MCP Prompt 读取。
    McpPrompt {
        /// Prompt 名称。
        name: String,
        /// Prompt 参数 JSON。
        arguments_json: String,
    },
    /// Poem in Chrome MCP 二进制桥接入口。
    PoemInChromeMcp,
    /// Chrome native messaging host 二进制入口。
    ChromeNativeHost,
    /// 标准 MCP server stdio 入口。
    McpServer,
    /// 启动 GUI 模式（Tauri 桌面应用）。
    Gui,
    /// 启动 TUI 模式（终端界面）。
    Tui,
    /// Poem in Chrome 管理。
    Chrome {
        /// 可选操作。
        action: Option<String>,
    },
    /// 远程 Bridge。
    Bridge {
        /// 可选操作。
        action: Option<String>,
    },
    /// 内部 Bridge debug fault injector。
    BridgeKick {
        /// 原始参数。
        args: Vec<String>,
    },
    /// 远程环境设置。
    RemoteSetup {
        /// 可选操作。
        action: Option<String>,
    },
    /// 选择远程环境。
    RemoteEnv {
        /// 可选环境 ID。
        selected_id: Option<String>,
    },
    /// 插件列表。
    PluginList,
    /// Inspect the installed package's provenance without executing it.
    PluginProvenance {
        id: String,
    },
    /// Resolve an offline dependency catalog without installing packages.
    PluginPlan {
        catalog: String,
    },
    /// Read a local package into an offline planning candidate without installing.
    PluginPlanSource {
        source: String,
    },
    /// Read-only manifest lock and final dependency graph verification.
    PluginVerifyPlan {
        input: String,
    },
    /// Apply a verified dependency plan using prepared local package sources.
    PluginApplyPlan {
        input: String,
    },
    PluginBuildInfo,
    /// Read-only recovery diagnostics; never attempts automatic rollback.
    PluginRecoveryStatus,
    /// Read-only legacy evidence preview; does not authorize or apply repair.
    PluginRepairPreview,
    PluginRepairApply {
        review_token: String,
        confirm_keep_current: bool,
    },
    PluginRecover,
    PluginRecoverPreserveSetting,
    PluginPackage {
        source: String,
        output: Option<String>,
    },
    PluginPackageMcp {
        id: String,
        version: String,
        source: String,
        output: Option<String>,
    },
    /// Inspect a local package without executing it.
    PluginInspect {
        source: String,
    },
    /// Inspect an installed package.
    PluginDoctor {
        id: String,
    },
    /// 启用已安装插件。
    PluginEnable {
        id: String,
    },
    /// 禁用已安装插件。
    PluginDisable {
        id: String,
    },
    /// 从本地目录安装并启用插件。
    PluginMigrate,
    PluginImport {
        id: String,
    },
    PluginInstall {
        source: String,
    },
    /// 从本地目录原子更新已安装插件。
    PluginUpdate {
        id: String,
        source: String,
    },
    /// 可恢复地卸载插件。
    PluginRemove {
        id: String,
    },
    /// 本地 transcript 会话列表。
    SessionList,
    /// 恢复会话。
    SessionResume {
        /// 会话 ID。
        id: String,
    },
    /// 导入完整的校验会话 Bundle。
    SessionImport {
        /// Bundle JSON 路径。
        path: String,
    },
    /// 旧版 `/session` 远程 session 信息面板。
    RemoteSessionInfo,
    /// 压缩上下文。
    Compact {
        /// 可选自定义摘要指令。
        instructions: Option<String>,
    },
    /// 清除对话。
    Clear,
    /// 导出会话。
    Export {
        /// 可选导出路径。
        path: Option<String>,
    },
    /// 管理 extra usage。
    ExtraUsage,
    /// 模型切换。
    Model {
        /// 可选模型名称。
        name: Option<String>,
    },
    /// 主题切换。
    Theme {
        /// 可选主题名称。
        name: Option<String>,
    },
    /// Vim 模式切换。
    Vim {
        /// 可选开关值。
        toggle: Option<String>,
    },
    /// 快捷键管理。
    Keybindings,
    /// 输出风格。
    OutputStyle {
        /// 可选输出风格。
        style: Option<String>,
    },
    /// 推理力度。
    Effort {
        /// 可选推理力度级别。
        level: Option<String>,
    },
    /// 快速模式。
    Fast {
        /// 可选开关值。
        toggle: Option<String>,
    },
    /// 颜色设置。
    Color {
        /// 可选颜色名称。
        name: Option<String>,
    },
    /// 状态栏。
    Statusline {
        /// 可选 prompt 文本。
        prompt: Option<String>,
    },
    /// Hook 管理。
    Hooks,
    /// 文件跟踪。
    Files,
    /// 费用查看。
    Cost,
    /// 统计查看。
    Stats,
    /// Diff 查看。
    Diff,
    /// 分支管理。
    Branch {
        /// 可选分支名称。
        name: Option<String>,
    },
    /// 提交。
    Commit {
        /// 可选提交信息。
        message: Option<String>,
    },
    /// 提交、推送并创建 PR。
    CommitPushPr {
        /// 可选用户附加说明。
        instructions: Option<String>,
    },
    /// 代码审查。
    Review {
        /// 可选 PR 编号。
        pr: Option<String>,
    },
    /// 清理指定范围内的变更代码。
    Simplify {
        scope: Option<String>,
    },
    /// PR 评论。
    PrComments {
        /// 可选 PR 编号。
        pr: Option<String>,
    },
    /// 安全审查。
    SecurityReview {
        /// 可选 diff 基准。
        base_ref: Option<String>,
    },
    /// 添加目录到上下文。
    AddDir {
        /// 目录路径。
        path: String,
    },
    /// 上下文信息。
    Context,
    /// 复制到剪贴板。
    Copy {
        /// 内容。
        content: String,
    },
    /// 退出。
    Exit,
    /// 初始化项目。
    Init {
        /// 可选项目名称。
        name: Option<String>,
    },
    /// 初始化 verifier skills。
    InitVerifiers {
        /// 可选用户附加说明。
        instructions: Option<String>,
    },
    /// 安装 Poem Code native build。
    Install {
        /// 原始参数。
        args: Vec<String>,
    },
    /// 安装 Slack App。
    InstallSlackApp,
    /// 安装 GitHub App / GitHub Actions 向导。
    InstallGithubApp {
        /// 原始参数。
        args: Vec<String>,
    },
    /// Side question helper.
    Btw {
        /// Question text.
        question: String,
    },
    /// Guest passes UI.
    Passes,
    /// Rate-limit recovery options UI.
    RateLimitOptions,
    /// 计划模式。
    Plan {
        /// 可选开关值。
        toggle: Option<String>,
    },
    /// 执行版本化 Typed Plan JSON。
    PlanExecute {
        /// Workspace 内的 JSON 文件路径。
        path: String,
        /// 可选会话 ID，用于复用会话级 Agent 控制面。
        session_id: Option<String>,
    },
    /// 从 canonical session checkpoint 恢复 Typed Plan。
    PlanResume {
        /// 保存 checkpoint 的会话 ID。
        session_id: String,
    },
    /// 重命名会话。
    Rename {
        /// 新名称。
        name: String,
    },
    /// 查看 release notes。
    ReleaseNotes,
    /// 刷新插件。
    ReloadPlugins,
    /// 恢复会话。
    Resume {
        /// 会话 ID。
        id: String,
    },
    /// 回退对话。
    Rewind {
        /// 可选回退步数。
        steps: Option<u32>,
    },
    /// 分享会话。
    Share {
        /// 可选会话 ID。
        session_id: Option<String>,
    },
    /// 会话摘要。
    Summary,
    /// 升级 CLI。
    Upgrade,
    /// 语音模式。
    Voice {
        /// 可选开关值。
        toggle: Option<String>,
    },
    /// 代理列表。
    AgentsList,
    /// 多 Agent 团队状态。
    AgentsTeam,
    /// 代理信息。
    AgentInfo {
        /// 代理 ID。
        agent_id: String,
    },
    /// 伙伴模式。
    Buddy {
        /// 可选操作。
        action: Option<String>,
    },
    /// 桌面应用。
    Desktop {
        /// 可选操作。
        action: Option<String>,
    },
    /// 反馈。
    Feedback {
        /// 可选操作。
        action: Option<String>,
    },
    /// 堆转储。
    Heapdump,
    /// IDE 集成。
    Ide {
        /// 可选操作。
        action: Option<String>,
    },
    /// Issue 列表。
    IssueList,
    /// Issue 创建。
    IssueCreate {
        /// Issue 标题。
        title: String,
    },
    /// 移动应用。
    Mobile {
        /// 可选操作。
        action: Option<String>,
    },
    /// 隐私设置。
    PrivacySettings {
        /// 可选操作。
        action: Option<String>,
    },
    /// 沙箱模式。
    SandboxToggle {
        /// 可选开关值。
        toggle: Option<String>,
    },
    /// 贴纸。
    Stickers {
        /// 可选操作。
        action: Option<String>,
    },
    /// 标签列表。
    TagList,
    /// 标签创建。
    TagCreate {
        /// 标签名称。
        name: String,
    },
    /// 传送模式。
    Teleport {
        /// 可选操作。
        action: Option<String>,
    },
    /// 终端 Shift+Enter 设置。
    TerminalSetup {
        /// 旧 camelCase alias。
        alias: Option<String>,
    },
    /// 远程 ultrareview。
    Ultrareview {
        /// 可选 PR 号；为空时按当前分支模式规划。
        args: Option<String>,
    },
}

impl CliCommand {
    /// Stable diagnostic label; never formats command arguments or user text.
    pub fn log_name(&self) -> &'static str {
        match self {
            Self::Help => "help",
            Self::Goal { .. } => "goal",
            Self::Version => "version",
            Self::Query { .. } => "query",
            Self::Interactive => "interactive",
            Self::Doctor => "doctor",
            Self::DoctorAssist { .. } => "doctor_assist",
            Self::DebugAssist { .. } => "debug_assist",
            Self::StuckAssist { .. } => "stuck_assist",
            Self::Login { .. } => "login",
            Self::Logout => "logout",
            Self::AuthStatus => "auth_status",
            Self::Status => "status",
            Self::Permissions => "permissions",
            Self::Usage => "usage",
            Self::UsageExplain => "usage_explain",
            Self::Insights { .. } => "insights",
            Self::MemoryList => "memory_list",
            Self::MemoryValidate { .. } => "memory_validate",
            Self::MemoryPut { .. } => "memory_put",
            Self::MemoryDelete { .. } => "memory_delete",
            Self::MemoryExtract { .. } => "memory_extract",
            Self::MemoryEvents { .. } => "memory_events",
            Self::MemoryReindex => "memory_reindex",
            Self::MemoryVectorSync => "memory_vector_sync",
            Self::MemoryRecall { .. } => "memory_recall",
            Self::MemorySearch { .. } => "memory_search",
            Self::MemoryTree { .. } => "memory_tree",
            Self::MemoryCube { .. } => "memory_cube",
            Self::MemoryGraph { .. } => "memory_graph",
            Self::SkillsList => "skills_list",
            Self::SkillsValidate { .. } => "skills_validate",
            Self::TasksList => "tasks_list",
            Self::TasksCreate { .. } => "tasks_create",
            Self::TasksStop { .. } => "tasks_stop",
            Self::Advisor { .. } => "advisor",
            Self::Brief => "brief",
            Self::ConfigList => "config_list",
            Self::ConfigSchema { .. } => "config_schema",
            Self::ConfigValidate => "config_validate",
            Self::ConfigAssist { .. } => "config_assist",
            Self::ConfigGet { .. } => "config_get",
            Self::ConfigSet { .. } => "config_set",
            Self::ConfigReset { .. } => "config_reset",
            Self::McpList => "mcp_list",
            Self::McpTools => "mcp_tools",
            Self::McpResources => "mcp_resources",
            Self::McpPrompts => "mcp_prompts",
            Self::McpEnable { .. } => "mcp_enable",
            Self::McpApprove { .. } => "mcp_approve",
            Self::McpDisable { .. } => "mcp_disable",
            Self::McpCall { .. } => "mcp_call",
            Self::McpRead { .. } => "mcp_read",
            Self::McpPrompt { .. } => "mcp_prompt",
            Self::PoemInChromeMcp => "poem_in_chrome_mcp",
            Self::ChromeNativeHost => "chrome_native_host",
            Self::McpServer => "mcp_server",
            Self::Gui => "gui",
            Self::Tui => "tui",
            Self::Chrome { .. } => "chrome",
            Self::Bridge { .. } => "bridge",
            Self::BridgeKick { .. } => "bridge_kick",
            Self::RemoteSetup { .. } => "remote_setup",
            Self::RemoteEnv { .. } => "remote_env",
            Self::PluginList => "plugin_list",
            Self::PluginProvenance { .. } => "plugin_provenance",
            Self::PluginPlan { .. } => "plugin_plan",
            Self::PluginPlanSource { .. } => "plugin_plan_source",
            Self::PluginVerifyPlan { .. } => "plugin_verify_plan",
            Self::PluginApplyPlan { .. } => "plugin_apply_plan",
            Self::PluginBuildInfo => "plugin_build_info",
            Self::PluginRecoveryStatus => "plugin_recovery_status",
            Self::PluginRepairPreview => "plugin_repair_preview",
            Self::PluginRepairApply { .. } => "plugin_repair_apply",
            Self::PluginRecover => "plugin_recover",
            Self::PluginRecoverPreserveSetting => "plugin_recover_preserve_setting",
            Self::PluginPackage { .. } => "plugin_package",
            Self::PluginPackageMcp { .. } => "plugin_package_mcp",
            Self::PluginInspect { .. } => "plugin_inspect",
            Self::PluginDoctor { .. } => "plugin_doctor",
            Self::PluginEnable { .. } => "plugin_enable",
            Self::PluginDisable { .. } => "plugin_disable",
            Self::PluginMigrate => "plugin_migrate",
            Self::PluginImport { .. } => "plugin_import",
            Self::PluginInstall { .. } => "plugin_install",
            Self::PluginUpdate { .. } => "plugin_update",
            Self::PluginRemove { .. } => "plugin_remove",
            Self::SessionList => "session_list",
            Self::SessionResume { .. } => "session_resume",
            Self::SessionImport { .. } => "session_import",
            Self::RemoteSessionInfo => "remote_session_info",
            Self::Compact { .. } => "compact",
            Self::Clear => "clear",
            Self::Export { .. } => "export",
            Self::ExtraUsage => "extra_usage",
            Self::Model { .. } => "model",
            Self::Theme { .. } => "theme",
            Self::Vim { .. } => "vim",
            Self::Keybindings => "keybindings",
            Self::OutputStyle { .. } => "output_style",
            Self::Effort { .. } => "effort",
            Self::Fast { .. } => "fast",
            Self::Color { .. } => "color",
            Self::Statusline { .. } => "statusline",
            Self::Hooks => "hooks",
            Self::Files => "files",
            Self::Cost => "cost",
            Self::Stats => "stats",
            Self::Diff => "diff",
            Self::Branch { .. } => "branch",
            Self::Commit { .. } => "commit",
            Self::CommitPushPr { .. } => "commit_push_pr",
            Self::Review { .. } => "review",
            Self::Simplify { .. } => "simplify",
            Self::PrComments { .. } => "pr_comments",
            Self::SecurityReview { .. } => "security_review",
            Self::AddDir { .. } => "add_dir",
            Self::Context => "context",
            Self::Copy { .. } => "copy",
            Self::Exit => "exit",
            Self::Init { .. } => "init",
            Self::InitVerifiers { .. } => "init_verifiers",
            Self::Install { .. } => "install",
            Self::InstallSlackApp => "install_slack_app",
            Self::InstallGithubApp { .. } => "install_github_app",
            Self::Btw { .. } => "btw",
            Self::Passes => "passes",
            Self::RateLimitOptions => "rate_limit_options",
            Self::Plan { .. } => "plan",
            Self::PlanExecute { .. } => "plan_execute",
            Self::PlanResume { .. } => "plan_resume",
            Self::Rename { .. } => "rename",
            Self::ReleaseNotes => "release_notes",
            Self::ReloadPlugins => "reload_plugins",
            Self::Resume { .. } => "resume",
            Self::Rewind { .. } => "rewind",
            Self::Share { .. } => "share",
            Self::Summary => "summary",
            Self::Upgrade => "upgrade",
            Self::Voice { .. } => "voice",
            Self::AgentsList => "agents_list",
            Self::AgentsTeam => "agents_team",
            Self::AgentInfo { .. } => "agent_info",
            Self::Buddy { .. } => "buddy",
            Self::Desktop { .. } => "desktop",
            Self::Feedback { .. } => "feedback",
            Self::Heapdump => "heapdump",
            Self::Ide { .. } => "ide",
            Self::IssueList => "issue_list",
            Self::IssueCreate { .. } => "issue_create",
            Self::Mobile { .. } => "mobile",
            Self::PrivacySettings { .. } => "privacy_settings",
            Self::SandboxToggle { .. } => "sandbox_toggle",
            Self::Stickers { .. } => "stickers",
            Self::TagList => "tag_list",
            Self::TagCreate { .. } => "tag_create",
            Self::Teleport { .. } => "teleport",
            Self::TerminalSetup { .. } => "terminal_setup",
            Self::Ultrareview { .. } => "ultrareview",
        }
    }
}

/// 当前进程内的 skill_listing 去重状态。
///
/// 对齐 TS `sentSkillNames` / `suppressNext` 的 process-local 行为，并按 Agent 隔离。
/// main thread 使用空 key；进程内子 Agent 使用 worker/Agent 名称，外部 Agent 使用
/// `POEM_CODE_AGENT_ID`。
#[derive(Debug, Clone, Default)]
pub struct SkillListingRuntimeState {
    pub sent_by_agent: BTreeMap<String, BTreeSet<String>>,
    pub suppress_next_by_agent: BTreeSet<String>,
}

pub(crate) fn skill_listing_agent_key(context: &CliContext) -> String {
    context
        .agent_worker_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(ToString::to_string)
        .or_else(|| {
            std::env::var("POEM_CODE_AGENT_ID")
                .ok()
                .map(|id| id.trim().to_string())
                .filter(|id| !id.is_empty())
        })
        .unwrap_or_default()
}

/// 当前进程内按 session 保存的 MCP instructions 公告状态。
#[derive(Debug, Clone, Default)]
pub struct McpInstructionsRuntimeState {
    pub announced_by_session: BTreeMap<String, BTreeSet<String>>,
}

/// 当前进程内系统提示词分段缓存。
///
/// 缓存以章节 identity 和完整内容 fingerprint 为键。章节内容变化时只失效自身，
/// 其余章节保持稳定，避免动态 Skill/MCP/环境信息破坏整段 system prompt 的缓存边界。
#[derive(Debug, Clone, Default)]
pub struct SystemPromptSectionCacheState {
    pub rendered_by_section: BTreeMap<String, SystemPromptSectionCacheEntry>,
    pub hits: u64,
    pub misses: u64,
}

#[derive(Debug, Clone)]
pub struct SystemPromptSectionCacheEntry {
    pub fingerprint: u64,
    pub rendered: String,
}

/// CLI 上下文。
///
/// 上下文保存可注入状态，测试中不访问真实用户目录。
#[derive(Clone)]
pub struct CliContext {
    /// 真实运行配置。
    pub runtime_config: ResolvedConfig,
    /// 构造该运行配置时使用的 CLI/宿主覆盖。权限 resolver 在热重载时必须
    /// 复用同一覆盖，否则 `--allowed-tools`、`--settings` 等规则会在首次
    /// 配置刷新后丢失。
    pub runtime_config_overrides: ConfigOverrides,
    /// 配置键值。
    pub config: BTreeMap<String, String>,
    /// MCP 名称。
    pub mcp_servers: Vec<String>,
    /// MCP 注册表。
    pub mcp_registry: McpRegistry,
    /// 真实 MCP server manager。
    ///
    /// 该字段只在运行时已经建立真实 MCP server 生命周期时注入；快照上下文保持为空，
    /// 避免测试和离线命令伪造连接状态。
    pub mcp_server_manager: Option<Arc<Mutex<McpServerManager>>>,
    /// 插件名称。
    pub plugins: Vec<String>,
    /// 会话 ID。
    pub sessions: Vec<String>,
    /// 是否取消。
    pub cancelled: bool,
    /// 超时时间。
    pub timeout: Duration,
    /// 是否允许写操作。
    pub allow_write: bool,
    /// Native command scope; never populated from model input or settings JSON.
    pub configuration_assistance_tools: bool,
    /// Observed application commits, populated only by the native settings tool.
    pub configuration_assistance_commits: Option<Arc<Mutex<Vec<serde_json::Value>>>>,
    /// 是否为交互式运行。
    pub interactive: bool,
    /// 旧版顶层 `--ide` flag 是否请求启动时自动连接 IDE。
    pub auto_connect_ide_flag: bool,
    /// 旧版顶层 `--agent-teams` flag 是否启用 Agent teams。
    pub agent_teams_flag: bool,
    /// 当前工作区根目录。
    pub workspace_root: PathBuf,
    /// 当前会话追加的工作目录。
    ///
    /// 对齐旧版权限更新 `addDirectories(destination: "session")`，只在当前进程内生效，
    /// 不写回 `.poemrc.json`。
    pub additional_working_dirs: Vec<String>,
    /// 当前会话追加的只读目录。
    ///
    /// 对齐旧版 `Read(<dir>/**)` session 规则，只扩大 Read/Grep/Glob 的读取边界，
    /// 不扩大 Write/Edit 的可写边界。
    pub additional_read_dirs: Vec<String>,
    /// 当前 CLI/TUI 会话共享的 Read/Write/Edit 文件读取状态。
    ///
    /// 对齐旧版 TS `ToolUseContext.readFileState`：工具在某一轮读取文件后，下一轮用户输入
    /// 开始前仍能检测该文件是否被外部修改，并生成 changed-files attachments。
    pub tool_read_file_state: ToolReadFileState,
    /// 当前 CLI/TUI 会话共享的计划 slug 缓存。
    ///
    /// 对齐 TS `getPlanSlugCache()`：同一 session 的 plan 文件名在进程内保持稳定。
    pub plan_slug_cache: Arc<Mutex<PlanSlugCache>>,
    /// 当前进程内 skill_listing 注入去重状态。
    pub skill_listing_state: Arc<Mutex<SkillListingRuntimeState>>,
    /// MCP initialize instructions 的会话级增量去重状态。
    pub mcp_instructions_state: Arc<Mutex<McpInstructionsRuntimeState>>,
    /// 默认系统提示词章节的跨查询缓存。
    pub system_prompt_section_cache: Arc<Mutex<SystemPromptSectionCacheState>>,
    /// 当前 CLI/TUI 上下文跨查询共享的持久 MCP 连接控制器。
    /// Read-only UI projection: no MCP startup or remote skill resource reads.
    pub mcp_inspection_only: bool,
    pub mcp_runtime: Arc<Mutex<crate::mcp_runtime_controller::McpRuntimeController>>,
    /// Session-approved MCP channel entries from `--channels`.
    pub channel_entries: Vec<poem_mcp::ChannelEntry>,
    /// Development channel entries awaiting explicit interactive confirmation.
    pub pending_development_channel_entries: Vec<poem_mcp::ChannelEntry>,
    /// Bounded MCP-notification bridge shared by transports and frontends.
    pub channel_runtime: Arc<poem_mcp::ChannelRuntime>,
    /// CLI/TUI/GUI 共享的真实 LSP server 生命周期管理器。
    pub lsp_server_manager: Arc<poem_lsp::LspServerManager>,
    /// 远程 session/teleport 循环使用的跨线程取消令牌。
    pub remote_cancellation: poem_remote::RemoteCancellationToken,
    /// 当前交互前端提供的 AskUserQuestion 运行时。
    ///
    /// CLI 默认使用工具自身的 stdio 实现；TUI/GUI 在启动查询前注入各自的真实 UI
    /// bridge，使同一套工具注册逻辑无需感知前端类型。
    pub ask_user_question_runtime:
        Option<Arc<dyn poem_tools::additional_tools::AskUserQuestionRuntime>>,
    /// Frontend bridge for MCP server-to-client elicitation during tool calls.
    ///
    /// Interactive frontends inject a real responder for each query. Non-interactive CLI and
    /// GUI 上下文将其留空，因此不会宣称支持尚未实现的引导能力。
    pub mcp_elicitation_runtime: Option<poem_mcp::SharedMcpElicitationRuntime>,
    /// 当前交互前端提供的普通工具权限 resolver；子 Agent 会继承并标记 worker 来源。
    pub permission_resolver: Option<Arc<dyn poem_core::PermissionResolver>>,
    /// 当前交互前端提供的网络 Sandbox resolver；子 Agent 会继承并标记 worker 来源。
    pub sandbox_permission_resolver: Option<Arc<dyn poem_core::SandboxPermissionResolver>>,
    /// 当前会话已批准的沙箱文件系统路径；主 Agent 与所有子 Agent 共享。
    pub sandbox_approved_paths: Arc<RwLock<Vec<PathBuf>>>,
    pub sandbox_approved_read_paths: Arc<RwLock<Vec<PathBuf>>>,
    /// 当前上下文所属子 Agent 名称；主线程为空，用于权限 UI 标记 worker 来源。
    pub agent_worker_name: Option<String>,
    /// Host-owned delivery state for this child's current query only.
    pub agent_round_mailbox: Option<Arc<crate::agent_runtime::AgentRoundMailbox>>,
    /// Native child-only effort override; never persisted as a global setting.
    pub agent_effort_override: Option<poem_skills::SkillEffort>,
    /// Per-launch turn limit inherited from the selected agent definition.
    pub agent_max_turns: Option<u32>,
    /// Native launch state; not inferred from agent names, text or settings.
    pub agent_is_fork: bool,
    pub agent_is_background: bool,
    pub expected_plugin_command: Option<crate::plugin_command_binding::PluginCommandBinding>,
    pub require_plugin_command_binding: bool,
    /// GUI 子 Agent 事件桥；由前端查询入口注入，并随子 Agent 上下文继承。
    pub agent_event_callback: Option<Arc<dyn Fn(&str, &poem_protocol::QueryEvent) + Send + Sync>>,
    /// 当前会话是否处于旧版 `/brief` brief-only 模式。
    pub is_brief_only: bool,
    /// 对齐旧版 bootstrap `userMsgOptIn`，控制 Brief/SendUserMessage 工具是否进入可用工具集。
    pub user_msg_opt_in: bool,
    /// 当前账号是否允许开启 brief-only 模式；关闭始终允许。
    pub brief_entitled: bool,
    /// Kairos 激活时旧版不注入额外 brief system reminder。
    pub kairos_active: bool,
    /// 最近一次 `/brief` 切换要注入下一轮上下文的 system reminder。
    pub brief_meta_messages: Vec<String>,
    /// Review command results awaiting delivery to the owning conversation, shared by context clones.
    pub pending_review_handoffs: Arc<
        Mutex<
            std::collections::HashMap<poem_protocol::SessionId, Vec<crate::review::ReviewHandoff>>,
        >,
    >,
    /// 当前上下文的不可提升能力边界。
    ///
    /// 仅子 Agent 设置该字段；`None` 表示主会话完整工具池。能力限制会在真实
    /// ToolRegistry 构造完成后执行，而不是只写入系统提示词。
    pub capability_policy: Option<AgentCapabilityPolicy>,
    /// 会话级 Agent orchestrator / TaskManager 复用表（SendMessage + 后台子代理）。
    pub session_agent_state: SessionAgentStateRegistry,
    /// 会话级 VerifyPlanExecution 共享状态注册表。
    ///
    /// 对齐 TS `AppStateStore.pendingPlanVerification`：每个 session 持有自己的
    /// `PendingPlanVerificationState`。runtime.rs 工具注册时把注册条目传给
    /// `SharedPendingPlanVerificationRuntime`，plan mode 退出路径通过同一个
    /// `Arc<Mutex<...>>` 把计划正文写回，使工具能返回真实状态而不是伪造。
    pub session_pending_plan_runtimes: Arc<
        Mutex<
            std::collections::HashMap<
                poem_protocol::SessionId,
                std::sync::Arc<
                    std::sync::Mutex<
                        Option<poem_tools::additional_tools::PendingPlanVerificationState>,
                    >,
                >,
            >,
        >,
    >,
}

/// 子 Agent 实际可使用的能力边界。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AgentCapabilityPolicy {
    /// `Some` 时只允许这些工具；`None` 保留父工具池。
    pub allowed_tools: Option<Vec<String>>,
    /// 无论 allowlist 如何都必须移除的工具。
    pub disallowed_tools: Vec<String>,
    /// 显式注入的 Skill allowlist；Agent frontmatter `skills` 是预加载语义，
    /// 不能自动映射到此字段。
    pub allowed_skills: Option<Vec<String>>,
    /// 显式 MCP allowlist；`requiredMcpServers` 是可用性前置条件，不能自动
    /// 映射到此字段。
    pub allowed_mcp_servers: Option<Vec<String>>,
}

impl CliContext {
    /// 创建快照上下文。
    ///
    /// 返回值用于 golden 和单元测试，不读取磁盘。
    pub fn snapshot() -> Self {
        let mut config = BTreeMap::new();
        config.insert("language".to_string(), "zh".to_string());
        config.insert("model".to_string(), "poem-mock".to_string());
        let runtime_config = ResolvedConfig::default();
        // 快照上下文由 status/doctor 和 capability-registry 测试使用，这些测试构建
        // 真实的 PathGuard/WorkspaceContext 实例。相对的 `.` 在构造时被标准化为空
        // 现有目录。当调用者在创建快照之前删除其进程 cwd 时，
        // 清单目录是不变的回退。
        let workspace_root = std::env::current_dir()
            .ok()
            .filter(|path| path.is_dir())
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")));
        Self {
            runtime_config,
            runtime_config_overrides: ConfigOverrides::default(),
            config,
            mcp_servers: vec!["filesystem".to_string(), "memory".to_string()],
            plugins: vec!["core-tools".to_string()],
            sessions: vec!["session-001".to_string()],
            cancelled: false,
            // 测试构建下放宽：并行跑上千条测试时，SQLite 建库/迁移偶尔超过 2 秒，
            // 会让内存数据库调用在 `recv_timeout` 上误报超时。生产默认值不变。
            timeout: if cfg!(test) {
                Duration::from_secs(30)
            } else {
                Duration::from_secs(2)
            },
            allow_write: true,
            configuration_assistance_tools: false,
            configuration_assistance_commits: None,
            interactive: false,
            auto_connect_ide_flag: false,
            agent_teams_flag: false,
            workspace_root,
            additional_working_dirs: Vec::new(),
            additional_read_dirs: Vec::new(),
            tool_read_file_state: ToolReadFileState::new(),
            plan_slug_cache: Arc::new(Mutex::new(PlanSlugCache::new())),
            skill_listing_state: Arc::new(Mutex::new(SkillListingRuntimeState::default())),
            mcp_instructions_state: Arc::new(Mutex::new(McpInstructionsRuntimeState::default())),
            system_prompt_section_cache: Arc::new(Mutex::new(
                SystemPromptSectionCacheState::default(),
            )),
            mcp_inspection_only: false,
            mcp_runtime: Arc::new(Mutex::new(
                crate::mcp_runtime_controller::McpRuntimeController::new(),
            )),
            channel_entries: Vec::new(),
            pending_development_channel_entries: Vec::new(),
            channel_runtime: Arc::new(poem_mcp::ChannelRuntime::default()),
            lsp_server_manager: Arc::new(poem_lsp::LspServerManager::new()),
            remote_cancellation: poem_remote::RemoteCancellationToken::new(),
            ask_user_question_runtime: None,
            mcp_elicitation_runtime: None,
            permission_resolver: None,
            sandbox_permission_resolver: None,
            sandbox_approved_paths: Arc::new(RwLock::new(Vec::new())),
            sandbox_approved_read_paths: Arc::new(RwLock::new(Vec::new())),
            agent_worker_name: None,
            agent_round_mailbox: None,
            agent_effort_override: None,
            agent_max_turns: None,
            agent_is_fork: false,
            agent_is_background: false,
            expected_plugin_command: None,
            require_plugin_command_binding: false,
            agent_event_callback: None,
            is_brief_only: false,
            user_msg_opt_in: false,
            brief_entitled: true,
            kairos_active: false,
            brief_meta_messages: Vec::new(),
            pending_review_handoffs: Arc::new(Mutex::new(std::collections::HashMap::new())),
            capability_policy: None,
            mcp_registry: mcp::snapshot_registry(),
            mcp_server_manager: None,
            session_agent_state: SessionAgentStateRegistry::default(),
            session_pending_plan_runtimes: Arc::new(Mutex::new(std::collections::HashMap::new())),
        }
    }

    /// 使用真实运行配置创建 CLI 上下文。
    ///
    /// `runtime_config` 是已经完成合并和脱敏边界校验的配置快照。
    /// 返回值会把关键配置同步到旧命令渲染使用的键值表中。
    /// MCP 守卫与 registry 路径相同，会经 `model_api_network_guard` 检查受管策略文件，
    /// 因此本函数可能读取策略文件；不访问网络，也不启动真实终端。
    pub fn from_runtime_config(mut runtime_config: ResolvedConfig) -> Self {
        poem_config::internal_memory::apply(&mut runtime_config.project);
        let mut context = Self::snapshot();
        crate::startup_language::apply_resolved_language(&runtime_config);
        context.config.insert(
            "language".to_string(),
            runtime_config.project.language.clone(),
        );
        context.config.insert(
            "model".to_string(),
            runtime_config
                .project
                .api
                .model
                .clone()
                .unwrap_or_else(|| "poem-default".to_string()),
        );
        context
            .config
            .insert("provider".to_string(), runtime_config.provider.clone());
        context.config.insert(
            "permissionMode".to_string(),
            runtime_config.permission_mode.clone(),
        );
        // 使用配置文件中的超时时间，而不是默认的 2 秒
        context.timeout =
            Duration::from_millis(runtime_config.project.api.timeout_ms.unwrap_or(300000));
        context.kairos_active = runtime_config.project.assistant.unwrap_or(false);
        context.is_brief_only = runtime_config.project.default_view.as_deref() == Some("chat")
            && context.brief_entitled;
        context.runtime_config = runtime_config;
        // 与 registry 路径相同：守卫由完整上下文经 model_api_network_guard 构造。
        let guard = crate::runtime::model_api_network_guard(&context);
        let manager = mcp_server_manager_from_runtime_config(&context.runtime_config, &guard);
        context.mcp_server_manager = manager.map(|manager| Arc::new(Mutex::new(manager)));
        context
    }

    /// 保存构造运行配置时的 CLI/宿主覆盖，供权限和沙箱热重载复用。
    pub fn with_runtime_config_overrides(mut self, overrides: ConfigOverrides) -> Self {
        self.runtime_config_overrides = overrides;
        self
    }

    /// 设置工作区根目录。
    ///
    /// `workspace_root` 是 CLI 启动时的当前目录；返回值是更新后的上下文。
    /// 该函数只保存路径，不创建目录，也不读取文件。
    pub fn with_workspace_root(mut self, workspace_root: impl Into<PathBuf>) -> Self {
        let workspace_root = workspace_root.into();
        self.workspace_root = workspace_root.clone();
        self.runtime_config.workspace_root = Some(workspace_root);
        self
    }

    /// 设置旧版顶层 `--ide` 自动连接请求。
    ///
    /// `enabled` 来自 CLI 入口解析；仅影响交互式启动期 IDE 自动连接 gate。
    pub fn with_auto_connect_ide_flag(mut self, enabled: bool) -> Self {
        self.auto_connect_ide_flag = enabled;
        self
    }

    /// 设置旧版顶层 `--agent-teams` Agent teams 请求。
    ///
    /// `enabled` 来自 CLI 入口解析；对齐 TS `process.argv.includes("--agent-teams")`。
    pub fn with_agent_teams_flag(mut self, enabled: bool) -> Self {
        self.agent_teams_flag = enabled;
        self
    }

    /// 注入真实 MCP server manager。
    ///
    /// `manager` 应由 MCP 初始化层创建并连接；本函数只把生命周期句柄挂到上下文，
    /// 供 TUI 等运行时组件按真实连接状态选择能力。
    pub fn with_mcp_server_manager(mut self, manager: Arc<Mutex<McpServerManager>>) -> Self {
        self.mcp_server_manager = Some(manager);
        self
    }

    /// 设置 `/brief` 授权状态。
    pub fn with_brief_entitled(mut self, enabled: bool) -> Self {
        self.brief_entitled = enabled;
        self
    }

    /// 设置 Kairos 激活状态。
    pub fn with_kairos_active(mut self, enabled: bool) -> Self {
        self.kairos_active = enabled;
        self
    }
}

fn mcp_server_manager_from_runtime_config(
    runtime_config: &ResolvedConfig,
    network_guard: &poem_sandbox::NetworkGuard,
) -> Option<McpServerManager> {
    let mut manager = McpServerManager::new();
    for (name, config) in &runtime_config.project.mcp_servers {
        if config.disabled {
            continue;
        }
        let Some(server_config) =
            mcp_server_config_from_runtime_config(name, config, network_guard)
        else {
            continue;
        };
        let _ = manager.add_server(server_config);
    }
    (!manager.is_empty()).then_some(manager)
}

fn mcp_server_config_from_runtime_config(
    name: &str,
    config: &poem_config::McpServerConfig,
    network_guard: &poem_sandbox::NetworkGuard,
) -> Option<McpServerConfig> {
    let transport = config.transport.as_deref().unwrap_or("stdio");
    let mut server = match transport {
        "stdio" => {
            let command = config.command.as_deref()?.trim();
            if command.is_empty() {
                return None;
            }
            McpServerConfig::stdio(name, command)
        }
        "sse" | "sse-ide" => {
            let url = config.url.as_deref()?.trim();
            if url.is_empty() {
                return None;
            }
            McpServerConfig::sse(name, url)
        }
        "http" | "streamable_http" => {
            let url = config.url.as_deref()?.trim();
            if url.is_empty() {
                return None;
            }
            McpServerConfig::streamable_http(name, url)
        }
        _ => return None,
    };
    server.args = config.args.clone();
    server.env = config
        .env
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    // 与 registry 路径一致：headers 与 authToken 转换共用同一函数；守卫由调用方传入。
    // 启动期只读取已保存且未过期的 OAuth 令牌，绝不触发网络刷新。
    let oauth_token = startup_saved_oauth_token(name, config);
    server = server
        .with_headers(crate::runtime::configured_mcp_request_headers(
            config,
            oauth_token,
        ))
        .with_network_guard(network_guard.clone());
    Some(server)
}

fn startup_saved_oauth_token(name: &str, config: &poem_config::McpServerConfig) -> Option<String> {
    let auth_config = crate::runtime::configured_mcp_auth_server(config)?;
    let token =
        crate::mcp_oauth_broker::saved_unexpired_access_token_for_server(name, &auth_config);
    if token.is_none() {
        tracing::debug!(server = name, "{}", t("cli.log.noSavedMcpOauthToken"));
    }
    token
}

#[cfg(test)]
mod mcp_startup_config_tests {
    use super::*;

    #[test]
    fn startup_mcp_config_carries_headers_auth_token_and_network_guard() {
        let mut config = poem_config::McpServerConfig {
            transport: Some("http".to_string()),
            url: Some("https://mcp.example/mcp".to_string()),
            auth_token: Some("token-123".to_string()),
            ..Default::default()
        };
        config
            .headers
            .insert("X-Tenant".to_string(), "poem".to_string());
        let guard = poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll);

        let server = mcp_server_config_from_runtime_config("linear", &config, &guard).unwrap();

        assert_eq!(
            server.headers.get("X-Tenant").map(String::as_str),
            Some("poem")
        );
        // authToken 转换与 registry 路径一致：Bearer 前缀。
        assert_eq!(
            server.headers.get("Authorization").map(String::as_str),
            Some("Bearer token-123")
        );
        assert!(server.network_guard.is_some());
    }

    #[test]
    fn startup_mcp_config_without_saved_oauth_token_has_no_authorization() {
        // 测试环境下 keychain 中不存在该 server 的 bundle：不得注入 Authorization，也不得刷新。
        let config = poem_config::McpServerConfig {
            transport: Some("http".to_string()),
            url: Some("https://mcp.example/no-saved-token".to_string()),
            ..Default::default()
        };
        let guard = poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll);

        let server =
            mcp_server_config_from_runtime_config("no-saved-token", &config, &guard).unwrap();

        assert!(!server.headers.contains_key("Authorization"));
    }

    #[test]
    fn startup_mcp_manager_receives_configured_headers() {
        let mut runtime_config = ResolvedConfig::default();
        let mut entry = poem_config::McpServerConfig {
            transport: Some("sse".to_string()),
            url: Some("https://mcp.example/sse".to_string()),
            ..Default::default()
        };
        entry
            .headers
            .insert("X-Agent".to_string(), "reviewer".to_string());
        runtime_config
            .project
            .mcp_servers
            .insert("docs".to_string(), entry);

        let context = CliContext::from_runtime_config(runtime_config);
        let manager = context
            .mcp_server_manager
            .as_ref()
            .expect("manager from mcpServers")
            .lock()
            .unwrap();
        let server = manager.get_server("docs").unwrap();

        assert_eq!(
            server.config.headers.get("X-Agent").map(String::as_str),
            Some("reviewer")
        );
        assert!(server.config.network_guard.is_some());
    }
}

/// CLI 命令执行时可注入的真实 runtime 依赖。
///
/// 默认入口不注入这些依赖，从而保持当前迁移阶段的 fail-closed 行为；测试和
/// 产品上层可以逐步接入真实 runtime，而不改变 deterministic command planning。
#[derive(Default)]
pub struct CliRuntimeOptions<'a> {
    /// `/ultrareview` 的 product teleport runtime。
    pub ultrareview_teleport_runtime: Option<&'a dyn ultrareview::UltrareviewTeleportRuntimeLikeTs>,
    /// `/ultrareview` 成功启动后写入 remote_agent lifecycle 的任务管理器。
    pub ultrareview_task_manager: Option<&'a mut TaskManager>,
    /// `/ultrareview` 成功启动后初始化 remote-agent output 文件的 store。
    pub ultrareview_output_store: Option<&'a TaskOutputDiskStore>,
    /// `/ultrareview` 成功启动后持久化 remote-agent sidecar metadata 的 store。
    pub ultrareview_metadata_store: Option<&'a RemoteAgentMetadataStore>,
    /// 注入的 spawnedAt 时间戳；未注入时使用当前 Unix 毫秒。
    pub spawned_at_ms: Option<u64>,
    /// 远程 session URL 环境来源，对应 TS `process.env.SESSION_INGRESS_URL`。
    pub session_ingress_url: Option<&'a str>,
    /// `/ultrareview` 注册 remote-agent task 后可选注入的真实 session runtime。
    pub ultrareview_session_runtime: Option<&'a mut dyn teleport::TeleportSessionRuntime>,
    /// `teleport` 命令显式注入的真实远程 session runtime。
    pub teleport_session_runtime: Option<&'a mut dyn teleport::TeleportSessionRuntime>,
    /// `install-slack-app` 的 URL opener；未注入时使用系统默认浏览器。
    pub slack_app_url_opener: Option<&'a dyn install_slack_app::SlackAppUrlOpener>,
}

/// CLI 输出。
///
/// 输出分离 stdout、stderr 和退出码，便于 1:1 快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliOutput {
    /// 标准输出。
    pub stdout: String,
    /// 标准错误。
    pub stderr: String,
    /// 退出码。
    pub code: i32,
}

impl CliOutput {
    /// 创建成功输出。
    ///
    /// `stdout` 是展示文本。
    pub fn ok(stdout: impl Into<String>) -> Self {
        Self {
            stdout: stdout.into(),
            stderr: String::new(),
            code: 0,
        }
    }
}

/// 执行 CLI 命令。
///
/// `command` 是命令；`context` 是可变运行上下文。
pub fn run_cli(command: CliCommand, context: &mut CliContext) -> Result<CliOutput, CliError> {
    let fn_start = Instant::now();
    let logger = crate::debug::global_debug_logger();
    logger.log_fn_enter("run_cli");

    let result = run_cli_with_runtime_options(command, context, CliRuntimeOptions::default());

    logger.log_fn_exit("run_cli", fn_start.elapsed().as_micros() as u64);
    result
}

/// 使用可注入 runtime 依赖执行 CLI 命令。
///
/// 未注入依赖时行为与 `run_cli` 完全一致。
pub fn run_cli_with_runtime_options(
    command: CliCommand,
    context: &mut CliContext,
    mut runtime_options: CliRuntimeOptions<'_>,
) -> Result<CliOutput, CliError> {
    let fn_start = Instant::now();
    let logger = crate::debug::global_debug_logger();
    logger.log_fn_enter("run_cli_with_runtime_options");

    if context.cancelled {
        logger.log_fn_exit(
            "run_cli_with_runtime_options",
            fn_start.elapsed().as_micros() as u64,
        );
        return Err(CliError::Cancelled);
    }
    // Recovery management must reach its own policy checks. In particular the
    // default rollback must not preempt explicit preserve-current-setting.
    if !matches!(
        &command,
        CliCommand::PluginRecover
            | CliCommand::PluginRecoverPreserveSetting
            | CliCommand::PluginRecoveryStatus
            | CliCommand::PluginRepairPreview
            | CliCommand::PluginRepairApply { .. }
            | CliCommand::PluginBuildInfo
    ) {
        crate::plugin::recover_pending_transactions(context)?;
    }
    let started_at = Instant::now();
    let output = match command {
        CliCommand::Help => CliOutput::ok(runtime::render_help()),
        CliCommand::Version => CliOutput::ok(runtime::render_version()),
        CliCommand::Query { prompt, resume } => CliOutput::ok(
            runtime::render_non_interactive_query(context, &prompt, resume.as_deref())?,
        ),
        CliCommand::Interactive => {
            runtime::run_interactive_repl(context)?;
            CliOutput::ok(String::new())
        }
        CliCommand::Doctor => CliOutput::ok(doctor::render_doctor(context)),
        CliCommand::DoctorAssist {
            issue,
            prompt_audit,
        } => CliOutput::ok(crate::diagnostic_assist::render(
            context,
            if prompt_audit {
                crate::diagnostic_assist::DiagnosticKind::PromptAudit
            } else {
                crate::diagnostic_assist::DiagnosticKind::Doctor
            },
            &issue,
        )?),
        CliCommand::DebugAssist { issue } => CliOutput::ok(crate::diagnostic_assist::render(
            context,
            crate::diagnostic_assist::DiagnosticKind::Debug,
            &issue,
        )?),
        CliCommand::StuckAssist { issue, session } => CliOutput::ok(
            crate::diagnostic_assist::render_stuck(context, &issue, session.as_deref())?,
        ),
        CliCommand::Login {
            api_key,
            base_url,
            provider,
            inference_only,
            manual,
            login_hint,
        } => CliOutput::ok(auth::render_login(
            context,
            &api_key,
            base_url.as_deref(),
            provider.as_deref(),
            inference_only,
            manual,
            login_hint.as_deref(),
        )?),
        CliCommand::Logout => CliOutput::ok(auth::render_logout(context)?),
        CliCommand::AuthStatus => CliOutput::ok(auth::render_auth_status(context)?),
        CliCommand::Status => CliOutput::ok(status::render_status(context)?),
        CliCommand::Permissions => CliOutput::ok(permissions::render_permissions(context)?),
        CliCommand::Usage => CliOutput::ok(usage::render_usage(context)?),
        CliCommand::UsageExplain => CliOutput::ok(usage::render_usage_explanation(context)?),
        CliCommand::Insights { args } => {
            CliOutput::ok(insights::render_insights(context, args.as_deref())?)
        }
        CliCommand::MemoryValidate { path } => {
            CliOutput::ok(memory::validate_memory_file(&if path.is_absolute() {
                path
            } else {
                context.workspace_root.join(path)
            })?)
        }
        CliCommand::MemoryList => CliOutput::ok(memory::render_memory_list(context)?),
        CliCommand::MemoryExtract { text } => {
            CliOutput::ok(memory::render_memory_extract(context, &text)?)
        }
        CliCommand::MemoryEvents { after, limit } => {
            CliOutput::ok(memory::render_memory_events(context, after, limit)?)
        }
        CliCommand::MemoryVectorSync => CliOutput::ok(memory::render_memory_vector_sync(context)?),
        CliCommand::MemoryRecall { request } => {
            CliOutput::ok(memory::render_memory_recall(context, &request)?)
        }
        CliCommand::MemorySearch { request } => {
            CliOutput::ok(memory::render_memory_search(context, &request)?)
        }
        CliCommand::MemoryTree { request } => {
            if context
                .runtime_config
                .project
                .legacy_extra
                .get("memoryGraph")
                .and_then(|v| v.get("backend"))
                .and_then(serde_json::Value::as_str)
                == Some("polardb")
                || crate::memos_polardb_runtime::handles_cube_request(context, &request)
            {
                CliOutput::ok(
                    crate::memos_polardb_runtime::execute(context, &request)
                        .map_err(|reason| crate::CliError::Config { reason })?,
                )
            } else if context
                .runtime_config
                .project
                .legacy_extra
                .get("memoryGraph")
                .and_then(|v| v.get("backend"))
                .and_then(serde_json::Value::as_str)
                == Some("postgres")
                || crate::memos_postgres_runtime::handles_cube_request(context, &request)
            {
                CliOutput::ok(
                    crate::memos_postgres_runtime::execute(context, &request)
                        .map_err(|reason| crate::CliError::Config { reason })?,
                )
            } else {
                CliOutput::ok(crate::memos_tree_runtime::execute(context, &request)?)
            }
        }
        CliCommand::MemoryCube { request } => {
            CliOutput::ok(crate::memos_cube_runtime::execute(context, &request)?)
        }
        CliCommand::MemoryReindex => CliOutput::ok(memory::render_memory_reindex(context)?),
        CliCommand::MemoryGraph {
            source,
            target,
            relation,
        } => CliOutput::ok(memory::render_memory_graph(
            context,
            &source,
            &target,
            relation.as_deref(),
        )?),
        CliCommand::MemoryPut {
            key,
            value,
            ttl_seconds,
        } => CliOutput::ok(memory::render_memory_put(
            context,
            &key,
            &value,
            ttl_seconds,
        )?),
        CliCommand::MemoryDelete { key, reason } => {
            CliOutput::ok(memory::render_memory_delete(context, &key, &reason)?)
        }
        CliCommand::SkillsList => CliOutput::ok(skills::render_skills_list(context)?),
        CliCommand::SkillsValidate { path } => {
            CliOutput::ok(skills::validate_skill_file(&if path.is_absolute() {
                path
            } else {
                context.workspace_root.join(path)
            })?)
        }
        CliCommand::TasksList => CliOutput::ok(tasks::render_tasks_list(context)?),
        CliCommand::TasksCreate { id, title } => {
            CliOutput::ok(tasks::render_tasks_create(context, &id, &title)?)
        }
        CliCommand::TasksStop { id } => CliOutput::ok(tasks::render_tasks_stop(context, &id)?),
        CliCommand::Advisor { arg } => {
            CliOutput::ok(advisor::render_advisor(context, arg.as_deref())?)
        }
        CliCommand::Brief => CliOutput::ok(render_brief_command_like_ts(context)?),
        CliCommand::ConfigList => CliOutput::ok(config::render_config_list(context)?),
        CliCommand::ConfigSchema { key } => {
            CliOutput::ok(crate::config_assist::render_schema(key.as_deref())?)
        }
        CliCommand::ConfigValidate => {
            CliOutput::ok(crate::config_assist::render_validation(context)?)
        }
        CliCommand::ConfigAssist { request, read_only } => CliOutput::ok(
            crate::config_assist::render_assistance(context, &request, read_only)?,
        ),
        CliCommand::ConfigGet { key } => CliOutput::ok(config::render_config_get(context, &key)?),
        CliCommand::ConfigSet { key, value, source } => {
            if !context.allow_write {
                return Err(CliError::PermissionDenied);
            }
            CliOutput::ok(config::set_config_with_source(
                context,
                key,
                value,
                source.as_deref(),
            )?)
        }
        CliCommand::ConfigReset { key, source } => {
            if !context.allow_write {
                return Err(CliError::PermissionDenied);
            }
            CliOutput::ok(config::reset_config_with_source(
                context,
                &key,
                source.as_deref(),
            )?)
        }
        CliCommand::McpList => CliOutput::ok(mcp::render_mcp_list(context)),
        CliCommand::McpTools => CliOutput::ok(mcp::render_mcp_tools(context)?),
        CliCommand::McpResources => CliOutput::ok(mcp::render_mcp_resources(context)),
        CliCommand::McpPrompts => CliOutput::ok(mcp::render_mcp_prompts(context)),
        CliCommand::McpEnable { name, source } => {
            if !context.allow_write {
                return Err(CliError::PermissionDenied);
            }
            CliOutput::ok(mcp::render_mcp_enable(context, &name, source.as_deref())?)
        }
        CliCommand::McpApprove { name } => {
            if !context.allow_write {
                return Err(CliError::PermissionDenied);
            }
            CliOutput::ok(mcp::render_mcp_approve(context, &name)?)
        }
        CliCommand::McpDisable { name, source } => {
            if !context.allow_write {
                return Err(CliError::PermissionDenied);
            }
            CliOutput::ok(mcp::render_mcp_disable(context, &name, source.as_deref())?)
        }
        CliCommand::McpCall { name, input_json } => {
            CliOutput::ok(mcp::render_mcp_call(context, &name, &input_json)?)
        }
        CliCommand::McpRead { uri, server } => {
            CliOutput::ok(mcp::render_mcp_read(context, &uri, server.as_deref())?)
        }
        CliCommand::McpPrompt {
            name,
            arguments_json,
        } => CliOutput::ok(mcp::render_mcp_prompt(context, &name, &arguments_json)?),
        CliCommand::PoemInChromeMcp => CliOutput::ok(chrome::render_chrome_mcp_entry()),
        CliCommand::ChromeNativeHost => CliOutput::ok(chrome::render_chrome_native_host_entry()),
        CliCommand::McpServer => {
            return Err(CliError::InvalidInput {
                reason: "MCP server requires the executable --mcp-server entry point".into(),
            });
        }
        CliCommand::Gui => {
            return Err(CliError::InvalidInput {
                reason: "GUI requires the graphical executable entry point".into(),
            });
        }
        CliCommand::Tui => {
            runtime::run_interactive_repl(context)?;
            CliOutput::ok(String::new())
        }
        CliCommand::Chrome { action } => {
            CliOutput::ok(chrome::render_chrome(context, action.as_deref())?)
        }
        CliCommand::Bridge { action } => {
            CliOutput::ok(bridge::render_bridge(context, action.as_deref())?)
        }
        CliCommand::BridgeKick { args } => {
            CliOutput::ok(bridge_kick::render_bridge_kick(context, &args)?)
        }
        CliCommand::RemoteSetup { action } => {
            CliOutput::ok(bridge::render_remote_setup(context, action.as_deref())?)
        }
        CliCommand::RemoteEnv { selected_id } => CliOutput::ok(remote_env::render_remote_env(
            context,
            selected_id.as_deref(),
        )?),
        CliCommand::PluginList => CliOutput::ok(plugin::render_plugin_list(context)?),
        CliCommand::PluginProvenance { id } => {
            CliOutput::ok(plugin::render_plugin(context, &["provenance".into(), id])?)
        }
        CliCommand::PluginPlan { catalog } => {
            CliOutput::ok(plugin::render_plugin(context, &["plan".into(), catalog])?)
        }
        CliCommand::PluginPlanSource { source } => CliOutput::ok(plugin::render_plugin(
            context,
            &["plan-source".into(), source],
        )?),
        CliCommand::PluginVerifyPlan { input } => CliOutput::ok(plugin::render_plugin(
            context,
            &["verify-plan".into(), input],
        )?),
        CliCommand::PluginApplyPlan { input } => CliOutput::ok(plugin::render_plugin(
            context,
            &["apply-plan".into(), input],
        )?),
        CliCommand::PluginBuildInfo => {
            CliOutput::ok(plugin::render_plugin(context, &["build-info".into()])?)
        }
        CliCommand::PluginRecoveryStatus => CliOutput::ok(
            serde_json::to_string_pretty(&plugin::inspect_plugin_recovery(context)).map_err(
                |error| CliError::InvalidInput {
                    reason: error.to_string(),
                },
            )?,
        ),
        CliCommand::PluginRepairPreview => CliOutput::ok(
            serde_json::to_string_pretty(&plugin::preview_legacy_plugin_repair(context)?).map_err(
                |error| CliError::InvalidInput {
                    reason: error.to_string(),
                },
            )?,
        ),
        CliCommand::PluginRepairApply {
            review_token,
            confirm_keep_current,
        } => CliOutput::ok(
            serde_json::to_string_pretty(&plugin::apply_legacy_plugin_repair(
                context,
                &review_token,
                confirm_keep_current,
            )?)
            .map_err(|error| CliError::InvalidInput {
                reason: error.to_string(),
            })?,
        ),
        CliCommand::PluginRecoverPreserveSetting => CliOutput::ok(plugin::render_plugin(
            context,
            &["recover".into(), "--preserve-current-setting".into()],
        )?),
        CliCommand::PluginRecover => {
            CliOutput::ok(plugin::render_plugin(context, &["recover".into()])?)
        }
        CliCommand::PluginPackage { source, output } => {
            let mut args = vec!["package".into(), source];
            if let Some(output) = output {
                args.push(output);
            }
            CliOutput::ok(plugin::render_plugin(context, &args)?)
        }
        CliCommand::PluginPackageMcp {
            id,
            version,
            source,
            output,
        } => {
            let mut args = vec!["package-mcp".into(), id, version, source];
            if let Some(output) = output {
                args.push(output);
            }
            CliOutput::ok(plugin::render_plugin(context, &args)?)
        }
        CliCommand::PluginInspect { source } => {
            CliOutput::ok(plugin::render_plugin(context, &["inspect".into(), source])?)
        }
        CliCommand::PluginDoctor { id } => {
            CliOutput::ok(plugin::render_plugin(context, &["doctor".into(), id])?)
        }
        CliCommand::PluginEnable { id } => {
            CliOutput::ok(plugin::render_plugin(context, &["enable".to_string(), id])?)
        }
        CliCommand::PluginDisable { id } => CliOutput::ok(plugin::render_plugin(
            context,
            &["disable".to_string(), id],
        )?),
        CliCommand::PluginMigrate => {
            CliOutput::ok(plugin::render_plugin(context, &["migrate".into()])?)
        }
        CliCommand::PluginImport { id } => CliOutput::ok(plugin::render_plugin(
            context,
            &["import".into(), id.clone()],
        )?),
        CliCommand::PluginInstall { source } => CliOutput::ok(plugin::render_plugin(
            context,
            &["install".to_string(), source],
        )?),
        CliCommand::PluginUpdate { id, source } => CliOutput::ok(plugin::render_plugin(
            context,
            &["update".to_string(), id, source],
        )?),
        CliCommand::PluginRemove { id } => {
            CliOutput::ok(plugin::render_plugin(context, &["remove".to_string(), id])?)
        }
        CliCommand::Goal { args, compose } => {
            let result = crate::goal::execute(context, &args, compose)?;
            let output = if let Some(prompt) = result.follow_up_prompt {
                let id = context.config.get("currentSessionId").cloned();
                let existing = id
                    .as_deref()
                    .filter(|id| crate::session::restore_workspace_session(context, id).is_ok());
                format!(
                    "{}\n{}",
                    result.output,
                    runtime::render_non_interactive_query(context, &prompt, existing)?
                )
            } else {
                result.output
            };
            CliOutput::ok(output)
        }
        CliCommand::SessionList => CliOutput::ok(session::render_workspace_session_list(context)?),
        CliCommand::SessionResume { id } => {
            use std::io::IsTerminal;
            if id.is_empty() {
                CliOutput::ok(session::render_workspace_session_list(context)?)
            } else if context.interactive
                || (std::io::stdin().is_terminal() && std::io::stdout().is_terminal())
            {
                context.config.insert("resumeStartupSession".into(), id);
                runtime::run_interactive_repl(context)?;
                CliOutput::ok(String::new())
            } else {
                CliOutput::ok(session::render_workspace_session_resume(context, &id)?)
            }
        }
        CliCommand::SessionImport { path } => {
            CliOutput::ok(session::render_workspace_session_import(context, &path)?)
        }
        CliCommand::RemoteSessionInfo => CliOutput::ok(session::render_remote_session_info(
            context,
            runtime_options.session_ingress_url,
        )?),
        CliCommand::Compact { instructions } => {
            let runtime = compact::resolve_compact_summarize_runtime(context);
            CliOutput::ok(compact::render_compact(
                context,
                runtime.as_ref(),
                instructions.as_deref(),
            )?)
        }
        CliCommand::Clear => CliOutput::ok(clear::render_clear(context)?),
        CliCommand::Export { path } => {
            CliOutput::ok(export::render_export(context, path.as_deref())?)
        }
        CliCommand::ExtraUsage => CliOutput::ok(extra_usage::render_extra_usage(context)?),
        CliCommand::Model { name } => CliOutput::ok(model::render_model(context, name.as_deref())?),
        CliCommand::Theme { name } => CliOutput::ok(theme::render_theme(context, name.as_deref())?),
        CliCommand::Vim { toggle } => CliOutput::ok(vim::render_vim(context, toggle.as_deref())?),
        CliCommand::Keybindings => CliOutput::ok(keybindings::render_keybindings(context)?),
        CliCommand::OutputStyle { style } => CliOutput::ok(output_style::render_output_style(
            context,
            style.as_deref(),
        )?),
        CliCommand::Effort { level } => {
            CliOutput::ok(effort::render_effort(context, level.as_deref())?)
        }
        CliCommand::Fast { toggle } => {
            CliOutput::ok(fast::render_fast(context, toggle.as_deref())?)
        }
        CliCommand::Color { name } => CliOutput::ok(color::render_color(context, name.as_deref())?),
        CliCommand::Statusline { prompt } => {
            CliOutput::ok(statusline::render_statusline(context, prompt.as_deref())?)
        }
        CliCommand::Hooks => CliOutput::ok(hooks::render_hooks(context)?),
        CliCommand::Files => CliOutput::ok(files::render_files(context)?),
        CliCommand::Cost => CliOutput::ok(cost::render_cost(context)?),
        CliCommand::Stats => CliOutput::ok(stats::render_stats(context)?),
        CliCommand::Diff => CliOutput::ok(diff::render_diff(context)?),
        CliCommand::Branch { name } => {
            CliOutput::ok(branch::render_branch(context, name.as_deref())?)
        }
        CliCommand::Commit { message } => {
            CliOutput::ok(commit::render_commit(context, message.as_deref())?)
        }
        CliCommand::CommitPushPr { instructions } => CliOutput::ok(commit::render_commit_push_pr(
            context,
            instructions.as_deref(),
        )?),
        CliCommand::Review { pr } => CliOutput::ok(review::render_review(context, pr.as_deref())?),
        CliCommand::Simplify { scope } => {
            CliOutput::ok(crate::simplify::render_simplify(context, scope.as_deref())?)
        }
        CliCommand::PrComments { pr } => {
            CliOutput::ok(pr_comments::render_pr_comments(context, pr.as_deref())?)
        }
        CliCommand::SecurityReview { base_ref } => CliOutput::ok(
            security_review::render_security_review(context, base_ref.as_deref())?,
        ),
        CliCommand::AddDir { path } => CliOutput::ok(add_dir::render_add_dir(context, &path)?),
        CliCommand::Context => CliOutput::ok(context::render_context(context)?),
        CliCommand::Copy { content } => CliOutput::ok(copy::render_copy(context, &content)?),
        CliCommand::Exit => CliOutput::ok(exit::render_exit(context)),
        CliCommand::Init { name } => CliOutput::ok(init::render_init(context, name.as_deref())?),
        CliCommand::InitVerifiers { instructions } => CliOutput::ok(
            init_verifiers::render_init_verifiers(context, instructions.as_deref())?,
        ),
        CliCommand::Install { args } => CliOutput::ok(install::render_install(context, &args)?),
        CliCommand::InstallSlackApp => CliOutput::ok(install_slack_app::render_install_slack_app(
            context,
            runtime_options.slack_app_url_opener,
        )?),
        CliCommand::InstallGithubApp { args } => CliOutput::ok(
            install_github_app::render_install_github_app(context, &args)?,
        ),
        CliCommand::Btw { question } => CliOutput::ok(btw::render_btw(context, &question)?),
        CliCommand::Passes => CliOutput::ok(passes::render_passes(context)?),
        CliCommand::RateLimitOptions => {
            CliOutput::ok(rate_limit_options::render_rate_limit_options(context)?)
        }
        CliCommand::Plan { toggle } => {
            CliOutput::ok(plan::render_plan(context, toggle.as_deref())?)
        }
        CliCommand::PlanExecute { path, session_id } => CliOutput::ok(
            typed_plan_runtime::execute_plan_file(context, &path, session_id.as_deref())?,
        ),
        CliCommand::PlanResume { session_id } => CliOutput::ok(
            typed_plan_runtime::resume_plan_session(context, &session_id)?,
        ),
        CliCommand::Rename { name } => CliOutput::ok(rename::render_rename(context, &name)?),
        CliCommand::ReleaseNotes => CliOutput::ok(release_notes::render_release_notes()?),
        CliCommand::ReloadPlugins => CliOutput::ok(reload_plugins::render_reload_plugins(context)?),
        CliCommand::Resume { id } => CliOutput::ok(resume::render_resume(context, &id)?),
        CliCommand::Rewind { steps } => CliOutput::ok(rewind::render_rewind(context, steps)?),
        CliCommand::Share { session_id } => {
            CliOutput::ok(share::render_share(context, session_id.as_deref())?)
        }
        CliCommand::Summary => CliOutput::ok(summary::render_summary(context)?),
        CliCommand::Upgrade => CliOutput::ok(upgrade::render_upgrade(context)?),
        CliCommand::Voice { toggle } => {
            CliOutput::ok(voice::render_voice(context, toggle.as_deref())?)
        }
        CliCommand::AgentsList => CliOutput::ok(agents::render_agents_list(context)?),
        CliCommand::AgentsTeam => CliOutput::ok(agents::render_agents_team(context)?),
        CliCommand::AgentInfo { agent_id } => {
            CliOutput::ok(agents::render_agent_info(context, &agent_id)?)
        }
        CliCommand::Buddy { action } => {
            CliOutput::ok(buddy::render_buddy(context, action.as_deref())?)
        }
        CliCommand::Desktop { action } => {
            CliOutput::ok(desktop::render_desktop(context, action.as_deref())?)
        }
        CliCommand::Feedback { action } => {
            CliOutput::ok(feedback::render_feedback(context, action.as_deref())?)
        }
        CliCommand::Heapdump => CliOutput::ok(heapdump::render_heapdump(context)?),
        CliCommand::Ide { action } => CliOutput::ok(ide::render_ide(context, action.as_deref())?),
        CliCommand::IssueList => CliOutput::ok(issue::render_issue_list(context)?),
        CliCommand::IssueCreate { title } => {
            CliOutput::ok(issue::render_issue_create(context, &title)?)
        }
        CliCommand::Mobile { action } => {
            CliOutput::ok(mobile::render_mobile(context, action.as_deref())?)
        }
        CliCommand::PrivacySettings { action } => CliOutput::ok(
            privacy_settings::render_privacy_settings(context, action.as_deref())?,
        ),
        CliCommand::SandboxToggle { toggle } => CliOutput::ok(
            sandbox_toggle::render_sandbox_toggle(context, toggle.as_deref())?,
        ),
        CliCommand::Stickers { action } => {
            CliOutput::ok(stickers::render_stickers(context, action.as_deref())?)
        }
        CliCommand::TagList => CliOutput::ok(tag::render_tag_list(context)?),
        CliCommand::TagCreate { name } => CliOutput::ok(tag::render_tag_create(context, &name)?),
        CliCommand::Teleport { action } => {
            let action = teleport::TeleportAction::parse(action.as_deref())?;
            let output =
                if let Some(runtime) = runtime_options.teleport_session_runtime.as_deref_mut() {
                    teleport::execute_teleport_with_runtime(context, action, runtime)?.render()
                } else if teleport::teleport_execute_network(context)
                    && action != teleport::TeleportAction::Status
                {
                    let mut runtime =
                        teleport::build_teleport_session_runtime_from_context(context, action)?;
                    teleport::execute_teleport_with_runtime(context, action, &mut runtime)?.render()
                } else {
                    teleport::render_teleport_plan_without_runtime(context, action)?
                };
            CliOutput::ok(output)
        }
        CliCommand::TerminalSetup { alias } => CliOutput::ok(
            terminal_setup::render_terminal_setup(context, alias.as_deref())?,
        ),
        CliCommand::Ultrareview { args } => CliOutput::ok(render_ultrareview_cli_output(
            context,
            args.as_deref(),
            &mut runtime_options,
        )?),
    };
    if started_at.elapsed() > context.timeout {
        logger.log_fn_exit(
            "run_cli_with_runtime_options",
            fn_start.elapsed().as_micros() as u64,
        );
        return Err(CliError::TimedOut);
    }
    logger.log_fn_exit(
        "run_cli_with_runtime_options",
        fn_start.elapsed().as_micros() as u64,
    );
    Ok(output)
}

fn render_ultrareview_cli_output(
    context: &CliContext,
    args: Option<&str>,
    runtime_options: &mut CliRuntimeOptions<'_>,
) -> Result<String, CliError> {
    if matches!(args.map(str::trim), Some("--help" | "-h" | "help")) {
        return Ok(ultrareview::render_ultrareview_help());
    }
    let plan = ultrareview::UltrareviewPlan::from_context(context, args)?;
    let Some(runtime) = runtime_options.ultrareview_teleport_runtime else {
        return ultrareview::render_ultrareview_plan_without_runtime(&plan);
    };
    match ultrareview::execute_ultrareview_remote_runtime_like_ts(
        &plan,
        runtime,
        runtime_options.session_ingress_url,
    )? {
        Some(execution) => {
            let mut session_sync = None;
            let task_registration =
                if let Some(manager) = runtime_options.ultrareview_task_manager.as_deref_mut() {
                    let spawned_at_ms = runtime_options.spawned_at_ms.unwrap_or_else(now_ms);
                    let task_registration =
                        ultrareview::register_ultrareview_remote_execution_task_like_ts(
                            manager,
                            &execution,
                            runtime_options.ultrareview_output_store,
                            runtime_options.ultrareview_metadata_store,
                            spawned_at_ms,
                        )?;
                    if let (Some(registration), Some(session_runtime)) = (
                        task_registration.as_ref(),
                        runtime_options.ultrareview_session_runtime.as_deref_mut(),
                    ) {
                        let runtime_result = session_runtime
                            .run_until_idle(poem_remote::RemoteSessionRuntimeRunConfig::default())
                            .map_err(|error| CliError::Config {
                                reason: error.to_string(),
                            })?;
                        session_sync = Some(
                            ultrareview::sync_ultrareview_remote_session_runtime_to_task_like_ts(
                                manager,
                                registration,
                                &runtime_result,
                                runtime_options.ultrareview_output_store,
                                runtime_options.ultrareview_metadata_store,
                            )?,
                        );
                    }
                    task_registration
                } else {
                    None
                };
            Ok(render_ultrareview_runtime_execution_for_cli_like_ts(
                &execution,
                task_registration.as_ref(),
                session_sync.as_ref(),
            ))
        }
        None => ultrareview::render_ultrareview_plan_without_runtime(&plan),
    }
}

fn render_ultrareview_runtime_execution_for_cli_like_ts(
    execution: &ultrareview::UltrareviewRemoteRuntimeExecutionLikeTs,
    task_registration: Option<&ultrareview::UltrareviewRemoteTaskManagerRegistrationLikeTs>,
    session_sync: Option<&ultrareview::UltrareviewRemoteSessionTaskSyncLikeTs>,
) -> String {
    let mut lines = vec![
        "ultrareview: remote launch runtime".to_string(),
        format!(
            "teleport.description={}",
            execution.teleport_request.description
        ),
        format!(
            "teleport.use_bundle={}",
            execution.teleport_request.use_bundle
        ),
        format!(
            "teleport.environment_id={}",
            execution.teleport_request.environment_id
        ),
    ];
    if let Some(branch_name) = &execution.teleport_request.branch_name {
        lines.push(format!("teleport.branch_name={branch_name}"));
    }
    for (key, value) in &execution.teleport_request.environment_variables {
        lines.push(format!("teleport.env.{key}={value}"));
    }
    if let Some(registration) = &execution.registration {
        lines.push(format!(
            "registration.remote_task_type={}",
            registration.remote_task_type
        ));
        lines.push(format!(
            "registration.session_id={}",
            registration.session_id
        ));
        lines.push(format!(
            "registration.session_title={}",
            registration.session_title
        ));
        lines.push(format!("registration.command={}", registration.command));
        lines.push(format!(
            "registration.is_remote_review={}",
            registration.is_remote_review
        ));
    }
    if let Some(task_registration) = task_registration {
        lines.push(format!(
            "task_manager.task_id={}",
            task_registration.task_id.as_str()
        ));
        lines.push(format!(
            "task_manager.session_id={}",
            task_registration.session_id
        ));
        if let Some(output_file) = &task_registration.output_file {
            lines.push(format!(
                "task_manager.output_file={}",
                output_file.display()
            ));
        }
        if let Some(metadata_file) = &task_registration.metadata_file {
            lines.push(format!(
                "task_manager.metadata_file={}",
                metadata_file.display()
            ));
        }
    }
    if let Some(session_sync) = session_sync {
        lines.push(format!(
            "session_runtime.task_id={}",
            session_sync.task_id.as_str()
        ));
        lines.push(format!(
            "session_runtime.stdout_bytes={}",
            session_sync.stdout_bytes
        ));
        lines.push(format!(
            "session_runtime.stderr_bytes={}",
            session_sync.stderr_bytes
        ));
        lines.push(format!(
            "session_runtime.steps={}",
            session_sync.runtime_steps
        ));
        lines.push(format!(
            "session_runtime.reconnects={}",
            session_sync.runtime_reconnects
        ));
        lines.push(format!(
            "session_runtime.stop_reason={}",
            render_ultrareview_runtime_stop_reason(session_sync.stop_reason)
        ));
        lines.push(format!(
            "session_runtime.marked_failed={}",
            session_sync.marked_failed
        ));
        lines.push(format!(
            "session_runtime.marked_completed={}",
            session_sync.marked_completed
        ));
        lines.push(format!(
            "session_runtime.terminal_notification_bytes={}",
            session_sync.terminal_notification_bytes
        ));
        lines.push(format!(
            "session_runtime.removed_remote_metadata={}",
            session_sync.removed_remote_metadata
        ));
        if let Some(output_file) = &session_sync.output_file {
            lines.push(format!(
                "session_runtime.output_file={}",
                output_file.display()
            ));
        }
    }
    match &execution.outcome {
        ultrareview::UltrareviewLaunchOutcomeLikeTs::ContentBlocks { text, should_query } => {
            lines.push("outcome=content_blocks".to_string());
            lines.push(format!("outcome.should_query={should_query}"));
            lines.push(format!("outcome.text={text}"));
        }
        ultrareview::UltrareviewLaunchOutcomeLikeTs::NullFallback { system_message } => {
            lines.push("outcome=null_fallback".to_string());
            lines.push(format!("outcome.system_message={system_message}"));
        }
    }
    lines.join("\n")
}

fn render_ultrareview_runtime_stop_reason(
    reason: poem_remote::RemoteSessionRuntimeStopReason,
) -> &'static str {
    match reason {
        poem_remote::RemoteSessionRuntimeStopReason::Idle => "idle",
        poem_remote::RemoteSessionRuntimeStopReason::MaxSteps => "max_steps",
        poem_remote::RemoteSessionRuntimeStopReason::TimeLimit => "time_limit",
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub(crate) fn render_brief_command_like_ts(context: &mut CliContext) -> Result<String, CliError> {
    let new_state = !context.is_brief_only;
    if new_state && !context.brief_entitled {
        return Err(CliError::Config {
            reason: "Brief mode is not enabled by this host configuration".to_string(),
        });
    }

    context.is_brief_only = new_state;
    context.user_msg_opt_in = new_state;
    context.brief_meta_messages.clear();
    if !context.kairos_active {
        // 目录里的 brief 切换模板已经按原生语义改写（不声称会隐藏输出、不假设送达），
        // 并把真实的新布尔值绑定进去；不要退回上游那两句写死的分支文案。
        let template = poem_agent::builtin_prompt_catalog::find(
            "claude/system-prompts/system-reminder-brief-mode-toggle.md",
        )
        .expect("bundled native brief toggle template");
        let reminder = poem_agent::builtin_prompt_catalog::render_with_context(
            template,
            &poem_agent::builtin_prompt_catalog::PromptContext::default()
                .value("brief_enabled", new_state),
        )
        .map_err(|reason| CliError::Config { reason })?;
        context
            .brief_meta_messages
            .push(format!("<system-reminder>\n{reminder}\n</system-reminder>"));
    }

    let status = if new_state {
        "Brief-only mode enabled"
    } else {
        "Brief-only mode disabled"
    };
    let mut lines = vec![
        status.to_string(),
        format!("is_brief_only={}", context.is_brief_only),
        format!("user_msg_opt_in={}", context.user_msg_opt_in),
    ];
    if let Some(message) = context.brief_meta_messages.last() {
        lines.push(format!("meta_message={message}"));
    }
    Ok(lines.join("\n"))
}
