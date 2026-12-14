use crate::{TextStyle, TuiColor, UiNode};
use poem_i18n::{I18nCatalog, Locale, get_language};

/// 记忆类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryType {
    /// 用户信息。
    User,
    /// 反馈。
    Feedback,
    /// 项目信息。
    Project,
    /// 参考资料。
    Reference,
}

impl MemoryType {
    pub fn as_str(self) -> &'static str {
        match self {
            MemoryType::User => "user",
            MemoryType::Feedback => "feedback",
            MemoryType::Project => "project",
            MemoryType::Reference => "reference",
        }
    }

    /// 返回指定语言的界面标签。
    pub fn label_for_locale(self, locale: Locale) -> String {
        let key = match self {
            MemoryType::User => "tui.memory.type.user",
            MemoryType::Feedback => "tui.memory.type.feedback",
            MemoryType::Project => "tui.memory.type.project",
            MemoryType::Reference => "tui.memory.type.reference",
        };
        I18nCatalog::builtin().t(locale, key)
    }

    pub fn icon(self) -> &'static str {
        match self {
            MemoryType::User => "👤",
            MemoryType::Feedback => "💬",
            MemoryType::Project => "📁",
            MemoryType::Reference => "📎",
        }
    }
}

/// 记忆条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryEntry {
    /// 记忆类型。
    pub memory_type: MemoryType,
    /// 名称。
    pub name: String,
    /// 描述。
    pub description: String,
    /// 内容预览。
    pub content_preview: String,
    /// 文件路径。
    pub file_path: Option<String>,
}

impl MemoryEntry {
    /// 创建记忆条目。
    pub fn new(
        memory_type: MemoryType,
        name: impl Into<String>,
        description: impl Into<String>,
    ) -> Self {
        Self {
            memory_type,
            name: name.into(),
            description: description.into(),
            content_preview: String::new(),
            file_path: None,
        }
    }

    /// 设置内容预览。
    pub fn with_preview(mut self, preview: impl Into<String>) -> Self {
        self.content_preview = preview.into();
        self
    }

    /// 设置文件路径。
    pub fn with_file_path(mut self, path: impl Into<String>) -> Self {
        self.file_path = Some(path.into());
        self
    }

    /// 渲染列表项。
    pub fn render_list_item(&self, selected: bool) -> UiNode {
        self.render_list_item_for_locale(selected, get_language())
    }

    /// 按指定语言渲染列表项。
    pub fn render_list_item_for_locale(&self, selected: bool, locale: Locale) -> UiNode {
        let pointer = if selected { "> " } else { "  " };
        let style = if selected {
            TextStyle::color(TuiColor::Suggestion)
        } else {
            TextStyle::default()
        };
        UiNode::styled_text(
            format!(
                "{pointer}[{}] {}",
                self.memory_type.label_for_locale(locale),
                self.name,
            ),
            style,
        )
    }

    /// 渲染详情。
    pub fn render_detail(&self) -> UiNode {
        self.render_detail_for_locale(get_language())
    }

    /// 按指定语言渲染详情。
    pub fn render_detail_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = Vec::new();

        rows.push(UiNode::row(vec![
            UiNode::styled_text(&self.name, TextStyle::bold()),
            UiNode::text("  "),
            UiNode::styled_text(
                format!("[{}]", self.memory_type.label_for_locale(locale)),
                TextStyle::dim(),
            ),
        ]));

        rows.push(UiNode::styled_text(&self.description, TextStyle::dim()));

        if let Some(path) = &self.file_path {
            rows.push(UiNode::text(catalog.t_with_params(
                locale,
                "tui.memory.detail.file",
                &[("path", path.as_str())],
            )));
        }

        if !self.content_preview.is_empty() {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.memory.detail.preview"),
                TextStyle::bold(),
            ));
            for line in self.content_preview.lines().take(10) {
                rows.push(UiNode::text(line));
            }
        }

        UiNode::column(rows)
    }
}

/// 记忆面板状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryPanelState {
    /// 记忆列表。
    pub entries: Vec<MemoryEntry>,
    /// 选中索引。
    pub selected: usize,
    /// 过滤类型。
    pub filter_type: Option<MemoryType>,
    /// 搜索文本。
    pub search: String,
    /// 是否显示详情。
    pub show_detail: bool,
}

