//! `/permissions list` 浏览器的数据与状态机（不含任何终端渲染）。
//!
//! 两个分区：权限预设（个人默认）、当前项目的终端命令规则与信任状态。
//! 键位语义：↑↓ 切换条目；Enter 进入详情；详情里 ←→ 切换“信任 / 不信任”（只对信任条目有效）；
//! Esc 回到上一层，列表层 Esc 关闭。
//!
//! 信任是逐项目的：只改当前项目自己的记录，不影响其它项目（见 `poem_config::workspace_trust`）。

use crate::permission_preset_commands::{PresetEntry, current_level, list_presets};
use poem_i18n::{t, t_with_params};
use poem_tui::text_width::{text_display_width, truncate_display_width, wrap_display_width};
use std::path::{Path, PathBuf};

/// 列表层最多同时显示的条目数；再多就随光标滚动。
const MAX_VISIBLE_ENTRIES: usize = 6;
/// 太窄的终端也要能用：渲染宽度的下限。
const MIN_RENDER_WIDTH: usize = 20;

/// 按显示宽度截断，超出时以 `…` 结尾（宽字符安全）。
fn ellipsize(text: &str, width: usize) -> String {
    if text_display_width(text) <= width {
        return text.to_string();
    }
    if width <= 1 {
        return "…".chars().take(width).collect();
    }
    format!("{}…", truncate_display_width(text, width - 1))
}

/// 把 `前缀 + 内容` 按宽度折行；续行缩进到前缀宽度，保证对齐。
fn wrap_with_prefix(prefix: &str, text: &str, width: usize) -> Vec<String> {
    let indent = " ".repeat(text_display_width(prefix));
    let body_width = width.saturating_sub(text_display_width(prefix)).max(1);
    let wrapped = wrap_display_width(text, body_width);
    if wrapped.is_empty() {
        return vec![prefix.trim_end().to_string()];
    }
    wrapped
        .into_iter()
        .enumerate()
        .map(|(index, line)| {
            format!(
                "{}{line}",
                if index == 0 { prefix } else { indent.as_str() }
            )
        })
        .collect()
}

/// 终端工具名（与 GUI 保持同一口径）。
fn terminal_name_for_tool(tool: &str) -> Option<&'static str> {
    match tool.to_ascii_lowercase().as_str() {
        "bash" => Some("Bash"),
        "powershell" => Some("PowerShell"),
        "cmd" => Some("cmd"),
        _ => None,
    }
}

/// 一条终端命令规则。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalRuleEntry {
    pub terminal: String,
    pub pattern: String,
    /// `allow` / `ask` / `deny`。
    pub behavior: String,
}

/// 浏览器里的一个条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserEntry {
    Preset {
        entry: PresetEntry,
        current: bool,
    },
    Rule(TerminalRuleEntry),
    /// 当前项目的信任状态；`trusted` 为界面上选中的值。
    Trust,
}

/// 浏览器当前所在层级。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserLevel {
    List,
    Detail,
}

/// 状态机。
#[derive(Debug, Clone)]
pub struct PermissionBrowser {
    pub entries: Vec<BrowserEntry>,
    pub cursor: usize,
    pub level: BrowserLevel,
    pub workspace: PathBuf,
    /// 当前项目是否已信任（真实状态，来自配置）。
    pub trusted: bool,
    /// 信任是否直接记录在本项目上；`false` 且已信任表示继承。
    pub trust_direct: bool,
    pub trust_inherited_from: Option<String>,
    /// 详情页里 ←→ 选中的目标：`true` 信任，`false` 不信任。只有按 Enter 才会真正写入。
    pub trust_choice: bool,
    /// 最近一次操作的提示（成功/失败文案）。
    pub notice: Option<String>,
    pub closed: bool,
    /// 个人默认设置文件，用于重新读取。
    user_settings: PathBuf,
    /// 全局信任配置文件。
    trust_config: PathBuf,
}

/// 浏览器按键（与具体终端库解耦，便于测试）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserKey {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Escape,
}

/// 读取项目终端规则：`permissions.{allow,ask,deny}` 里工具为终端、且带命令模式的条目。
pub fn read_terminal_rules(settings_file: &Path) -> Vec<TerminalRuleEntry> {
    let Ok(raw) = std::fs::read_to_string(settings_file) else {
        return Vec::new();
    };
    let Ok(root) = poem_config::loader::decode_settings_overlay(&raw) else {
        return Vec::new();
    };
    let mut rules = Vec::new();
    for behavior in ["allow", "ask", "deny"] {
        let Some(items) = root
            .get("permissions")
            .and_then(|permissions| permissions.get(behavior))
            .and_then(serde_json::Value::as_array)
        else {
            continue;
        };
        for item in items.iter().filter_map(serde_json::Value::as_str) {
            let item = item.trim();
            let Some(open) = item.find('(') else { continue };
            if open == 0 || !item.ends_with(')') {
                continue;
            }
            let Some(terminal) = terminal_name_for_tool(item[..open].trim()) else {
                continue;
            };
            let pattern = item[open + 1..item.len() - 1].trim();
            if pattern.is_empty() {
                continue;
            }
            let entry = TerminalRuleEntry {
                terminal: terminal.to_string(),
                pattern: pattern.to_string(),
                behavior: behavior.to_string(),
            };
            if !rules.contains(&entry) {
                rules.push(entry);
            }
        }
    }
    rules
}

