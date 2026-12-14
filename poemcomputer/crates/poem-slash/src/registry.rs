use crate::{SlashAction, SlashCommand, SlashError, SlashRuntime, parse_slash_command};
use poem_i18n::t;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

/// 命令信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandInfo {
    /// 命令名称。
    pub name: String,
    /// 命令描述。
    pub description: String,
    /// 命令别名。
    pub aliases: Vec<String>,
}

/// Slash 内置命令构造时可注入的 feature 快照。
///
/// TS 的 `commands.ts`/`branch/index.ts` 在命令列表构建阶段读取
/// `feature('FORK_SUBAGENT')`：开启时 `/fork` 不再是 `/branch` 的别名，
/// 而由独立 fork-subagent 命令占用。Rust 当前尚未迁移独立 `/fork` 命令，
/// 但注册表不能在该 feature 开启时继续暴露旧 alias。
///
/// TS 的 `/ultrareview` 通过 `isEnabled()` 读取
/// `tengu_review_bughunter_config.enabled === true` 控制可见性；未开启时命令
/// 不应出现在命令列表、补全或执行路径中。
///
/// TS 的 `/fast` 只在 `isFastModeEnabled()` 为真时注册/显示；该 gate 只检查
/// `POEM_CODE_DISABLE_FAST_MODE`，组织/订阅/模型可用性仍由命令执行路径处理。
///
/// TS 的 `/compact` 只在 `DISABLE_COMPACT` 不为 truthy 时注册；compact 具体执行
/// 仍由命令 runtime 处理。
///
/// TS 的 `/doctor` 只在 `DISABLE_DOCTOR_COMMAND` 不为 truthy 时注册。
///
/// TS 的 `/login` 只在 `DISABLE_LOGIN_COMMAND` 不为 truthy 时注册。
///
/// TS 的 `/logout` 只在 `DISABLE_LOGOUT_COMMAND` 不为 truthy 时注册。
///
/// TS 的 `/install-github-app` 只在 `DISABLE_INSTALL_GITHUB_APP_COMMAND` 不为 truthy
/// 时注册；Rust 默认不暴露该旧 React/GitHub wizard，除非调用方明确提供可用运行态。
///
/// TS 的 `/feedback`/`/bug` 默认可用，但在 provider/env/privacy/internal-user/policy
/// gate 禁用时不注册。
///
/// TS 的 `/upgrade` 在 `DISABLE_UPGRADE_COMMAND` truthy 或 subscription type 为
/// enterprise 时不注册。
///
/// TS 的 `/privacy-settings` 只有 consumer subscriber 才注册。
///
/// TS 的 `/extra-usage` 只有 overage provisioning allowed 且未被
/// `DISABLE_EXTRA_USAGE_COMMAND` 禁用时注册；交互 TUI 中显示 JSX flow，非交互
/// session 中注册同名 local command。
///
/// TS 的 `/terminal-setup` 在原生支持 CSI-u/Kitty keyboard protocol 的终端中
/// `isHidden:true`，但仍可直接调用。
///
/// TS 的 `/session` 只在远程模式下注册/显示；非远程模式不应把远程 QR 面板命令
/// 显示成普通 session catalog 命令。
///
/// TS 的 `/keybindings` 通过 GrowthBook gate `tengu_keybinding_customization_release`
/// 控制 `isEnabled()`；未启用时 `getCommands()` 会过滤掉该命令。
///
/// TS 的 `/passes` 始终可直接调用，但 `isHidden` 依赖 cached referral eligibility：
/// 只有 eligible 且有 cache 时才出现在 help/typeahead。
///
/// TS 的 `/cost` 对 PoemAI subscriber 默认隐藏，但 `USER_TYPE=ant` 仍显示成本明细。
///
/// TS 的 `/remote-env` 只有 PoemAI subscriber 且 `allow_remote_sessions` policy 允许时
/// 才通过 `getCommands()` 注册/显示。
///
/// TS 的 `/web-setup` 只有 GrowthBook gate `tengu_cobalt_lantern` 与
/// `allow_remote_sessions` policy 同时允许时注册/显示；它加载 remote-setup flow，
/// 不等同 `/remote-env`。
///
/// TS 的 `/remote-control` 只有 `feature('BRIDGE_MODE') && isBridgeEnabled()` 为真时
/// 注册，`rc` 是它的 alias；未启用时 `getCommands()` 会过滤掉该命令。
///
/// TS 的 `/think-back` 与 hidden `/thinkback-play` 依赖 marketplace 插件安装、Skill
/// 生成和 node 播放器。Rust 没有该 runtime，因此旧 gate 快照不能暴露这些命令。
///
/// TS 的 `/brief` 只有 KAIROS/KAIROS_BRIEF build feature 且 brief config
/// `enable_slash_command` 为 true 时注册；默认外部构建不注册。
///
/// TS 的 `/advisor` 只有 `canUserConfigureAdvisor()` 为真时注册/显示；默认
/// `getAdvisorConfig()` 为空，因此不注册。
///
/// TS 的 `/desktop` 只有 macOS 或 Windows x64 支持，`/app` 是同一命令的 alias；
/// unsupported 平台不注册命令，也不应留下 alias。
///
/// TS 的 `/sandbox` 在 unsupported platform 或 `sandbox.enabledPlatforms` 不包含当前
/// 平台时 `isHidden:true`；隐藏只影响 list/补全，精确调用仍进入命令本体返回错误/FC。
///
/// TS 的 `/ultraplan` 依赖内部构建提供的远程 CCR runtime。Rust 尚未提供对应的
/// teleport、审批轮询和 archive provider，因此任何用户类型都不能注册该命令。
///
/// TS 的 `/commit`、`/commit-push-pr` 和 `/init-verifiers` 位于
/// `INTERNAL_ONLY_COMMANDS`，只有 `USER_TYPE=ant && !IS_DEMO` 时才追加到
/// `COMMANDS()`；external 默认 slash 面不应暴露这些 prompt command。
///
/// TS 默认 `COMMANDS()` 没有 `/history` 命令；`/help` 也没有 `h`/`?` alias，
/// `/exit` 没有 `q` alias，`/clear` 没有 `cls` alias。Rust TUI 可保留本地
/// history 面板快捷入口，但 slash registry 不应把这些当 TS 内置命令暴露。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlashFeatureSnapshot {
    /// 是否启用 TS `FORK_SUBAGENT` 命令分流。
    pub fork_subagent: bool,
    /// 是否启用 TS `/ultrareview` 远程审查命令可见性。
    pub ultrareview_enabled: bool,
    /// 是否为旧 TS `USER_TYPE=ant` 内部命令环境。
    pub user_type_ant: bool,
    /// 是否按 TS `isFastModeEnabled()` 暴露 `/fast`。
    pub fast_visible: bool,
    /// 是否按 TS `DISABLE_COMPACT` gate 暴露 `/compact`。
    pub compact_visible: bool,
    /// 是否按 TS `DISABLE_DOCTOR_COMMAND` gate 暴露 `/doctor`。
    pub doctor_visible: bool,
    /// 是否按 TS `DISABLE_LOGIN_COMMAND` gate 暴露 `/login`。
    pub login_visible: bool,
    /// 是否按 TS `DISABLE_LOGOUT_COMMAND` gate 暴露 `/logout`。
    pub logout_visible: bool,
    /// 是否按 TS disable env gate 暴露 `/install-github-app`。
    pub install_github_app_visible: bool,
    /// 是否按 TS feedback gates 暴露 `/feedback` 与 `/bug` alias。
    pub feedback_visible: bool,
    /// 是否按 TS disable env + enterprise subscription gate 暴露 `/upgrade`。
    pub upgrade_visible: bool,
    /// 是否按 TS consumer subscriber gate 暴露 `/privacy-settings`。
    pub privacy_settings_visible: bool,
    /// 是否按 TS overage provisioning gate 暴露 `/extra-usage`。
    pub extra_usage_visible: bool,
    /// 是否按 TS `canUserConfigureAdvisor()` 暴露 `/advisor`。
    pub advisor_visible: bool,
    /// 是否按 TS desktop supported platform gate 暴露 `/desktop` 与 `/app` alias。
    pub desktop_visible: bool,
    /// 是否按 TS SandboxManager platform/enabledPlatforms gate 从 list/补全隐藏 `/sandbox`。
    pub sandbox_hidden: bool,
    /// 是否按 TS KAIROS/KAIROS_BRIEF + brief config gate 暴露 `/brief`。
    pub brief_visible: bool,
    /// 是否按 TS 原生 CSI-u 终端规则从 list/补全隐藏 `/terminal-setup`。
    pub terminal_setup_hidden: bool,
    /// 是否按 TS `getIsRemoteMode()` 暴露 `/session` 与 `/remote` alias。
    pub session_visible: bool,
    /// 是否按 TS keybindings customization gate 暴露 `/keybindings`。
    pub keybindings_visible: bool,
    /// 是否按 TS cached passes eligibility 暴露 `/passes` 到 list/补全。
    pub passes_visible: bool,
    /// 是否按 TS subscriber/ant 规则在 list/补全中显示 `/cost`。
    pub cost_visible: bool,
    /// 是否按 TS subscriber + policy gate 暴露 `/remote-env`。
    pub remote_env_visible: bool,
    /// 是否按 TS GrowthBook + policy gate 暴露 `/web-setup`。
    pub web_setup_visible: bool,
    /// 是否按 TS `BRIDGE_MODE` + bridge entitlement 暴露 `/remote-control`。
    pub bridge_visible: bool,
    /// 旧 TS Statsig 快照，仅为调用方结构兼容保留；Rust 不据此暴露未实现的播放器。
    pub thinkback_visible: bool,
    /// 是否按 TS `/voice` 可见性 gate 暴露语音命令。
    pub voice_visible: bool,
}