impl MemoryPanelState {
    /// 创建记忆面板。
    pub fn new(entries: Vec<MemoryEntry>) -> Self {
        Self {
            entries,
            selected: 0,
            filter_type: None,
            search: String::new(),
            show_detail: false,
        }
    }

    /// 设置过滤类型。
    pub fn with_filter(mut self, memory_type: MemoryType) -> Self {
        self.filter_type = Some(memory_type);
        self
    }

    /// 返回过滤后的条目。
    pub fn filtered_entries(&self) -> Vec<&MemoryEntry> {
        self.entries
            .iter()
            .filter(|e| {
                if let Some(filter) = self.filter_type {
                    e.memory_type == filter
                } else {
                    true
                }
            })
            .filter(|e| {
                if self.search.is_empty() {
                    true
                } else {
                    let needle = self.search.to_ascii_lowercase();
                    e.name.to_ascii_lowercase().contains(&needle)
                        || e.description.to_ascii_lowercase().contains(&needle)
                }
            })
            .collect()
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        let count = self.filtered_entries().len();
        self.selected = (self.selected + 1).min(count.saturating_sub(1));
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// 切换详情。
    pub fn toggle_detail(&mut self) {
        self.show_detail = !self.show_detail;
    }

    /// 返回当前条目。
    pub fn current(&self) -> Option<&MemoryEntry> {
        self.filtered_entries().get(self.selected).copied()
    }

    /// 渲染面板。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染面板。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = Vec::new();

        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.memory.title"),
            TextStyle::bold(),
        ));

        let count = self.entries.len().to_string();
        let filter_str = self
            .filter_type
            .map(|t| format!(" [{}]", t.label_for_locale(locale)))
            .unwrap_or_default();
        let search_str = if self.search.is_empty() {
            String::new()
        } else {
            catalog.t_with_params(
                locale,
                "tui.memory.search",
                &[("query", self.search.as_str())],
            )
        };
        rows.push(UiNode::styled_text(
            format!(
                "{}{}{}",
                catalog.t_with_params(locale, "tui.memory.entries", &[("count", count.as_str())]),
                filter_str,
                search_str,
            ),
            TextStyle::dim(),
        ));
        rows.push(UiNode::EmptyLine);

        let filtered = self.filtered_entries();
        if filtered.is_empty() {
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.memory.empty"),
                TextStyle::dim(),
            ));
        } else {
            for (i, entry) in filtered.iter().enumerate() {
                rows.push(entry.render_list_item_for_locale(i == self.selected, locale));
            }
        }

        if self.show_detail
            && let Some(entry) = self.current()
        {
            rows.push(UiNode::EmptyLine);
            rows.push(entry.render_detail_for_locale(locale));
        }

        UiNode::column(rows)
    }
}

/// 渲染记忆摘要。
pub fn memory_summary(entries: &[MemoryEntry]) -> UiNode {
    memory_summary_for_locale(entries, get_language())
}