impl PermissionBrowser {
    /// 读取预设、当前项目规则和信任状态。读取失败的部分按空处理，不会让浏览器打不开。
    pub fn load(workspace: &Path, user_settings: &Path, trust_config: &Path) -> Self {
        let mut browser = Self {
            entries: Vec::new(),
            cursor: 0,
            level: BrowserLevel::List,
            workspace: workspace.to_path_buf(),
            trusted: false,
            trust_direct: false,
            trust_inherited_from: None,
            trust_choice: false,
            notice: None,
            closed: false,
            user_settings: user_settings.to_path_buf(),
            trust_config: trust_config.to_path_buf(),
        };
        browser.reload();
        browser
    }

    fn reload(&mut self) {
        let level = current_level(&self.user_settings).ok().flatten();
        let mut entries: Vec<BrowserEntry> = list_presets(&self.user_settings)
            .into_iter()
            .map(|entry| {
                let current = level.as_deref() == Some(entry.id.as_str());
                BrowserEntry::Preset { entry, current }
            })
            .collect();
        let rules_file = poem_config::loader::editable_local_settings_path(&self.workspace);
        entries.extend(
            read_terminal_rules(&rules_file)
                .into_iter()
                .map(BrowserEntry::Rule),
        );
        entries.push(BrowserEntry::Trust);
        self.entries = entries;
        self.cursor = self.cursor.min(self.entries.len().saturating_sub(1));
        let state = poem_config::workspace_trust::workspace_trust_state_at(
            &self.workspace,
            &self.trust_config,
        )
        .unwrap_or(poem_config::workspace_trust::WorkspaceTrustState {
            trusted: false,
            direct: false,
            inherited_from: None,
            revoked: false,
        });
        self.trusted = state.trusted;
        self.trust_direct = state.direct;
        self.trust_inherited_from = state.inherited_from;
        self.trust_choice = state.trusted;
    }

    pub fn selected(&self) -> Option<&BrowserEntry> {
        self.entries.get(self.cursor)
    }

    /// 处理一个按键。写入信任只发生在“详情页里选中的值与当前不同时按 Enter”。
    pub fn handle_key(&mut self, key: BrowserKey) {
        match (self.level, key) {
            (BrowserLevel::List, BrowserKey::Up) => self.cursor = self.cursor.saturating_sub(1),
            (BrowserLevel::List, BrowserKey::Down) => {
                self.cursor = (self.cursor + 1).min(self.entries.len().saturating_sub(1));
            }
            (BrowserLevel::List, BrowserKey::Enter) => {
                if self.selected().is_some() {
                    self.level = BrowserLevel::Detail;
                    self.notice = None;
                    self.trust_choice = self.trusted;
                }
            }
            (BrowserLevel::List, BrowserKey::Escape) => self.closed = true,
            (BrowserLevel::Detail, BrowserKey::Escape) => {
                self.level = BrowserLevel::List;
                self.notice = None;
            }
            // 详情页上下仍可在条目之间切换，不必退回列表。
            (BrowserLevel::Detail, BrowserKey::Up) => {
                self.cursor = self.cursor.saturating_sub(1);
                self.trust_choice = self.trusted;
                self.notice = None;
            }
            (BrowserLevel::Detail, BrowserKey::Down) => {
                self.cursor = (self.cursor + 1).min(self.entries.len().saturating_sub(1));
                self.trust_choice = self.trusted;
                self.notice = None;
            }
            (BrowserLevel::Detail, BrowserKey::Left | BrowserKey::Right) => {
                if matches!(self.selected(), Some(BrowserEntry::Trust)) {
                    self.trust_choice = key == BrowserKey::Left;
                }
            }
            (BrowserLevel::Detail, BrowserKey::Enter) => self.apply_detail(),
            (BrowserLevel::List, BrowserKey::Left | BrowserKey::Right) => {}
        }
    }