impl Default for SlashFeatureSnapshot {
    fn default() -> Self {
        Self {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: false,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: cfg!(target_os = "macos")
                || cfg!(all(target_os = "windows", target_arch = "x86_64")),
            sandbox_hidden: !(cfg!(target_os = "macos") || cfg!(target_os = "linux")),
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        }
    }
}

/// Slash 注册表。
///
/// 注册表保存内置命令名称、别名和描述，并执行结构化动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashRegistry {
    /// 命令名称。
    pub commands: Vec<String>,
    /// 命令别名映射（别名 → 命令名）。
    pub aliases: BTreeMap<String, String>,
    /// 命令描述映射。
    pub descriptions: BTreeMap<String, String>,
    /// 旧版 `isHidden: true` 或运行时隐藏命令。
    ///
    /// 这些命令允许精确执行，但不出现在 help/list/补全里，匹配 TS `findCommand`
    /// 可以找到隐藏命令、但 typeahead/help 会过滤隐藏命令的行为。
    pub hidden: BTreeSet<String>,
}

impl SlashRegistry {
    /// 创建内置命令注册表。
    ///
    /// 返回值包含旧 REPL 常见 slash 命令。
    pub fn with_builtin() -> Self {
        Self::with_builtin_features(SlashFeatureSnapshot::default())
    }