/// 按指定语言渲染记忆摘要。
pub fn memory_summary_for_locale(entries: &[MemoryEntry], locale: Locale) -> UiNode {
    let catalog = I18nCatalog::builtin();
    let total = entries.len().to_string();
    let by_type = |t: MemoryType| {
        entries
            .iter()
            .filter(|e| e.memory_type == t)
            .count()
            .to_string()
    };

    UiNode::row(vec![
        UiNode::styled_text(
            catalog.t(locale, "tui.memory.summary.title"),
            TextStyle::bold(),
        ),
        UiNode::text(" "),
        UiNode::text(total),
        UiNode::text(" "),
        UiNode::styled_text(
            catalog.t_with_params(
                locale,
                "tui.memory.summary.counts",
                &[
                    ("user", by_type(MemoryType::User).as_str()),
                    ("feedback", by_type(MemoryType::Feedback).as_str()),
                    ("project", by_type(MemoryType::Project).as_str()),
                    ("reference", by_type(MemoryType::Reference).as_str()),
                ],
            ),
            TextStyle::dim(),
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entries() -> Vec<MemoryEntry> {
        vec![
            MemoryEntry::new(MemoryType::User, "user_role", "User is a Rust developer")
                .with_preview("Senior Rust developer, 10 years experience"),
            MemoryEntry::new(
                MemoryType::Feedback,
                "testing_pref",
                "Prefer integration tests",
            )
            .with_preview("Don't mock the database in tests"),
            MemoryEntry::new(MemoryType::Project, "api_migration", "Migrating to v2 API")
                .with_file_path("memory/project_api.md"),
            MemoryEntry::new(
                MemoryType::Reference,
                "linear_bugs",
                "Bugs tracked in Linear",
            )
            .with_preview("Pipeline bugs in INGEST project"),
        ]
    }

    #[test]
    fn memory_type_display() {
        assert_eq!(MemoryType::User.as_str(), "user");
        assert_eq!(MemoryType::Feedback.as_str(), "feedback");
        assert_eq!(MemoryType::User.label_for_locale(Locale::En), "user");
        assert_eq!(MemoryType::Project.label_for_locale(Locale::Zh), "项目");
    }

    #[test]
    fn memory_entry_list_item_localizes_type_label() {
        let entry = MemoryEntry::new(MemoryType::User, "test", "desc");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let english = renderer.render(&entry.render_list_item_for_locale(false, Locale::En));
        assert!(english.contains("[user]"));
        assert!(english.contains("test"));

        let chinese = renderer.render(&entry.render_list_item_for_locale(false, Locale::Zh));
        assert!(chinese.contains("[用户]"));
        assert!(chinese.contains("test"));
    }

    #[test]
    fn memory_entry_detail_localizes_chrome_and_preserves_data() {
        let entry = MemoryEntry::new(MemoryType::Project, "api", "API migration")
            .with_preview("Migrating endpoints")
            .with_file_path("memory/api.md");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let english = renderer.render(&entry.render_detail_for_locale(Locale::En));
        assert!(english.contains("api"));
        assert!(english.contains("API migration"));
        assert!(english.contains("file: memory/api.md"));
        assert!(english.contains("Preview"));

        let chinese = renderer.render(&entry.render_detail_for_locale(Locale::Zh));
        assert!(chinese.contains("api"));
        assert!(chinese.contains("API migration"));
        assert!(chinese.contains("文件：memory/api.md"));
        assert!(chinese.contains("预览"));
    }

    #[test]
    fn memory_panel_render_localizes_title_and_counts() {
        let state = MemoryPanelState::new(sample_entries());
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 15).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let english = renderer.render(&state.render_for_locale(Locale::En));
        assert!(english.contains("Memory"));
        assert!(english.contains("4 entries"));
        assert!(english.contains("[user]"));
        assert!(english.contains("user_role"));

        let chinese = renderer.render(&state.render_for_locale(Locale::Zh));
        assert!(chinese.contains("记忆"));
        assert!(chinese.contains("4 条记忆"));
        assert!(chinese.contains("[用户]"));
        assert!(chinese.contains("user_role"));
    }

    #[test]
    fn memory_panel_filter() {
        let state = MemoryPanelState::new(sample_entries()).with_filter(MemoryType::User);
        let filtered = state.filtered_entries();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "user_role");
    }

    #[test]
    fn memory_panel_search() {
        let mut state = MemoryPanelState::new(sample_entries());
        state.search = "api".to_string();
        let filtered = state.filtered_entries();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "api_migration");
    }

    #[test]
    fn memory_panel_navigation() {
        let mut state = MemoryPanelState::new(sample_entries());
        assert_eq!(state.selected, 0);
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_up();
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn memory_panel_empty_state() {
        let mut state = MemoryPanelState::new(sample_entries());
        state.search = "zzz".to_string();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 15).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let english = renderer.render(&state.render_for_locale(Locale::En));
        assert!(english.contains("No memories found"));

        let chinese = renderer.render(&state.render_for_locale(Locale::Zh));
        assert!(chinese.contains("没有找到记忆"));
    }

    #[test]
    fn memory_summary_localized() {
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let english = renderer.render(&memory_summary_for_locale(&sample_entries(), Locale::En));
        assert!(english.contains("Memory:"));
        assert!(english.contains("4"));
        assert!(english.contains("1u"));
        assert!(english.contains("1f"));

        let chinese = renderer.render(&memory_summary_for_locale(&sample_entries(), Locale::Zh));
        assert!(chinese.contains("记忆："));
        assert!(chinese.contains("4"));
        assert!(chinese.contains("1 用户"));
        assert!(chinese.contains("1 反馈"));
    }
}