    fn apply_detail(&mut self) {
        match self.selected().cloned() {
            Some(BrowserEntry::Trust) => {
                if self.trust_choice == self.trusted {
                    self.notice = Some(if self.trusted {
                        t("cli.permissionBrowser.alreadyTrusted")
                    } else {
                        t("cli.permissionBrowser.alreadyUntrusted")
                    });
                    return;
                }
                let result = if self.trust_choice {
                    poem_config::workspace_trust::trust_workspace_at(
                        &self.workspace,
                        &self.trust_config,
                    )
                } else {
                    poem_config::workspace_trust::untrust_workspace_at(
                        &self.workspace,
                        &self.trust_config,
                    )
                };
                match result {
                    Ok(()) => {
                        poem_config::clear_global_cache();
                        self.reload();
                        self.notice = Some(if self.trusted {
                            t("cli.permissionBrowser.projectTrusted")
                        } else {
                            t("cli.permissionBrowser.projectUntrusted")
                        });
                    }
                    Err(error) => {
                        self.trust_choice = self.trusted;
                        self.notice = Some(t_with_params(
                            "cli.permissionBrowser.trustChangeFailed",
                            &[("error", &error.to_string())],
                        ));
                    }
                }
            }
            // 预设和规则的详情是只读的；切换预设请用 `/permissions preset <id>`。
            Some(BrowserEntry::Preset { .. }) => {
                self.notice = Some(t("cli.permissionBrowser.presetReadOnly"));
            }
            Some(BrowserEntry::Rule(_)) => {
                self.notice = Some(t("cli.permissionBrowser.ruleReadOnly"));
            }
            None => {}
        }
    }

    /// 渲染成纯文本行（弹窗直接使用）。
    ///
    /// 列表层：最多 `MAX_VISIBLE_ENTRIES` 条，随光标滚动，每行按宽度截断；
    /// 详情层：不截断，长内容按宽度折行，完整可读。
    /// `height` 是弹窗可用的最大行数；太矮时保留标题和提示，只裁中间内容。
    pub fn render_lines(&self, width: usize, height: usize) -> Vec<String> {
        let width = width.max(MIN_RENDER_WIDTH);
        let mut lines = Vec::new();
        match self.level {
            BrowserLevel::List => {
                lines.push(ellipsize(&t("cli.permissionBrowser.listHeader"), width));
                lines.extend(self.render_list_window(width));
            }
            BrowserLevel::Detail => {
                lines.push(ellipsize(&t("cli.permissionBrowser.detailHeader"), width));
                if let Some(entry) = self.selected() {
                    lines.extend(self.detail(entry, width));
                }
            }
        }
        let mut notice_lines = Vec::new();
        if let Some(notice) = &self.notice {
            notice_lines.extend(wrap_with_prefix("", notice, width));
        }
        let height = height.max(4);
        if lines.len() + notice_lines.len() > height {
            let keep_notice = notice_lines.len().min(2);
            let keep_head = height.saturating_sub(keep_notice + 1).max(1);
            lines.truncate(keep_head);
            lines.push(ellipsize(
                &t("cli.permissionBrowser.terminalTooShort"),
                width,
            ));
            lines.extend(notice_lines.into_iter().take(keep_notice));
            return lines;
        }
        lines.extend(notice_lines);
        lines
    }

    /// 列表窗口：光标始终在可见范围内，上下提示还有多少项。
    fn render_list_window(&self, width: usize) -> Vec<String> {
        let total = self.entries.len();
        let visible = MAX_VISIBLE_ENTRIES.min(total.max(1));
        let start = if self.cursor < visible {
            0
        } else {
            (self.cursor + 1 - visible).min(total.saturating_sub(visible))
        };
        let end = (start + visible).min(total);
        let mut lines = Vec::new();
        if start > 0 {
            let count = start.to_string();
            lines.push(ellipsize(
                &format!(
                    "  ↑ {}",
                    t_with_params("cli.permissionBrowser.moreAbove", &[("count", &count)])
                ),
                width,
            ));
        }
        let mut section = String::new();
        for index in start..end {
            let entry = &self.entries[index];
            let head = match entry {
                BrowserEntry::Preset { .. } => t("cli.permissionBrowser.presetsSection"),
                BrowserEntry::Rule(_) => t("cli.permissionBrowser.rulesSection"),
                BrowserEntry::Trust => t("cli.permissionBrowser.trustSection"),
            };
            if head != section {
                section = head.clone();
                lines.push(ellipsize(&head, width));
            }
            let marker = if index == self.cursor { "❯" } else { " " };
            lines.push(ellipsize(
                &format!("  {marker} {}", self.summary(entry)),
                width,
            ));
        }
        if end < total {
            let count = (total - end).to_string();
            lines.push(ellipsize(
                &format!(
                    "  ↓ {}",
                    t_with_params("cli.permissionBrowser.moreBelow", &[("count", &count)])
                ),
                width,
            ));
        }
        if !self
            .entries
            .iter()
            .any(|entry| matches!(entry, BrowserEntry::Rule(_)))
            && end == total
        {
            lines.push(ellipsize(&t("cli.permissionBrowser.noRules"), width));
        }
        lines.push(ellipsize(
            &format!("  {}/{}", self.cursor + 1, total),
            width,
        ));
        lines
    }