    /// 使用 feature 快照创建内置命令注册表。
    pub fn with_builtin_features(features: SlashFeatureSnapshot) -> Self {
        let mut commands = vec![
            "help".to_string(),
            "add-dir".to_string(),
            "config".to_string(),
            "mcp".to_string(),
            "ide".to_string(),
            "clear".to_string(),
            "exit".to_string(),
            "model".to_string(),
            "theme".to_string(),
            "vim".to_string(),
            "cost".to_string(),
            "usage".to_string(),
            "insights".to_string(),
            "stats".to_string(),
            "status".to_string(),
            "diff".to_string(),
            "memory".to_string(),
            "tasks".to_string(),
            "plan".to_string(),
            "goal".to_string(),
            "compose".to_string(),
            "plan-execute".to_string(),
            "plan-resume".to_string(),
            "auth".to_string(),
            "context".to_string(),
            "permissions".to_string(),
            "hooks".to_string(),
            "skills".to_string(),
            "branch".to_string(),
            "security-review".to_string(),
            "resume".to_string(),
            "import".to_string(),
            "rewind".to_string(),
            "reward".to_string(),
            "export".to_string(),
            "copy".to_string(),
            "rename".to_string(),
            "heapdump".to_string(),
            "agents".to_string(),
            "stickers".to_string(),
            "output-style".to_string(),
            "effort".to_string(),
            "color".to_string(),
            "release-notes".to_string(),
            "reload-plugins".to_string(),
            "sandbox".to_string(),
            "terminal-setup".to_string(),
            "review".to_string(),
            "simplify".to_string(),
            "pr-comments".to_string(),
            "init".to_string(),
            "statusline".to_string(),
            "plugin".to_string(),
            "chrome".to_string(),
            "mobile".to_string(),
            "buddy".to_string(),
            "btw".to_string(),
            "debug".to_string(),
            "stuck".to_string(),
        ];
        if features.fork_subagent {
            commands.push("fork".to_string());
        }
        if features.ultrareview_enabled {
            commands.push("ultrareview".to_string());
        }
        if features.user_type_ant {
            commands.push("commit".to_string());
            commands.push("commit-push-pr".to_string());
            commands.push("files".to_string());
            commands.push("init-verifiers".to_string());
            commands.push("tag".to_string());
            commands.push("version".to_string());
        }
        if features.fast_visible {
            commands.push("fast".to_string());
        }
        if features.compact_visible {
            commands.push("compact".to_string());
        }
        if features.doctor_visible {
            commands.push("doctor".to_string());
        }
        if features.login_visible {
            commands.push("login".to_string());
        }
        if features.logout_visible {
            commands.push("logout".to_string());
        }
        if features.install_github_app_visible {
            commands.push("install-github-app".to_string());
        }
        if features.feedback_visible {
            commands.push("feedback".to_string());
        }
        if features.upgrade_visible {
            commands.push("upgrade".to_string());
        }
        if features.privacy_settings_visible {
            commands.push("privacy-settings".to_string());
        }
        if features.extra_usage_visible {
            commands.push("extra-usage".to_string());
        }
        if features.advisor_visible {
            commands.push("advisor".to_string());
        }
        if features.brief_visible {
            commands.push("brief".to_string());
        }
        if features.desktop_visible {
            commands.push("desktop".to_string());
        }
        if features.session_visible {
            commands.push("session".to_string());
        }
        if features.keybindings_visible {
            commands.push("keybindings".to_string());
        }
        if features.remote_env_visible {
            commands.push("remote-env".to_string());
        }
        if features.web_setup_visible {
            commands.push("web-setup".to_string());
        }
        if features.bridge_visible {
            commands.push("remote-control".to_string());
            commands.push("bridge".to_string());
        }
        if features.voice_visible {
            commands.push("voice".to_string());
        }

        // 命令别名
        let mut aliases = BTreeMap::new();
        aliases.insert("quit".to_string(), "exit".to_string());
        aliases.insert("reset".to_string(), "clear".to_string());
        aliases.insert("new".to_string(), "clear".to_string());
        if features.keybindings_visible {
            aliases.insert("keybind".to_string(), "keybindings".to_string());
        }
        aliases.insert("settings".to_string(), "config".to_string());
        aliases.insert("allowed-tools".to_string(), "permissions".to_string());
        aliases.insert("terminalSetup".to_string(), "terminal-setup".to_string());
        aliases.insert("continue".to_string(), "resume".to_string());
        if features.session_visible {
            aliases.insert("remote".to_string(), "session".to_string());
        }
        aliases.insert("checkpoint".to_string(), "rewind".to_string());
        aliases.insert("bashes".to_string(), "tasks".to_string());
        aliases.insert("plugins".to_string(), "plugin".to_string());
        aliases.insert("marketplace".to_string(), "plugin".to_string());
        aliases.insert("pr_comments".to_string(), "pr-comments".to_string());
        aliases.insert("ios".to_string(), "mobile".to_string());
        aliases.insert("android".to_string(), "mobile".to_string());

        if features.desktop_visible {
            aliases.insert("app".to_string(), "desktop".to_string());
        }
        if features.feedback_visible {
            aliases.insert("bug".to_string(), "feedback".to_string());
        }
        aliases.insert("sandbox-toggle".to_string(), "sandbox".to_string());
        if features.bridge_visible {
            aliases.insert("rc".to_string(), "remote-control".to_string());
        }
        if !features.fork_subagent {
            aliases.insert("fork".to_string(), "branch".to_string());
        }

        // 命令描述
        let mut descriptions = BTreeMap::new();
        descriptions.insert("help".to_string(), t("slash.desc.help"));
        descriptions.insert("add-dir".to_string(), t("slash.desc.addDir"));
        descriptions.insert("advisor".to_string(), t("slash.desc.advisor"));
        descriptions.insert("doctor".to_string(), t("slash.desc.doctor"));
        descriptions.insert(
            "debug".to_string(),
            "Diagnose session issues using existing logs (read-only)".into(),
        );
        descriptions.insert(
            "stuck".to_string(),
            "Diagnose tracked tasks and session stalls (read-only)".into(),
        );
        descriptions.insert("version".to_string(), t("slash.desc.version"));
        descriptions.insert("config".to_string(), t("slash.desc.config"));
        descriptions.insert("mcp".to_string(), t("slash.desc.mcp"));
        descriptions.insert("ide".to_string(), t("slash.desc.ide"));
        descriptions.insert("plugin".to_string(), t("slash.desc.plugin"));
        descriptions.insert("bridge".to_string(), t("slash.desc.bridge"));
        descriptions.insert("remote-control".to_string(), t("slash.desc.remoteControl"));
        descriptions.insert("session".to_string(), t("slash.desc.session"));
        descriptions.insert("clear".to_string(), t("slash.desc.clear"));
        descriptions.insert("brief".to_string(), t("slash.desc.brief"));
        descriptions.insert("exit".to_string(), t("slash.desc.exit"));
        descriptions.insert("model".to_string(), t("slash.desc.model"));
        descriptions.insert("theme".to_string(), t("slash.desc.theme"));
        descriptions.insert("vim".to_string(), t("slash.desc.vim"));
        descriptions.insert("compact".to_string(), t("slash.desc.compact"));
        descriptions.insert("cost".to_string(), t("slash.desc.cost"));
        descriptions.insert("extra-usage".to_string(), t("slash.desc.extraUsage"));
        descriptions.insert("usage".to_string(), t("slash.desc.usage"));
        descriptions.insert("insights".to_string(), t("slash.desc.insights"));
        descriptions.insert("stats".to_string(), t("slash.desc.stats"));
        descriptions.insert("status".to_string(), t("slash.desc.status"));
        descriptions.insert("diff".to_string(), t("slash.desc.diff"));
        descriptions.insert("memory".to_string(), t("slash.desc.memory"));
        descriptions.insert("tasks".to_string(), t("slash.desc.tasks"));
        descriptions.insert("plan".to_string(), t("slash.desc.plan"));
        descriptions.insert("context".to_string(), t("slash.desc.context"));
        descriptions.insert("permissions".to_string(), t("slash.desc.permissions"));
        descriptions.insert("hooks".to_string(), t("slash.desc.hooks"));
        descriptions.insert("skills".to_string(), t("slash.desc.skills"));
        descriptions.insert("files".to_string(), t("slash.desc.files"));
        descriptions.insert("branch".to_string(), t("slash.desc.branch"));
        if features.fork_subagent {
            descriptions.insert("fork".to_string(), t("slash.desc.fork"));
        }
        if features.user_type_ant {
            descriptions.insert("commit".to_string(), t("slash.desc.commit"));
            descriptions.insert("commit-push-pr".to_string(), t("slash.desc.commitPushPr"));
        }
        descriptions.insert("review".to_string(), t("slash.desc.review"));
        descriptions.insert("simplify".to_string(), t("slash.desc.simplify"));
        if features.ultrareview_enabled {
            descriptions.insert("ultrareview".to_string(), t("slash.desc.ultrareview"));
        }
        descriptions.insert("pr-comments".to_string(), t("slash.desc.prComments"));
        descriptions.insert(
            "security-review".to_string(),
            t("slash.desc.securityReview"),
        );
        descriptions.insert("resume".to_string(), t("slash.desc.resume"));
        descriptions.insert("rewind".to_string(), t("slash.desc.rewind"));
        descriptions.insert("reward".to_string(), t("slash.desc.rewind"));
        descriptions.insert("export".to_string(), t("slash.desc.export"));
        descriptions.insert("copy".to_string(), t("slash.desc.copy"));
        descriptions.insert("rename".to_string(), t("slash.desc.rename"));
        descriptions.insert("init".to_string(), t("slash.desc.init"));
        if features.user_type_ant {
            descriptions.insert("init-verifiers".to_string(), t("slash.desc.initVerifiers"));
        }
        descriptions.insert(
            "install-github-app".to_string(),
            t("slash.desc.installGithubApp"),
        );
        descriptions.insert(
            "install-slack-app".to_string(),
            t("slash.desc.installSlackApp"),
        );
        descriptions.insert("login".to_string(), t("slash.desc.login"));
        descriptions.insert("logout".to_string(), t("slash.desc.logout"));
        descriptions.insert("upgrade".to_string(), t("slash.desc.upgrade"));
        descriptions.insert("feedback".to_string(), t("slash.desc.feedback"));
        descriptions.insert("heapdump".to_string(), t("slash.desc.heapdump"));
        descriptions.insert("agents".to_string(), t("slash.desc.agents"));
        descriptions.insert("chrome".to_string(), t("slash.desc.chrome"));
        descriptions.insert("desktop".to_string(), t("slash.desc.desktop"));
        descriptions.insert("mobile".to_string(), t("slash.desc.mobile"));
        descriptions.insert("buddy".to_string(), t("slash.desc.buddy"));
        descriptions.insert("stickers".to_string(), t("slash.desc.stickers"));
        descriptions.insert("keybindings".to_string(), t("slash.desc.keybindings"));
        descriptions.insert("output-style".to_string(), t("slash.desc.outputStyle"));
        descriptions.insert("effort".to_string(), t("slash.desc.effort"));
        descriptions.insert("fast".to_string(), t("slash.desc.fast"));
        descriptions.insert("color".to_string(), t("slash.desc.color"));
        descriptions.insert("statusline".to_string(), t("slash.desc.statusline"));
        descriptions.insert("release-notes".to_string(), t("slash.desc.releaseNotes"));
        descriptions.insert("reload-plugins".to_string(), t("slash.desc.reloadPlugins"));
        descriptions.insert("remote-env".to_string(), t("slash.desc.remoteEnv"));
        descriptions.insert("web-setup".to_string(), t("slash.desc.webSetup"));
        descriptions.insert("sandbox".to_string(), t("slash.desc.sandbox"));
        descriptions.insert("terminal-setup".to_string(), t("slash.desc.terminalSetup"));
        descriptions.insert("passes".to_string(), t("slash.desc.passes"));
        descriptions.insert(
            "rate-limit-options".to_string(),
            t("slash.desc.rateLimitOptions"),
        );
        descriptions.insert("tag".to_string(), t("slash.desc.tag"));
        descriptions.insert(
            "privacy-settings".to_string(),
            t("slash.desc.privacySettings"),
        );
        descriptions.insert("btw".to_string(), t("slash.desc.btw"));
        descriptions.insert("voice".to_string(), t("slash.desc.voice"));
        descriptions.insert(
            "goal".into(),
            "Start, pause, resume and verify a persistent goal".into(),
        );
        descriptions.insert(
            "compose".into(),
            "Execute a goal with selected skills and agents".into(),
        );

        let hidden = BTreeSet::from([
            "heapdump".to_string(),
            if features.cost_visible {
                String::new()
            } else {
                "cost".to_string()
            },
            "output-style".to_string(),
            if features.sandbox_hidden {
                "sandbox".to_string()
            } else {
                String::new()
            },
            if features.terminal_setup_hidden {
                "terminal-setup".to_string()
            } else {
                String::new()
            },
            if features.passes_visible {
                String::new()
            } else {
                "passes".to_string()
            },
            "rate-limit-options".to_string(),
        ])
        .into_iter()
        .filter(|name| !name.is_empty())
        .collect();

        Self {
            commands,
            aliases,
            descriptions,
            hidden,
        }
    }

