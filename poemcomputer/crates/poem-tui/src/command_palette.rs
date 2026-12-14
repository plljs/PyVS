//! 命令面板。
//!
//! 提供类似 VS Code 的命令面板，支持模糊搜索、快捷键显示。

use crate::{TextStyle, TuiColor, UiNode};

/// 命令条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandEntry {
    /// 命令 ID。
    pub id: String,
    /// 显示标签。
    pub label: String,
    /// 描述。
    pub description: Option<String>,
    /// 快捷键显示文本。
    pub keybinding: Option<String>,
    /// 分类。
    pub category: Option<String>,
    /// 是否可用。
    pub enabled: bool,
}

impl CommandEntry {
    /// 创建命令。
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            description: None,
            keybinding: None,
            category: None,
            enabled: true,
        }
    }

    /// 设置描述。
    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }

    /// 设置快捷键。
    pub fn with_keybinding(mut self, kb: impl Into<String>) -> Self {
        self.keybinding = Some(kb.into());
        self
    }

    /// 设置分类。
    pub fn with_category(mut self, cat: impl Into<String>) -> Self {
        self.category = Some(cat.into());
        self
    }

    /// 标记为禁用。
    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }
}

/// 命令面板状态。
#[derive(Debug, Clone, PartialEq)]
pub struct CommandPaletteState {
    /// 查询文本。
    pub query: String,
    /// 光标位置。
    pub cursor: usize,
    /// 所有命令。
    pub commands: Vec<CommandEntry>,
    /// 匹配结果索引。
    filtered_indices: Vec<usize>,
    /// 选中索引。
    pub selected: usize,
    /// 是否打开。
    pub open: bool,
    /// 已执行的命令 ID。
    pub executed: Option<String>,
}

impl CommandPaletteState {
    /// 创建命令面板。
    pub fn new(commands: Vec<CommandEntry>) -> Self {
        let indices: Vec<usize> = (0..commands.len()).collect();
        Self {
            query: String::new(),
            cursor: 0,
            commands,
            filtered_indices: indices,
            selected: 0,
            open: false,
            executed: None,
        }
    }

    /// 打开面板。
    pub fn open(&mut self) {
        self.open = true;
        self.query.clear();
        self.cursor = 0;
        self.selected = 0;
        self.executed = None;
        self.refilter();
    }

    /// 关闭面板。
    pub fn close(&mut self) {
        self.open = false;
        self.query.clear();
    }

    /// 输入字符。
    pub fn input_char(&mut self, ch: char) {
        self.query.insert(self.cursor, ch);
        self.cursor += 1;
        self.refilter();
    }