    /// 把当前状态映射成与权限询问同款的面板模型（`poem_tui::render_permission_panel` 绘制）。
    ///
    /// 列表层最多显示 `MAX_VISIBLE_ENTRIES` 条并随光标滚动；详情层字段不截断，由面板折行。
    pub fn to_panel_model(&self) -> poem_tui::PanelModel {
        use poem_tui::{PanelChoice, PanelField, PanelModel, PanelRow};
        let title = t("cli.permissionBrowser.title");
        let subtitle = Some(t("cli.permissionBrowser.subtitle"));
        let total = self.entries.len();
        match self.level {
            BrowserLevel::List => {
                let visible = MAX_VISIBLE_ENTRIES.min(total.max(1));
                let start = if self.cursor < visible {
                    0
                } else {
                    (self.cursor + 1 - visible).min(total.saturating_sub(visible))
                };
                let end = (start + visible).min(total);
                let mut rows = Vec::new();
                let mut section = String::new();
                for index in start..end {
                    let entry = &self.entries[index];
                    let head = match entry {
                        BrowserEntry::Preset { .. } => t("cli.permissionBrowser.presetsSection"),
                        BrowserEntry::Rule(_) => t("cli.permissionBrowser.rulesSection"),
                        BrowserEntry::Trust => t("cli.permissionBrowser.trustSection"),
                    };
                    let section_title = if head != section {
                        section = head.clone();
                        Some(head)
                    } else {
                        None
                    };
                    let (label, trailing, current) = match entry {
                        BrowserEntry::Preset { entry, current } => (
                            format!("{}  {}", entry.id, entry.name),
                            Some(entry.level.clone()),
                            *current,
                        ),
                        BrowserEntry::Rule(rule) => (
                            format!("{} {}", rule.terminal, rule.pattern),
                            Some(rule.behavior.clone()),
                            false,
                        ),
                        BrowserEntry::Trust => (
                            self.workspace.display().to_string(),
                            Some(self.trust_label()),
                            false,
                        ),
                    };
                    rows.push(PanelRow {
                        section: section_title,
                        label,
                        trailing,
                        selected: index == self.cursor,
                        current,
                    });
                }
                PanelModel {
                    title,
                    subtitle,
                    rows,
                    more_above: start,
                    more_below: total - end,
                    fields: Vec::new(),
                    choice: None,
                    notice: self.notice.clone(),
                    footer: t("cli.permissionBrowser.listFooter"),
                    position: Some(format!("{}/{}", self.cursor + 1, total)),
                }
            }
            BrowserLevel::Detail => {
                let mut fields = Vec::new();
                let mut choice = None;
                match self.selected() {
                    Some(BrowserEntry::Preset { entry, current }) => {
                        fields.push(PanelField {
                            label: t("cli.permissionBrowser.labelPreset"),
                            value: entry.name.clone(),
                        });
                        fields.push(PanelField {
                            label: t("cli.permissionBrowser.labelId"),
                            value: entry.id.clone(),
                        });
                        fields.push(PanelField {
                            label: t("cli.permissionBrowser.labelLevel"),
                            value: entry.level.clone(),
                        });
                        fields.push(PanelField {
                            label: t("permission.current"),
                            value: if *current {
                                t("cli.permissionBrowser.valueYes")
                            } else {
                                t("cli.permissionBrowser.valueNo")
                            },
                        });
                        fields.push(PanelField {
                            label: t("cli.permissionBrowser.labelNote"),
                            value: t("cli.permissionBrowser.presetNote"),
                        });
                    }
                    Some(BrowserEntry::Rule(rule)) => {
                        fields.push(PanelField {
                            label: t("cli.permissionBrowser.labelTerminal"),
                            value: rule.terminal.clone(),
                        });
                        fields.push(PanelField {
                            label: t("structured.pattern"),
                            value: rule.pattern.clone(),
                        });
                        fields.push(PanelField {
                            label: t("structured.behavior"),
                            value: rule.behavior.clone(),
                        });
                        fields.push(PanelField {
                            label: t("search.scope"),
                            value: t("cli.permissionBrowser.scopeProjectOnly"),
                        });
                    }
                    Some(BrowserEntry::Trust) => {
                        fields.push(PanelField {
                            label: t("skills.sourceProject"),
                            value: self.workspace.display().to_string(),
                        });
                        fields.push(PanelField {
                            label: t("structured.status"),
                            value: self.trust_label(),
                        });
                        fields.push(PanelField {
                            label: t("cli.permissionBrowser.labelNote"),
                            value: t("cli.permissionBrowser.trustNote"),
                        });
                        choice = Some(PanelChoice {
                            label: t("cli.permissionBrowser.labelChoose"),
                            options: vec![
                                t("tui.status.permission.trust"),
                                t("permission.editor.untrustProject"),
                            ],
                            selected: if self.trust_choice { 0 } else { 1 },
                        });
                    }
                    None => {}
                }
                PanelModel {
                    title,
                    subtitle: None,
                    rows: Vec::new(),
                    more_above: 0,
                    more_below: 0,
                    fields,
                    choice,
                    notice: self.notice.clone(),
                    footer: t("cli.permissionBrowser.detailFooter"),
                    position: Some(format!("{}/{}", self.cursor + 1, total)),
                }
            }
        }
    }