    /// 创建空注册表。
    pub fn new() -> Self {
        Self {
            commands: Vec::new(),
            aliases: BTreeMap::new(),
            descriptions: BTreeMap::new(),
            hidden: BTreeSet::new(),
        }
    }

    /// 注册新命令。
    ///
    /// `name` 是命令名称；`description` 是描述。
    pub fn register(&mut self, name: impl Into<String>, description: impl Into<String>) {
        let name = name.into();
        if !self.commands.contains(&name) {
            self.commands.push(name.clone());
        }
        self.descriptions.insert(name, description.into());
    }

    /// 注册别名。
    ///
    /// `alias` 是别名；`target` 是目标命令名。
    pub fn register_alias(&mut self, alias: impl Into<String>, target: impl Into<String>) {
        self.aliases.insert(alias.into(), target.into());
    }

    /// 解析命令名（考虑别名）。
    fn resolve_name(&self, name: &str) -> String {
        if self.commands.iter().any(|command| command == name) {
            return name.to_string();
        }
        let lower = name.to_ascii_lowercase();
        self.aliases
            .get(name)
            .or_else(|| self.aliases.get(&lower))
            .cloned()
            .unwrap_or_else(|| {
                if self.commands.contains(&lower) {
                    lower
                } else {
                    name.to_string()
                }
            })
    }