    /// 退格。
    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            let prev = self.query[..self.cursor]
                .char_indices()
                .next_back()
                .map(|(i, _)| i)
                .unwrap_or(0);
            self.query.replace_range(prev..self.cursor, "");
            self.cursor = prev;
            self.refilter();
        }
    }

    /// 重新过滤。
    fn refilter(&mut self) {
        if self.query.is_empty() {
            self.filtered_indices = (0..self.commands.len()).collect();
        } else {
            let query_lower = self.query.to_ascii_lowercase();
            let mut scored: Vec<(usize, i32)> = self
                .commands
                .iter()
                .enumerate()
                .filter(|(_, c)| c.enabled)
                .filter_map(|(i, cmd)| {
                    let label_lower = cmd.label.to_ascii_lowercase();
                    let score = if label_lower == query_lower {
                        100
                    } else if label_lower.starts_with(&query_lower) {
                        90
                    } else if label_lower.contains(&query_lower) {
                        70
                    } else if fuzzy_match(&query_lower, &label_lower) {
                        50
                    } else {
                        return None;
                    };
                    Some((i, score))
                })
                .collect();
            scored.sort_by(|a, b| b.1.cmp(&a.1));
            self.filtered_indices = scored.into_iter().map(|(i, _)| i).collect();
        }
        self.selected = self
            .selected
            .min(self.filtered_indices.len().saturating_sub(1));
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.filtered_indices.len() {
            self.selected += 1;
        }
    }

    /// 执行选中命令。
    pub fn execute(&mut self) {
        if let Some(&idx) = self.filtered_indices.get(self.selected) {
            self.executed = Some(self.commands[idx].id.clone());
            self.open = false;
        }
    }

    /// 获取选中的命令。
    pub fn selected_command(&self) -> Option<&CommandEntry> {
        self.filtered_indices
            .get(self.selected)
            .and_then(|&i| self.commands.get(i))
    }

    /// 过滤后的命令数。
    pub fn filtered_count(&self) -> usize {
        self.filtered_indices.len()
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &crate::KeyEvent) {
        if !self.open {
            return;
        }
        match event.code {
            crate::KeyCode::Escape => self.close(),
            crate::KeyCode::Up => self.move_up(),
            crate::KeyCode::Down => self.move_down(),
            crate::KeyCode::Enter => self.execute(),
            crate::KeyCode::Backspace => self.backspace(),
            crate::KeyCode::Char(ch) => self.input_char(ch),
            _ => {}
        }
    }

    /// 渲染命令面板。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();

        // 搜索框
        rows.push(UiNode::row(vec![
            UiNode::styled_text("❯ ", TextStyle::color(TuiColor::Suggestion)),
            UiNode::text(&self.query),
            UiNode::styled_text("█", TextStyle::dim()),
        ]));
        rows.push(UiNode::EmptyLine);

        // 命令列表
        if self.filtered_indices.is_empty() {
            rows.push(UiNode::styled_text(
                poem_i18n::t("input.noMatchingCommands"),
                TextStyle::dim(),
            ));
        } else {
            for (display_i, &cmd_i) in self.filtered_indices.iter().enumerate() {
                let cmd = &self.commands[cmd_i];
                let selected = display_i == self.selected;
                let prefix = if selected { "> " } else { "  " };
                let style = if selected {
                    TextStyle::color(TuiColor::Suggestion)
                } else if !cmd.enabled {
                    TextStyle::dim()
                } else {
                    TextStyle::default()
                };

                let mut parts = vec![
                    UiNode::styled_text(prefix, style.clone()),
                    UiNode::styled_text(&cmd.label, style),
                ];

                // 快捷键
                if let Some(kb) = &cmd.keybinding {
                    parts.push(UiNode::styled_text(format!("  {}", kb), TextStyle::dim()));
                }

                rows.push(UiNode::row(parts));

                // 描述（选中时）
                if selected && let Some(desc) = &cmd.description {
                    rows.push(UiNode::styled_text(
                        format!("    {}", desc),
                        TextStyle::dim(),
                    ));
                }
            }
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.b9a920cca8d0"),
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }
}

/// 简单模糊匹配。
fn fuzzy_match(query: &str, text: &str) -> bool {
    let mut qi = 0;
    let q_chars: Vec<char> = query.chars().collect();
    for ch in text.chars() {
        if qi < q_chars.len() && ch == q_chars[qi] {
            qi += 1;
        }
    }
    qi == q_chars.len()
}