    fn summary(&self, entry: &BrowserEntry) -> String {
        match entry {
            BrowserEntry::Preset { entry, current } => {
                format!(
                    "{}{}  [{}]  {}",
                    if *current { "* " } else { "  " },
                    entry.id,
                    entry.level,
                    entry.name
                )
            }
            BrowserEntry::Rule(rule) => format!(
                "{:<10} {:<5} {}",
                rule.terminal, rule.behavior, rule.pattern
            ),
            BrowserEntry::Trust => format!("{}  {}", self.workspace.display(), self.trust_label()),
        }
    }

    fn trust_label(&self) -> String {
        if !self.trusted {
            t("cli.permissionBrowser.trustUntrusted")
        } else if self.trust_direct {
            t("cli.permissionBrowser.trustTrusted")
        } else {
            let parent = match self.trust_inherited_from.as_deref() {
                Some(parent) => parent.to_string(),
                None => t("cli.permissionBrowser.parentFallback"),
            };
            t_with_params("cli.permissionBrowser.trustInherited", &[("from", &parent)])
        }
    }

    fn detail(&self, entry: &BrowserEntry, width: usize) -> Vec<String> {
        let mut lines = Vec::new();
        let mut field = |label: &str, value: &str| {
            let shown = if label.is_empty() {
                String::new()
            } else {
                format!("{label}:")
            };
            lines.extend(wrap_with_prefix(&format!("{shown:<9} "), value, width));
        };
        match entry {
            BrowserEntry::Preset { entry, current } => {
                field(&t("cli.permissionBrowser.labelPreset"), &entry.name);
                field(&t("cli.permissionBrowser.labelId"), &entry.id);
                field(&t("cli.permissionBrowser.labelLevel"), &entry.level);
                field(
                    &t("permission.current"),
                    &if *current {
                        t("cli.permissionBrowser.valueYes")
                    } else {
                        t("cli.permissionBrowser.valueNo")
                    },
                );
                field("", &t("cli.permissionBrowser.presetNote"));
            }
            BrowserEntry::Rule(rule) => {
                field(&t("cli.permissionBrowser.labelTerminal"), &rule.terminal);
                field(&t("structured.pattern"), &rule.pattern);
                field(&t("structured.behavior"), &rule.behavior);
                field(
                    &t("search.scope"),
                    &t("cli.permissionBrowser.scopeProjectOnly"),
                );
            }
            BrowserEntry::Trust => {
                let choice = |label: &str, selected: bool| {
                    if selected {
                        format!("[{label}]")
                    } else {
                        format!(" {label} ")
                    }
                };
                field(
                    &t("skills.sourceProject"),
                    &self.workspace.display().to_string(),
                );
                field(&t("structured.status"), &self.trust_label());
                field(
                    &t("cli.permissionBrowser.labelChoose"),
                    &format!(
                        "{}  {}",
                        choice(&t("tui.status.permission.trust"), self.trust_choice),
                        choice(&t("permission.editor.untrustProject"), !self.trust_choice)
                    ),
                );
                field(
                    &t("cli.permissionBrowser.labelNote"),
                    &t("cli.permissionBrowser.trustNote"),
                );
            }
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        _dir: tempfile::TempDir,
        workspace: PathBuf,
        user_settings: PathBuf,
        trust_config: PathBuf,
    }

    fn fixture(rules: &str) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("proj");
        std::fs::create_dir_all(workspace.join(".poem")).unwrap();
        // editable_local_settings_path 需要能发现项目配置。
        std::fs::write(workspace.join(".poem/settings.json"), "{}").unwrap();
        std::fs::write(workspace.join(".poem/settings.local.json"), rules).unwrap();
        let user_settings = dir.path().join("user.json");
        std::fs::write(
            &user_settings,
            r#"{"sandbox":{"permissionPreset":"risk_only"}}"#,
        )
        .unwrap();
        let trust_config = dir.path().join(".poem.json");
        Fixture {
            workspace,
            user_settings,
            trust_config,
            _dir: dir,
        }
    }