    /// 查找命令。
    ///
    /// `input` 是用户输入（如 "/help"）。
    /// 返回匹配的命令名（如果存在）。
    pub fn lookup(&self, input: &str) -> Option<String> {
        let trimmed = input.trim().trim_start_matches('/');
        let name = trimmed.split_whitespace().next()?;
        let resolved = self.resolve_name(name);
        if self.commands.contains(&resolved) {
            Some(resolved)
        } else {
            None
        }
    }

    /// 列出所有命令信息。
    pub fn list(&self) -> Vec<CommandInfo> {
        self.commands
            .iter()
            .filter(|name| !self.hidden.contains(*name))
            .map(|name| {
                let aliases: Vec<String> = self
                    .aliases
                    .iter()
                    .filter(|(_, target)| *target == name)
                    .map(|(alias, _)| alias.clone())
                    .collect();
                CommandInfo {
                    name: name.clone(),
                    description: self.descriptions.get(name).cloned().unwrap_or_default(),
                    aliases,
                }
            })
            .collect()
    }

    /// 模糊匹配命令补全。
    ///
    /// `prefix` 是用户输入的前缀（如 "/he"）。
    /// 返回所有匹配的命令名。
    pub fn complete(&self, prefix: &str) -> Vec<String> {
        let prefix = prefix.trim().trim_start_matches('/').to_ascii_lowercase();
        if prefix.is_empty() {
            return self
                .commands
                .iter()
                .filter(|name| !self.hidden.contains(*name))
                .cloned()
                .collect();
        }

        let mut matches: Vec<String> = self
            .commands
            .iter()
            .filter(|name| !self.hidden.contains(*name))
            .filter(|name| name.to_ascii_lowercase().starts_with(&prefix))
            .cloned()
            .collect();

        // 也检查别名
        for (alias, target) in &self.aliases {
            if alias.to_ascii_lowercase().starts_with(&prefix)
                && !self.hidden.contains(target)
                && !matches.contains(target)
            {
                matches.push(target.clone());
            }
        }

        matches.sort();
        matches
    }