/// 创建默认命令列表。
pub fn default_commands() -> Vec<CommandEntry> {
    let mut commands = vec![
        // ── 核心 / 导航 ──
        CommandEntry::new("help", "Help")
            .with_description("Show help and keybindings")
            .with_keybinding("Ctrl+H")
            .with_category("Core"),
        CommandEntry::new("settings", "Settings")
            .with_description("Open settings")
            .with_keybinding("Ctrl+,")
            .with_category("Core"),
        CommandEntry::new("config", "Edit Config")
            .with_description("Edit configuration file")
            .with_category("Core"),
        CommandEntry::new("clear", "Clear Screen")
            .with_description("Clear the conversation")
            .with_keybinding("Ctrl+L")
            .with_category("Core"),
        CommandEntry::new("exit", "Exit")
            .with_description("Exit the application")
            .with_keybinding("Ctrl+C")
            .with_category("Core"),
        CommandEntry::new("quit", "Quit")
            .with_description("Exit the application")
            .with_keybinding("Ctrl+C")
            .with_category("Core"),
        CommandEntry::new("resume", "Resume Session")
            .with_description("Resume a previous session")
            .with_category("Core"),
        CommandEntry::new("keybindings", "Keybindings")
            .with_description("View and edit keybindings")
            .with_category("Core"),
        // ── 模型 / 主题 ──
        CommandEntry::new("model", "Switch Model")
            .with_description("Change the AI model")
            .with_category("Model"),
        CommandEntry::new("theme", "Switch Theme")
            .with_description("Change the color theme")
            .with_category("Model"),
        CommandEntry::new("color", "Color Settings")
            .with_description("Configure color scheme")
            .with_category("Model"),
        CommandEntry::new("effort", "Effort Level")
            .with_description("Set reasoning effort level")
            .with_category("Model"),
        CommandEntry::new("fast", "Toggle Fast Mode")
            .with_description("Toggle fast response mode")
            .with_category("Model"),
        CommandEntry::new("think-back", "Think Back")
            .with_description("Review thinking process")
            .with_category("Model"),
        // ── 对话操作 ──
        CommandEntry::new("compact", "Compact Conversation")
            .with_description("Summarize and compact the conversation")
            .with_category("Conversation"),
        CommandEntry::new("export", "Export Conversation")
            .with_description("Export to clipboard or file")
            .with_category("Conversation"),
        CommandEntry::new("copy", "Copy Last Response")
            .with_description("Copy the last AI response to clipboard")
            .with_category("Conversation"),
        CommandEntry::new("rename", "Rename Session")
            .with_description("Rename the current session")
            .with_category("Conversation"),
        CommandEntry::new("tag", "Tag Session")
            .with_description("Add tags to current session")
            .with_category("Conversation"),
        CommandEntry::new("rewind", "Rewind Conversation")
            .with_description("Rewind to a previous point")
            .with_category("Conversation"),
        CommandEntry::new("plan", "Plan Mode")
            .with_description("Enter plan mode for complex tasks")
            .with_category("Conversation"),
        // ── 开发工具 ──
        CommandEntry::new("doctor", "Run Diagnostics")
            .with_description("Check system health")
            .with_category("Tools"),
        CommandEntry::new("diff", "View Diff")
            .with_description("View code changes")
            .with_category("Tools"),
        CommandEntry::new("review", "Code Review")
            .with_description("Review code changes")
            .with_category("Tools"),
        CommandEntry::new("branch", "Branch Management")
            .with_description("Manage git branches")
            .with_category("Tools"),
        CommandEntry::new("pr-comments", "PR Comments")
            .with_description("View pull request comments")
            .with_category("Tools"),
        CommandEntry::new("issue", "Issue Management")
            .with_description("Manage GitHub issues")
            .with_category("Tools"),
        CommandEntry::new("autofix-pr", "Auto-fix PR")
            .with_description("Automatically fix PR issues")
            .with_category("Tools"),
        CommandEntry::new("debug-tool-call", "Debug Tool Call")
            .with_description("Debug the last tool call")
            .with_category("Tools"),
        CommandEntry::new("files", "File Browser")
            .with_description("Browse project files")
            .with_category("Tools"),
        CommandEntry::new("add-dir", "Add Directory")
            .with_description("Add a directory to the workspace")
            .with_category("Tools"),
        CommandEntry::new("context", "Context Info")
            .with_description("Show current context information")
            .with_category("Tools"),
        CommandEntry::new("ctx_viz", "Context Visualization")
            .with_description("Visualize context usage")
            .with_category("Tools"),
        CommandEntry::new("memory", "Memory")
            .with_description("View and manage memory")
            .with_category("Tools"),
        // ── MCP / 插件 ──
        CommandEntry::new("mcp", "MCP Servers")
            .with_description("Manage MCP server connections")
            .with_category("MCP"),
        CommandEntry::new("chrome", "Chrome Integration")
            .with_description("Manage Chrome integration")
            .with_category("MCP"),
        CommandEntry::new("hooks", "Hooks")
            .with_description("Manage event hooks")
            .with_category("MCP"),
        CommandEntry::new("skills", "Skills")
            .with_description("View available skills")
            .with_category("MCP"),
        CommandEntry::new("plugin", "Plugins")
            .with_description("Manage plugins")
            .with_category("MCP"),
        CommandEntry::new("reload-plugins", "Reload Plugins")
            .with_description("Reload all plugins")
            .with_category("MCP"),
        // ── 权限 / 安全 ──
        CommandEntry::new("permissions", "Permission Settings")
            .with_description("Manage permission rules")
            .with_category("Security"),
        CommandEntry::new("sandbox", "Toggle Sandbox")
            .with_description("Toggle sandbox mode")
            .with_category("Security"),
        CommandEntry::new("privacy-settings", "Privacy Settings")
            .with_description("Configure privacy options")
            .with_category("Security"),
        // ── 统计 / 状态 ──
        CommandEntry::new("stats", "Statistics")
            .with_description("Show usage statistics")
            .with_category("Stats"),
        CommandEntry::new("status", "Status")
            .with_description("Show current status")
            .with_category("Stats"),
        CommandEntry::new("cost", "Cost Tracking")
            .with_description("Show cost breakdown")
            .with_category("Stats"),
        CommandEntry::new("usage", "Token Usage")
            .with_description("Show token usage details")
            .with_category("Stats"),
        CommandEntry::new("rate-limit-options", "Rate Limit Options")
            .with_description("Configure rate limiting")
            .with_category("Stats"),
        CommandEntry::new("reset-limits", "Reset Limits")
            .with_description("Reset rate limits")
            .with_category("Stats"),
        CommandEntry::new("extra-usage", "Extra Usage")
            .with_description("Show extra usage details")
            .with_category("Stats"),
        // ── Agent / 团队 ──
        CommandEntry::new("agents", "Agents")
            .with_description("Manage AI agents")
            .with_category("Agents"),
        CommandEntry::new("agents-platform", "Agents Platform")
            .with_description("Open agents platform")
            .with_category("Agents"),
        CommandEntry::new("tasks", "Task List")
            .with_description("View background tasks")
            .with_category("Agents"),
        CommandEntry::new("teleport", "Teleport")
            .with_description("Teleport to a different session")
            .with_category("Agents"),
        // ── UI / 外观 ──
        CommandEntry::new("vim", "Toggle Vim Mode")
            .with_description("Toggle vim keybindings")
            .with_category("UI"),
        CommandEntry::new("output-style", "Output Style")
            .with_description("Change output formatting style")
            .with_category("UI"),
        CommandEntry::new("desktop", "Desktop Mode")
            .with_description("Switch to desktop mode")
            .with_category("UI"),
        CommandEntry::new("mobile", "Mobile Mode")
            .with_description("Switch to mobile layout")
            .with_category("UI"),
        // ── 会话管理 ──
        CommandEntry::new("session", "Session Management")
            .with_description("Manage sessions")
            .with_category("Session"),
        CommandEntry::new("backfill-sessions", "Backfill Sessions")
            .with_description("Backfill session data")
            .with_category("Session"),
        // ── 外部集成 ──
        CommandEntry::new("login", "Login")
            .with_description("Log in to your account")
            .with_category("Account"),
        CommandEntry::new("logout", "Logout")
            .with_description("Log out of your account")
            .with_category("Account"),
        CommandEntry::new("upgrade", "Upgrade")
            .with_description("Check for updates")
            .with_category("Account"),
        CommandEntry::new("release-notes", "Release Notes")
            .with_description("View release notes")
            .with_category("Account"),
        // ── 调试 ──
        CommandEntry::new("heapdump", "Heap Dump")
            .with_description("Take a heap dump for debugging")
            .with_category("Debug"),
        CommandEntry::new("perf-issue", "Performance Issue")
            .with_description("Report a performance issue")
            .with_category("Debug"),
        CommandEntry::new("break-cache", "Break Cache")
            .with_description("Clear all caches")
            .with_category("Debug"),
        // ── 通知 ──
        CommandEntry::new("notifications", "Notifications")
            .with_description("View notifications")
            .with_category("Core"),
    ];
    commands.retain(|command| !is_legacy_external_build_eliminated_stub_command(&command.id));
    commands
}