    const RULES: &str = r#"{"permissions":{"allow":["Bash(npm run:*)","Read(src/**)"],"ask":["PowerShell(Get-ChildItem:*)"],"deny":["Bash(rm:*)"]}}"#;

    #[test]
    fn lists_presets_current_terminal_rules_and_trust_entry() {
        let f = fixture(RULES);
        let browser = PermissionBrowser::load(&f.workspace, &f.user_settings, &f.trust_config);
        let presets = browser
            .entries
            .iter()
            .filter(|e| matches!(e, BrowserEntry::Preset { .. }))
            .count();
        let rules: Vec<_> = browser
            .entries
            .iter()
            .filter_map(|e| match e {
                BrowserEntry::Rule(r) => Some(r),
                _ => None,
            })
            .collect();
        assert_eq!(presets, 3);
        assert_eq!(rules.len(), 3, "只列终端规则，Read(src/**) 不算: {rules:?}");
        assert!(
            rules
                .iter()
                .any(|r| r.terminal == "Bash" && r.pattern == "npm run:*" && r.behavior == "allow")
        );
        assert!(
            rules
                .iter()
                .any(|r| r.terminal == "PowerShell" && r.behavior == "ask")
        );
        assert!(
            rules
                .iter()
                .any(|r| r.pattern == "rm:*" && r.behavior == "deny")
        );
        assert!(matches!(browser.entries.last(), Some(BrowserEntry::Trust)));
        let current: Vec<_> = browser
            .entries
            .iter()
            .filter_map(|e| match e {
                BrowserEntry::Preset {
                    entry,
                    current: true,
                } => Some(entry.id.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(current, vec!["risk_only"]);
        assert!(!browser.trusted);
    }

    #[test]
    fn up_down_move_enter_opens_detail_and_escape_steps_back_then_closes() {
        let f = fixture(RULES);
        let mut b = PermissionBrowser::load(&f.workspace, &f.user_settings, &f.trust_config);
        b.handle_key(BrowserKey::Up);
        assert_eq!(b.cursor, 0, "不会越过顶端");
        b.handle_key(BrowserKey::Down);
        assert_eq!(b.cursor, 1);
        for _ in 0..50 {
            b.handle_key(BrowserKey::Down);
        }
        assert_eq!(b.cursor, b.entries.len() - 1, "不会越过底端");
        b.handle_key(BrowserKey::Enter);
        assert_eq!(b.level, BrowserLevel::Detail);
        b.handle_key(BrowserKey::Escape);
        assert_eq!(b.level, BrowserLevel::List);
        assert!(!b.closed, "详情页 Esc 只回到列表，不关闭");
        b.handle_key(BrowserKey::Escape);
        assert!(b.closed);
    }

    #[test]
    fn left_right_only_choose_and_nothing_is_written_until_enter() {
        let f = fixture(RULES);
        let mut b = PermissionBrowser::load(&f.workspace, &f.user_settings, &f.trust_config);
        b.cursor = b.entries.len() - 1;
        b.handle_key(BrowserKey::Enter);
        b.handle_key(BrowserKey::Left);
        assert!(b.trust_choice);
        assert!(!b.trusted, "仅选择，不写入");
        assert!(!f.trust_config.exists(), "按 Enter 前不能创建/修改信任文件");
        b.handle_key(BrowserKey::Right);
        assert!(!b.trust_choice);
        // 选择与当前一致时 Enter 不写任何东西。
        b.handle_key(BrowserKey::Enter);
        assert!(!f.trust_config.exists());
    }

    #[test]
    fn enter_applies_trust_then_untrust_for_this_project_only() {
        let f = fixture(RULES);
        let sibling = f.workspace.parent().unwrap().join("sibling");
        let mut b = PermissionBrowser::load(&f.workspace, &f.user_settings, &f.trust_config);
        b.cursor = b.entries.len() - 1;
        b.handle_key(BrowserKey::Enter);
        b.handle_key(BrowserKey::Left);
        b.handle_key(BrowserKey::Enter);
        assert!(b.trusted);
        assert!(
            poem_config::workspace_trust::is_workspace_trusted_at(&f.workspace, &f.trust_config)
                .unwrap()
        );
        assert!(
            !poem_config::workspace_trust::is_workspace_trusted_at(&sibling, &f.trust_config)
                .unwrap()
        );
        b.handle_key(BrowserKey::Right);
        b.handle_key(BrowserKey::Enter);
        assert!(!b.trusted);
        assert!(
            !poem_config::workspace_trust::is_workspace_trusted_at(&f.workspace, &f.trust_config)
                .unwrap()
        );
        assert!(b.notice.as_deref().is_some_and(|n| n.contains("untrusted")));
    }

    #[test]
    fn left_right_do_nothing_on_read_only_entries_and_up_down_work_in_detail() {
        let f = fixture(RULES);
        let mut b = PermissionBrowser::load(&f.workspace, &f.user_settings, &f.trust_config);
        b.handle_key(BrowserKey::Enter);
        let before = b.trust_choice;
        b.handle_key(BrowserKey::Right);
        b.handle_key(BrowserKey::Left);
        assert_eq!(b.trust_choice, before);
        b.handle_key(BrowserKey::Enter);
        assert!(b.notice.as_deref().is_some_and(|n| n.contains("Read-only")));
        b.handle_key(BrowserKey::Down);
        assert_eq!(b.cursor, 1);
        assert_eq!(b.level, BrowserLevel::Detail);
        assert!(b.notice.is_none(), "切换条目后清掉旧提示");
    }

    #[test]
    fn render_marks_cursor_and_shows_choice_in_trust_detail() {
        let f = fixture(RULES);
        let mut b = PermissionBrowser::load(&f.workspace, &f.user_settings, &f.trust_config);
        let list = b.render_lines(100, 40).join("\n");
        assert!(
            list.contains("❯") && list.contains("Presets") && list.contains("Terminal rules"),
            "{list}"
        );
        assert!(
            !list.contains("Project trust"),
            "窗口只显示 6 条，首项时看不到末尾的信任分区: {list}"
        );
        b.cursor = b.entries.len() - 1;
        assert!(
            b.render_lines(100, 40).join("\n").contains("Project trust"),
            "滚到末尾后能看到信任分区"
        );
        b.handle_key(BrowserKey::Enter);
        let detail = b.render_lines(100, 40).join("\n");
        assert!(
            detail.contains("[Untrust]") && detail.contains(" Trust "),
            "{detail}"
        );
        b.handle_key(BrowserKey::Left);
        assert!(b.render_lines(100, 40).join("\n").contains("[Trust]"));
    }

    #[test]
    fn inherited_trust_is_labelled_and_untrust_blocks_inheritance() {
        let f = fixture("{}");
        let parent = f.workspace.parent().unwrap().to_path_buf();
        poem_config::workspace_trust::trust_workspace_at(&parent, &f.trust_config).unwrap();
        let mut b = PermissionBrowser::load(&f.workspace, &f.user_settings, &f.trust_config);
        assert!(b.trusted && !b.trust_direct);
        b.cursor = b.entries.len() - 1;
        assert!(b.render_lines(100, 40).join("\n").contains("inherited"));
        b.handle_key(BrowserKey::Enter);
        b.handle_key(BrowserKey::Right);
        b.handle_key(BrowserKey::Enter);
        assert!(!b.trusted, "取消后不再继承父目录");
        assert!(
            poem_config::workspace_trust::is_workspace_trusted_at(&parent, &f.trust_config)
                .unwrap(),
            "父目录不受影响"
        );
    }

    #[test]
    fn empty_rules_still_open_and_show_none() {
        let f = fixture("{}");
        let b = PermissionBrowser::load(&f.workspace, &f.user_settings, &f.trust_config);
        assert!(b.render_lines(100, 40).join("\n").contains("(none)"));
    }

    fn many_rules(n: usize) -> String {
        let items: Vec<String> = (0..n).map(|i| format!("\"Bash(cmd{i}:*)\"")).collect();
        format!("{{\"permissions\":{{\"allow\":[{}]}}}}", items.join(","))
    }

    #[test]
    fn list_shows_a_small_window_and_scrolls_with_the_cursor() {
        let f = fixture(&many_rules(30));
        let mut b = PermissionBrowser::load(&f.workspace, &f.user_settings, &f.trust_config);
        let item_rows = |b: &PermissionBrowser| {
            b.render_lines(80, 40)
                .into_iter()
                .filter(|l| l.starts_with("  ❯ ") || l.starts_with("    "))
                .filter(|l| {
                    l.contains("Bash")
                        || l.contains("risk_only")
                        || l.contains("ask_external")
                        || l.contains("full_access")
                })
                .count()
        };
        assert!(
            item_rows(&b) <= MAX_VISIBLE_ENTRIES,
            "一次最多显示 {MAX_VISIBLE_ENTRIES} 条"
        );
        let first = b.render_lines(80, 40).join("\n");
        assert!(
            first.contains("more below") && !first.contains("more above"),
            "{first}"
        );
        for _ in 0..12 {
            b.handle_key(BrowserKey::Down);
        }
        let mid = b.render_lines(80, 40).join("\n");
        assert!(
            mid.contains("more above") && mid.contains("more below"),
            "{mid}"
        );
        let cursor_line = mid
            .lines()
            .find(|l| l.contains("❯"))
            .expect("光标行必须在可见窗口内");
        assert!(
            cursor_line.contains("cmd9"),
            "第 13 条是 cmd9（前面有 3 个预设）: {cursor_line}"
        );
        for _ in 0..200 {
            b.handle_key(BrowserKey::Down);
        }
        let end = b.render_lines(80, 40).join("\n");
        assert!(
            end.contains("❯") && end.contains("more above") && !end.contains("more below"),
            "{end}"
        );
        assert!(end.contains(&format!("{}/{}", b.entries.len(), b.entries.len())));
    }

    #[test]
    fn list_rows_are_truncated_to_width_but_detail_wraps_the_full_text() {
        let long = "x".repeat(150);
        let f = fixture(&format!(
            "{{\"permissions\":{{\"allow\":[\"Bash({long}:*)\"]}}}}"
        ));
        let mut b = PermissionBrowser::load(&f.workspace, &f.user_settings, &f.trust_config);
        b.cursor = b
            .entries
            .iter()
            .position(|e| matches!(e, BrowserEntry::Rule(_)))
            .unwrap();
        for width in [30, 50, 80] {
            for line in b.render_lines(width, 40) {
                assert!(
                    text_display_width(&line) <= width,
                    "列表行超宽 {width}: {line:?}"
                );
            }
        }
        assert!(
            b.render_lines(40, 40).iter().any(|l| l.contains('…')),
            "超长内容用 … 标记被截断"
        );
        b.handle_key(BrowserKey::Enter);
        let detail = b.render_lines(40, 40);
        for line in &detail {
            assert!(text_display_width(line) <= 40, "详情行超宽: {line:?}");
        }
        let joined: String = detail.iter().map(|l| l.trim()).collect::<Vec<_>>().join("");
        assert!(joined.contains(&long), "详情里能看到完整的 150 个字符");
    }

    #[test]
    fn wide_characters_and_long_paths_never_overflow() {
        let f =
            fixture(r#"{"permissions":{"deny":["Bash(删除所有文件和目录的非常危险的命令:*)"]}}"#);
        let mut b = PermissionBrowser::load(&f.workspace, &f.user_settings, &f.trust_config);
        b.cursor = b
            .entries
            .iter()
            .position(|e| matches!(e, BrowserEntry::Rule(_)))
            .unwrap();
        for width in [20, 25, 31, 40] {
            for line in b.render_lines(width, 40) {
                assert!(
                    text_display_width(&line) <= width,
                    "中文行超宽 {width}: {line:?}"
                );
            }
        }
        b.cursor = b.entries.len() - 1;
        b.handle_key(BrowserKey::Enter);
        for line in b.render_lines(24, 40) {
            assert!(text_display_width(&line) <= 24, "路径详情超宽: {line:?}");
        }
    }

    #[test]
    fn short_terminals_keep_title_and_notice() {
        let f = fixture(RULES);
        let mut b = PermissionBrowser::load(&f.workspace, &f.user_settings, &f.trust_config);
        b.cursor = b.entries.len() - 1;
        b.handle_key(BrowserKey::Enter);
        b.handle_key(BrowserKey::Enter);
        let lines = b.render_lines(30, 5);
        assert!(lines.len() <= 5, "{lines:?}");
        assert!(lines[0].starts_with("Details"), "{lines:?}");
        assert!(
            lines.iter().any(|l| l.contains("Already")),
            "提示不能被裁掉: {lines:?}"
        );
    }

    #[test]
    fn panel_model_maps_list_and_detail_for_the_permission_style_dialog() {
        let f = fixture(RULES);
        let mut b = PermissionBrowser::load(&f.workspace, &f.user_settings, &f.trust_config);
        let list = b.to_panel_model();
        assert!(list.rows.len() <= MAX_VISIBLE_ENTRIES);
        assert!(list.rows[0].selected && list.rows[0].section.is_some());
        assert_eq!(
            list.position.as_deref(),
            Some(&*format!("1/{}", b.entries.len()))
        );
        assert!(
            list.rows.iter().any(|row| row.current),
            "当前生效的预设要带标记"
        );
        assert!(list.more_below > 0 && list.more_above == 0);
        b.cursor = b.entries.len() - 1;
        b.handle_key(BrowserKey::Enter);
        let detail = b.to_panel_model();
        assert!(detail.rows.is_empty() && !detail.fields.is_empty());
        let choice = detail.choice.expect("信任条目有可切换选项");
        assert_eq!(choice.selected, 1, "未信任时默认选中 Untrust");
        b.handle_key(BrowserKey::Left);
        assert_eq!(b.to_panel_model().choice.unwrap().selected, 0);
        b.handle_key(BrowserKey::Escape);
        b.cursor = 3;
        b.handle_key(BrowserKey::Enter);
        assert!(
            b.to_panel_model().choice.is_none(),
            "规则/预设详情是只读，没有可切换项"
        );
    }
}