    /// 执行 slash 输入。
    ///
    /// `input` 是用户输入；`runtime` 是运行时依赖。
    pub fn execute(
        &self,
        input: &str,
        runtime: &mut SlashRuntime,
    ) -> Result<SlashAction, SlashError> {
        if runtime.cancelled {
            return Err(SlashError::Cancelled);
        }
        let started_at = Instant::now();
        let command = parse_slash_command(input)?;
        let resolved_name = self.resolve_name(&command.name);
        let resolved_command = SlashCommand {
            name: resolved_name,
            args: command.args,
            args_raw: command.args_raw,
            is_mcp: command.is_mcp,
            raw: command.raw,
        };
        if !self
            .commands
            .iter()
            .any(|name| name == &resolved_command.name)
        {
            return Err(SlashError::NotFound {
                name: resolved_command.name,
            });
        }
        let action = self.execute_command(resolved_command, runtime)?;
        if started_at.elapsed() > runtime.timeout {
            return Err(SlashError::TimedOut);
        }
        Ok(action)
    }

    /// 执行已解析命令。
    ///
    /// `command` 是结构化命令；`runtime` 是运行时。
    pub fn execute_command(
        &self,
        command: SlashCommand,
        runtime: &mut SlashRuntime,
    ) -> Result<SlashAction, SlashError> {
        if matches!(command.name.as_str(), "help" | "exit") && !command.args.is_empty() {
            return Err(SlashError::InvalidInput {
                reason: format!("/{} does not accept arguments", command.name),
            });
        }
        if command.name == "clear"
            && !command.args.is_empty()
            && command.args != ["confirm".to_string()]
            && command.args != ["--force".to_string()]
        {
            return Err(SlashError::InvalidInput {
                reason: "/clear accepts confirm or --force".into(),
            });
        }
        match command.name.as_str() {
            "help" => Ok(SlashAction::RenderText(self.render_help())),
            "add-dir" => self.run_host_command("add-dir", &command.args),
            "advisor" => self.run_host_command("advisor", &command.args),
            "doctor" => self.run_host_command("doctor", &command.args),
            "debug" => self.run_host_command("debug", &command.args),
            "stuck" => self.run_host_command("stuck", &command.args),
            "version" => self.run_host_command("version", &command.args),
            "mcp" => self.run_host_command("mcp", &command.args),
            "ide" => self.run_host_command("ide", &command.args),
            "plugin" => self.run_host_command("plugin", &command.args),
            "bridge" => self.run_host_command("bridge", &command.args),
            "remote-control" => self.run_host_command("bridge", &command.args),
            "clear" => Ok(SlashAction::Clear),
            "brief" => self.run_host_command("brief", &command.args),
            "exit" => Ok(SlashAction::Exit),
            "session" => self.run_host_command("session", &command.args),
            "config" => self.run_host_command("config", &command.args),
            "model" => self.run_host_command("model", &command.args),
            "theme" => self.run_host_command("theme", &command.args),
            "vim" => self.run_host_command("vim", &command.args),
            "compact" => self.run_host_command("compact", &command.args),
            "cost" => self.run_host_command("cost", &command.args),
            "extra-usage" => self.run_host_command("extra-usage", &command.args),
            "usage" => self.run_host_command("usage", &command.args),
            "insights" => self.run_host_command("insights", &command.args),
            "stats" => self.run_host_command("stats", &command.args),
            "status" => self.run_host_command("status", &command.args),
            "diff" => self.run_host_command("diff", &command.args),
            "memory" => self.run_host_command("memory", &command.args),
            "tasks" => self.run_host_command("tasks", &command.args),
            "auth" | "plan-execute" | "plan-resume" => {
                self.run_host_command(&command.name, &command.args)
            }
            "goal" | "compose" => self.run_host_command(&command.name, &command.args),
            "plan" => self.run_host_command("plan", &command.args),
            "context" => self.run_host_command("context", &command.args),
            "permissions" => self.run_host_command("permissions", &command.args),
            "hooks" => self.run_host_command("hooks", &command.args),
            "skills" => self.run_host_command("skills", &command.args),
            "files" => self.run_host_command("files", &command.args),
            "fork" => self.execute_fork_subagent(&command.args),
            "branch" => self.execute_branch(&command.args),
            "commit" => self.run_host_command("commit", &command.args),
            "commit-push-pr" => self.run_host_command("commit-push-pr", &command.args),
            "review" => self.run_host_command("review", &command.args),
            "simplify" => self.run_host_command("simplify", &command.args),
            "ultrareview" => self.run_host_command("ultrareview", &command.args),
            "pr-comments" => self.run_host_command("pr-comments", &command.args),
            "security-review" => self.run_host_command("security-review", &command.args),
            "resume" => self.execute_resume(&command.args, runtime),
            "import" => self.execute_import(&command.args),
            "rewind" => self.run_host_command("rewind", &command.args),
            "reward" => self.run_host_command("reward", &command.args),
            "export" => self.execute_export(&command.args),
            "copy" => self.run_host_command("copy", &command.args),
            "rename" => self.execute_rename(&command.args),
            "init" => self.run_host_command("init", &command.args),
            "init-verifiers" => self.run_host_command("init-verifiers", &command.args),
            "install-github-app" => self.run_host_command("install-github-app", &command.args),
            "install-slack-app" => self.run_host_command("install-slack-app", &command.args),
            "login" => self.run_host_command("login", &command.args),
            "logout" => self.run_host_command("logout", &command.args),
            "upgrade" => self.run_host_command("upgrade", &command.args),
            "feedback" => self.run_host_command("feedback", &command.args),
            "heapdump" => self.run_host_command("heapdump", &command.args),
            "agents" if command.args.is_empty() => Ok(SlashAction::OpenAgents),
            "agents" => self.run_host_command("agents", &command.args),
            "chrome" => self.run_host_command("chrome", &command.args),
            "desktop" => self.run_host_command("desktop", &command.args),
            "mobile" => self.run_host_command("mobile", &command.args),
            "buddy" => self.run_host_command("buddy", &command.args),
            "stickers" => self.run_host_command("stickers", &command.args),
            "keybindings" => self.run_host_command("keybindings", &command.args),
            "output-style" => self.run_host_command("output-style", &command.args),
            "effort" => self.run_host_command("effort", &command.args),
            "fast" => self.run_host_command("fast", &command.args),
            "color" => self.run_host_command("color", &command.args),
            "statusline" => self.run_host_command("statusline", &command.args),
            "release-notes" => self.run_host_command("release-notes", &command.args),
            "reload-plugins" => self.run_host_command("reload-plugins", &command.args),
            "remote-env" => self.run_host_command("remote-env", &command.args),
            "web-setup" => self.run_host_command("remote-setup", &command.args),
            "sandbox" => self.run_host_command("sandbox", &command.args),
            "terminal-setup" => self.run_host_command("terminal-setup", &command.args),
            "passes" => self.run_host_command("passes", &command.args),
            "rate-limit-options" => self.run_host_command("rate-limit-options", &command.args),
            "tag" => self.run_host_command("tag", &command.args),
            "privacy-settings" => self.run_host_command("privacy-settings", &command.args),
            "btw" => self.run_host_command("btw", &command.args),
            "voice" => self.run_host_command("voice", &command.args),
            name => Err(SlashError::NotFound {
                name: name.to_string(),
            }),
        }
    }