/// 判断命令是否为旧 TS 外部构建会剔除的内部/占位入口。
///
/// `command` 是命令面板条目的 ID；返回值只覆盖 Rust CLI 已经明确拒绝执行的旧入口。
/// 这些命令在旧外部构建中不会作为普通用户可执行命令出现，TUI 面板也不应展示。
fn is_legacy_external_build_eliminated_stub_command(command: &str) -> bool {
    matches!(
        command,
        "agents-platform"
            | "ant-trace"
            | "autofix-pr"
            | "backfill-sessions"
            | "break-cache"
            | "bughunter"
            | "ctx_viz"
            | "debug-tool-call"
            | "env"
            | "good-poem"
            | "heapdump"
            | "issue"
            | "mock-limits"
            | "notifications"
            | "oauth-refresh"
            | "onboarding"
            | "output-style"
            | "perf-issue"
            | "rate-limit-options"
            | "reset-limits"
            | "share"
            | "summary"
            | "teleport"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_commands() -> Vec<CommandEntry> {
        vec![
            CommandEntry::new("help", "Help").with_keybinding("Ctrl+H"),
            CommandEntry::new("clear", "Clear Screen"),
            CommandEntry::new("model", "Switch Model"),
            CommandEntry::new("theme", "Switch Theme"),
            CommandEntry::new("quit", "Quit").with_keybinding("Ctrl+C"),
        ]
    }

    #[test]
    fn command_entry_builder() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let cmd = CommandEntry::new("test", "Test")
            .with_description("A test command")
            .with_keybinding("Ctrl+T")
            .with_category("General");
        assert_eq!(cmd.id, "test");
        assert_eq!(cmd.label, "Test");
        assert!(cmd.description.is_some());
        assert!(cmd.keybinding.is_some());
        assert!(cmd.enabled);
    }

    #[test]
    fn command_palette_open_close() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CommandPaletteState::new(sample_commands());
        assert!(!state.open);
        state.open();
        assert!(state.open);
        assert!(state.query.is_empty());
        state.close();
        assert!(!state.open);
    }

    #[test]
    fn command_palette_filter() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CommandPaletteState::new(sample_commands());
        state.open();
        state.input_char('h');
        // “h” 通过前缀匹配到“help”，也可能通过模糊匹配到其他项
        assert!(state.filtered_count() >= 1);
        // “help” 应是第一个匹配项（前缀匹配得分更高）
        assert_eq!(state.selected_command().unwrap().id, "help");
    }

    #[test]
    fn command_palette_fuzzy() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CommandPaletteState::new(sample_commands());
        state.open();
        state.input_char('s');
        state.input_char('w');
        // “Switch Model”和“Switch Theme”都匹配“sw”
        assert!(state.filtered_count() >= 2);
    }

    #[test]
    fn command_palette_navigation() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CommandPaletteState::new(sample_commands());
        state.open();
        assert_eq!(state.selected, 0);
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_up();
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn command_palette_execute() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CommandPaletteState::new(sample_commands());
        state.open();
        state.execute();
        assert_eq!(state.executed.as_deref(), Some("help"));
        assert!(!state.open);
    }

    #[test]
    fn command_palette_backspace() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CommandPaletteState::new(sample_commands());
        state.open();
        state.input_char('h');
        state.input_char('e');
        assert_eq!(state.query, "he");
        state.backspace();
        assert_eq!(state.query, "h");
    }

    #[test]
    fn command_palette_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CommandPaletteState::new(sample_commands());
        state.open();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Help"));
        assert!(output.contains("Clear Screen"));
    }

    #[test]
    fn command_palette_render_filtered() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CommandPaletteState::new(sample_commands());
        state.open();
        state.input_char('m');
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Switch Model"));
    }

    #[test]
    fn command_palette_disabled() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let cmds = vec![
            CommandEntry::new("a", "Active"),
            CommandEntry::new("d", "Disabled").disabled(),
        ];
        let mut state = CommandPaletteState::new(cmds);
        state.open();
        state.input_char('d');
        // 已禁用的命令不应出现在筛选结果中
        assert_eq!(state.filtered_count(), 0);
    }

    #[test]
    fn default_commands_exist() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let cmds = default_commands();
        assert!(cmds.len() >= 10);
        assert!(cmds.iter().any(|c| c.id == "help"));
        assert!(cmds.iter().any(|c| c.id == "quit"));
    }

    #[test]
    fn default_commands_hide_legacy_external_build_eliminated_stubs() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let cmds = default_commands();
        for command in [
            "agents-platform",
            "autofix-pr",
            "backfill-sessions",
            "break-cache",
            "ctx_viz",
            "debug-tool-call",
            "heapdump",
            "issue",
            "notifications",
            "onboarding",
            "output-style",
            "perf-issue",
            "rate-limit-options",
            "reset-limits",
            "share",
            "summary",
            "teleport",
        ] {
            assert!(
                !cmds.iter().any(|entry| entry.id == command),
                "legacy eliminated or hidden disabled command leaked into command palette: {command}"
            );
        }
    }

    #[test]
    fn default_commands_do_not_expose_non_ts_history_command() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let cmds = default_commands();
        assert!(
            !cmds.iter().any(|entry| entry.id == "history"),
            "TS default COMMANDS() has no /history slash command"
        );
    }

    #[test]
    fn default_commands_keep_migrated_external_command_names() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let cmds = default_commands();
        for command in [
            "add-dir",
            "chrome",
            "privacy-settings",
            "release-notes",
            "reload-plugins",
            "sandbox",
            "tag",
        ] {
            assert!(
                cmds.iter().any(|entry| entry.id == command),
                "migrated command was incorrectly filtered: {command}"
            );
        }
    }

    #[test]
    fn fuzzy_match_works() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert!(fuzzy_match("hlp", "help"));
        assert!(fuzzy_match("sw", "switch model"));
        assert!(fuzzy_match("sm", "switch model"));
        assert!(!fuzzy_match("xyz", "help"));
    }
}