    fn render_help(&self) -> String {
        let mut lines = Vec::new();
        lines.push(t("slash.help.commandList"));
        lines.push(String::new());
        for info in self.list() {
            let alias_hint = if info.aliases.is_empty() {
                String::new()
            } else {
                format!(" ({})", info.aliases.join(", "))
            };
            lines.push(format!(
                "  /{:<15} {}{}",
                info.name, info.description, alias_hint
            ));
        }
        lines.join("\n")
    }

    fn run_host_command(&self, name: &str, args: &[String]) -> Result<SlashAction, SlashError> {
        Ok(SlashAction::RunHostCommand {
            name: name.to_string(),
            args: args.to_vec(),
        })
    }

    fn execute_resume(
        &self,
        args: &[String],
        runtime: &SlashRuntime,
    ) -> Result<SlashAction, SlashError> {
        match args {
            [id] => Ok(SlashAction::ResumeSession(id.clone())),
            [_, _, ..] => Err(SlashError::InvalidInput {
                reason: "resume requires one identifier or quoted path".into(),
            }),
            _ => Ok(SlashAction::RenderText(
                runtime
                    .sessions
                    .iter()
                    .map(|id| format!("session: {id}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            )),
        }
    }

    fn execute_import(&self, args: &[String]) -> Result<SlashAction, SlashError> {
        match args {
            [path] if !path.trim().is_empty() => Ok(SlashAction::ImportSession(path.clone())),
            _ => Err(SlashError::InvalidInput {
                reason: "/import requires exactly one bundle path".to_string(),
            }),
        }
    }

    fn execute_branch(&self, args: &[String]) -> Result<SlashAction, SlashError> {
        let title = args.join(" ").trim().to_string();
        Ok(SlashAction::BranchConversation(
            (!title.is_empty()).then_some(title),
        ))
    }

    fn execute_fork_subagent(&self, args: &[String]) -> Result<SlashAction, SlashError> {
        let directive = args.join(" ").trim().to_string();
        if directive.is_empty() {
            return Err(SlashError::InvalidInput {
                reason: t("slash.forkMissingDirective").to_string(),
            });
        }
        Ok(SlashAction::ForkSubagent(directive))
    }

    fn execute_rename(&self, args: &[String]) -> Result<SlashAction, SlashError> {
        Ok(SlashAction::RenameSession(
            args.join(" ").trim().to_string(),
        ))
    }

    fn execute_export(&self, args: &[String]) -> Result<SlashAction, SlashError> {
        match args {
            [path] if !path.trim().is_empty() => Ok(SlashAction::Export(Some(path.clone()))),
            [] => Ok(SlashAction::Export(None)),
            _ => Err(SlashError::InvalidInput {
                reason: "/export accepts one quoted output path".into(),
            }),
        }
    }
}

impl Default for SlashRegistry {
    fn default() -> Self {
        Self::with_builtin()
    }
}
