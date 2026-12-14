//! `/model` 三步档案向导：第 1 步选提供商分组（组内多个档案时再选档案），第 2 步选 API 格式，第 3 步选模型。
//!
//! 与 GUI `ApiSettings.tsx` 的流程一致。本模块是纯状态机，不做任何 I/O：
//! 档案数据由调用方（poem-cli）从 poem-config 读取后转换注入。输入结构中不包含 `api_key`，
//! 因此渲染结果不可能出现密钥。
//!
//! 按键：↑/↓ 移动，Enter 进入下一步（第 3 步确认即完成），Esc 返回上一步；第 1 步按 Esc 取消且不改动任何内容。

use crate::{KeyCode, KeyEvent, TextStyle, TuiColor, UiNode};

/// 向导中的一个档案（仅包含选择所需字段）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WizardProfile {
    /// 档案 ID。
    pub id: String,
    /// 显示名称。
    pub name: String,
    /// 当前 API 格式（provider 键），空串表示未设置（按 `auto` 处理）。
    pub provider: String,
    /// 可选模型列表。
    pub models: Vec<String>,
    /// 当前模型；默认选中。
    pub model: String,
    /// 是否为当前激活档案。
    pub active: bool,
}

/// 第 1 步的一个提供商分组。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WizardGroup {
    /// 分组名。
    pub label: String,
    /// 分组内档案。
    pub profiles: Vec<WizardProfile>,
}

/// 向导当前步骤。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileWizardStep {
    /// 第 1 步：提供商分组。
    Group,
    /// 第 1 步的子列表：分组内的档案（仅当分组内多于一个档案时出现）。
    Profile,
    /// 第 2 步：API 格式。
    Format,
    /// 第 3 步：模型。
    Model,
}

/// 向导结束结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileWizardOutcome {
    /// 用户在第 1 步取消。
    Cancelled,
    /// 用户确认激活某档案，并给出选择的 API 格式与模型。
    Activate {
        /// 档案 ID。
        profile_id: String,
        /// 选择的 API 格式（provider 键）。
        provider: String,
        /// 选择的格式是否与档案当前格式不同（不同则调用方需先持久化档案的 provider）。
        provider_changed: bool,
        /// 选择的模型。
        model: String,
    },
}

/// 三步档案向导状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileWizardState {
    /// 当前步骤。
    pub step: ProfileWizardStep,
    /// 分组列表（已剔除空分组）。
    pub groups: Vec<WizardGroup>,
    /// API 格式列表：(provider 值, 显示文案)。
    pub formats: Vec<(String, String)>,
    cursor: usize,
    group_index: usize,
    profile_index: usize,
    format_index: usize,
    outcome: Option<ProfileWizardOutcome>,
}

impl ProfileWizardState {
    /// 创建向导。没有任何分组或格式列表为空时返回 `None`，调用方应回退到单层模型列表。
    ///
    /// 默认焦点落在当前激活档案所在的分组（以及组内的激活档案）上。
    pub fn new(groups: Vec<WizardGroup>, formats: Vec<(String, String)>) -> Option<Self> {
        let groups: Vec<WizardGroup> = groups
            .into_iter()
            .filter(|group| !group.profiles.is_empty())
            .collect();
        if groups.is_empty() || formats.is_empty() {
            return None;
        }
        let group_index = groups
            .iter()
            .position(|group| group.profiles.iter().any(|p| p.active))
            .unwrap_or(0);
        let profile_index = active_index(&groups[group_index]).unwrap_or(0);
        Some(Self {
            step: ProfileWizardStep::Group,
            groups,
            formats,
            cursor: group_index,
            group_index,
            profile_index,
            format_index: 0,
            outcome: None,
        })
    }

    /// 当前光标位置。
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// 结束结果；未结束时为 `None`。
    pub fn outcome(&self) -> Option<&ProfileWizardOutcome> {
        self.outcome.as_ref()
    }

    /// 是否已结束（确认或取消）。
    pub fn is_done(&self) -> bool {
        self.outcome.is_some()
    }

    /// 第 1 步分组的原始名称（不含 active 标记），顺序与 `groups` 一致。
    pub fn group_labels(&self) -> Vec<&str> {
        self.groups
            .iter()
            .map(|group| group.label.as_str())
            .collect()
    }

    /// 当前步骤列表的显示文本（不含前缀光标）。
    pub fn item_labels(&self) -> Vec<String> {
        match self.step {
            ProfileWizardStep::Group => self
                .groups
                .iter()
                .map(|group| {
                    if group.profiles.iter().any(|p| p.active) {
                        format!("{} (active)", group.label)
                    } else {
                        group.label.clone()
                    }
                })
                .collect(),
            ProfileWizardStep::Profile => self
                .current_group()
                .profiles
                .iter()
                .map(|p| {
                    if p.active {
                        format!("{} (active)", p.name)
                    } else {
                        p.name.clone()
                    }
                })
                .collect(),
            ProfileWizardStep::Format => {
                let current = self.current_format_value();
                self.formats
                    .iter()
                    .map(|(value, label)| {
                        if *value == current {
                            format!("{label} (current)")
                        } else {
                            label.clone()
                        }
                    })
                    .collect()
            }
            ProfileWizardStep::Model => {
                let profile = self.current_profile();
                profile
                    .models
                    .iter()
                    .map(|m| {
                        if *m == profile.model {
                            format!("{m} (current)")
                        } else {
                            m.clone()
                        }
                    })
                    .collect()
            }
        }
    }

    /// 向上移动光标。
    pub fn move_up(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    /// 向下移动光标。
    pub fn move_down(&mut self) {
        if self.cursor + 1 < self.item_count() {
            self.cursor += 1;
        }
    }

    /// 确认当前项并进入下一步；第 3 步确认后结束并给出结果。
    pub fn confirm(&mut self) {
        if self.is_done() || self.item_count() == 0 {
            return;
        }
        match self.step {
            ProfileWizardStep::Group => {
                self.group_index = self.cursor;
                self.profile_index = active_index(self.current_group()).unwrap_or(0);
                if self.current_group().profiles.len() > 1 {
                    self.step = ProfileWizardStep::Profile;
                    self.cursor = self.profile_index;
                } else {
                    self.profile_index = 0;
                    self.enter_format();
                }
            }
            ProfileWizardStep::Profile => {
                self.profile_index = self.cursor;
                self.enter_format();
            }
            ProfileWizardStep::Format => {
                self.format_index = self.cursor;
                self.enter_model();
            }
            ProfileWizardStep::Model => {
                let profile = self.current_profile();
                let provider = self.formats[self.format_index].0.clone();
                let outcome = ProfileWizardOutcome::Activate {
                    profile_id: profile.id.clone(),
                    provider_changed: provider != self.current_format_value(),
                    provider,
                    model: profile.models[self.cursor].clone(),
                };
                self.outcome = Some(outcome);
            }
        }
    }

    /// 返回上一步；第 1 步返回即取消。
    pub fn back(&mut self) {
        match self.step {
            ProfileWizardStep::Group => self.cancel(),
            ProfileWizardStep::Profile => {
                self.step = ProfileWizardStep::Group;
                self.cursor = self.group_index;
            }
            ProfileWizardStep::Format => {
                if self.current_group().profiles.len() > 1 {
                    self.step = ProfileWizardStep::Profile;
                    self.cursor = self.profile_index;
                } else {
                    self.step = ProfileWizardStep::Group;
                    self.cursor = self.group_index;
                }
            }
            ProfileWizardStep::Model => {
                self.step = ProfileWizardStep::Format;
                self.cursor = self.format_index;
            }
        }
    }

    /// 取消向导，不产生任何激活。
    pub fn cancel(&mut self) {
        self.outcome = Some(ProfileWizardOutcome::Cancelled);
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &KeyEvent) {
        if self.is_done() {
            return;
        }
        match event.code {
            KeyCode::Escape => self.back(),
            KeyCode::Up => self.move_up(),
            KeyCode::Down => self.move_down(),
            KeyCode::Enter => self.confirm(),
            _ => {}
        }
    }

    /// 渲染向导。输出不包含任何 API 密钥。
    pub fn render(&self) -> UiNode {
        let mut rows = Vec::new();
        rows.push(UiNode::styled_text(self.title(), TextStyle::bold()));
        rows.push(UiNode::styled_text(self.breadcrumb(), TextStyle::dim()));
        rows.push(UiNode::EmptyLine);

        let labels = self.item_labels();
        if labels.is_empty() {
            rows.push(UiNode::styled_text(
                "  (no models in this profile)",
                TextStyle::dim(),
            ));
        }
        for (i, label) in labels.iter().enumerate() {
            let selected = i == self.cursor;
            let prefix = if selected { "> " } else { "  " };
            let style = if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };
            rows.push(UiNode::row(vec![
                UiNode::styled_text(prefix, style.clone()),
                UiNode::styled_text(label, style),
            ]));
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            "Up/Down move · Enter select · Esc back",
            TextStyle::dim(),
        ));
        UiNode::column(rows)
    }

    fn item_count(&self) -> usize {
        match self.step {
            ProfileWizardStep::Group => self.groups.len(),
            ProfileWizardStep::Profile => self.current_group().profiles.len(),
            ProfileWizardStep::Format => self.formats.len(),
            ProfileWizardStep::Model => self.current_profile().models.len(),
        }
    }

    fn current_group(&self) -> &WizardGroup {
        &self.groups[self.group_index]
    }

    fn current_profile(&self) -> &WizardProfile {
        &self.current_group().profiles[self.profile_index]
    }

    /// 当前档案的 API 格式（空值按 `auto` 处理，与 GUI 一致）。
    fn current_format_value(&self) -> String {
        let provider = self.current_profile().provider.trim();
        if provider.is_empty() {
            "auto".to_string()
        } else {
            provider.to_string()
        }
    }

    fn enter_format(&mut self) {
        let current = self.current_format_value();
        self.format_index = self
            .formats
            .iter()
            .position(|(value, _)| *value == current)
            .or_else(|| self.formats.iter().position(|(value, _)| value == "auto"))
            .unwrap_or(0);
        self.step = ProfileWizardStep::Format;
        self.cursor = self.format_index;
    }

    fn enter_model(&mut self) {
        let profile = self.current_profile();
        let default = profile
            .models
            .iter()
            .position(|m| *m == profile.model)
            .unwrap_or(0);
        self.step = ProfileWizardStep::Model;
        self.cursor = default;
    }

    fn title(&self) -> &'static str {
        match self.step {
            ProfileWizardStep::Group => "Select provider",
            ProfileWizardStep::Profile => "Select API profile",
            ProfileWizardStep::Format => "Select API format",
            ProfileWizardStep::Model => "Select model",
        }
    }

    fn breadcrumb(&self) -> String {
        let mut crumbs = Vec::new();
        if self.step != ProfileWizardStep::Group {
            crumbs.push(self.current_group().label.clone());
        }
        if matches!(
            self.step,
            ProfileWizardStep::Format | ProfileWizardStep::Model
        ) {
            crumbs.push(self.current_profile().name.clone());
        }
        if self.step == ProfileWizardStep::Model {
            crumbs.push(self.formats[self.format_index].1.clone());
        }
        crumbs.join(" > ")
    }
}

fn active_index(group: &WizardGroup) -> Option<usize> {
    group.profiles.iter().position(|p| p.active)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(id: &str, provider: &str, models: &[&str], active: bool) -> WizardProfile {
        WizardProfile {
            id: id.into(),
            name: format!("name-{id}"),
            provider: provider.into(),
            models: models.iter().map(|s| s.to_string()).collect(),
            model: models.first().map(|s| s.to_string()).unwrap_or_default(),
            active,
        }
    }

    fn group(label: &str, profiles: Vec<WizardProfile>) -> WizardGroup {
        WizardGroup {
            label: label.into(),
            profiles,
        }
    }

    fn formats() -> Vec<(String, String)> {
        vec![
            ("openai".into(), "OpenAI chat".into()),
            ("responses".into(), "Responses".into()),
            ("anthropic".into(), "Anthropic".into()),
            ("auto".into(), "Auto".into()),
        ]
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::plain(code)
    }

    fn sample_groups() -> Vec<WizardGroup> {
        vec![
            group(
                "OpenAI",
                vec![
                    profile("o1", "openai", &["gpt-a", "gpt-b"], false),
                    profile("o2", "responses", &["gpt-c"], false),
                ],
            ),
            group(
                "Anthropic",
                vec![profile("a1", "anthropic", &["claude-x", "claude-y"], true)],
            ),
        ]
    }

    #[test]
    fn wizard_is_none_without_groups() {
        assert!(ProfileWizardState::new(Vec::new(), formats()).is_none());
        assert!(ProfileWizardState::new(vec![group("Empty", Vec::new())], formats()).is_none());
        assert!(ProfileWizardState::new(sample_groups(), Vec::new()).is_none());
    }

    #[test]
    fn wizard_step_one_defaults_to_active_group() {
        let wizard = ProfileWizardState::new(sample_groups(), formats()).unwrap();
        assert_eq!(wizard.step, ProfileWizardStep::Group);
        assert_eq!(wizard.cursor(), 1);
        assert_eq!(
            wizard.item_labels(),
            vec!["OpenAI".to_string(), "Anthropic (active)".to_string()]
        );
    }

    #[test]
    fn wizard_forward_through_multi_profile_group_then_back() {
        let mut wizard = ProfileWizardState::new(sample_groups(), formats()).unwrap();
        wizard.apply_key(&key(KeyCode::Up));
        assert_eq!(wizard.cursor(), 0);
        wizard.apply_key(&key(KeyCode::Enter));
        assert_eq!(wizard.step, ProfileWizardStep::Profile);
        assert_eq!(
            wizard.item_labels(),
            vec!["name-o1".to_string(), "name-o2".to_string()]
        );

        wizard.apply_key(&key(KeyCode::Down));
        wizard.apply_key(&key(KeyCode::Enter));
        assert_eq!(wizard.step, ProfileWizardStep::Format);
        // o2 的 provider 为 responses，格式步骤默认选中它。
        assert_eq!(wizard.cursor(), 1);

        // Esc 从格式回到档案列表，并保留之前选中的档案位置。
        wizard.apply_key(&key(KeyCode::Escape));
        assert_eq!(wizard.step, ProfileWizardStep::Profile);
        assert_eq!(wizard.cursor(), 1);

        // Esc 回到分组，光标回到分组位置。
        wizard.apply_key(&key(KeyCode::Escape));
        assert_eq!(wizard.step, ProfileWizardStep::Group);
        assert_eq!(wizard.cursor(), 0);
        assert!(!wizard.is_done());
    }

    #[test]
    fn wizard_single_profile_group_skips_profile_step() {
        let mut wizard = ProfileWizardState::new(sample_groups(), formats()).unwrap();
        wizard.apply_key(&key(KeyCode::Enter));
        assert_eq!(wizard.step, ProfileWizardStep::Format);
        // 单档案分组的格式默认选中其 provider（anthropic）。
        assert_eq!(wizard.item_labels()[2], "Anthropic (current)");
        assert_eq!(wizard.cursor(), 2);

        // Esc 直接回到分组，不经过档案列表。
        wizard.apply_key(&key(KeyCode::Escape));
        assert_eq!(wizard.step, ProfileWizardStep::Group);
    }

    #[test]
    fn wizard_full_flow_produces_activation_outcome() {
        let mut wizard = ProfileWizardState::new(sample_groups(), formats()).unwrap();
        wizard.apply_key(&key(KeyCode::Enter)); // 分组 Anthropic -> 格式
        wizard.apply_key(&key(KeyCode::Down)); // 格式 anthropic -> auto
        wizard.apply_key(&key(KeyCode::Enter));
        assert_eq!(wizard.step, ProfileWizardStep::Model);
        wizard.apply_key(&key(KeyCode::Down)); // claude-y
        wizard.apply_key(&key(KeyCode::Enter));
        assert_eq!(
            wizard.outcome(),
            Some(&ProfileWizardOutcome::Activate {
                profile_id: "a1".into(),
                provider: "auto".into(),
                provider_changed: true,
                model: "claude-y".into(),
            })
        );
        assert!(wizard.is_done());
        // 结束后按键不再改变结果。
        wizard.apply_key(&key(KeyCode::Escape));
        assert!(matches!(
            wizard.outcome(),
            Some(ProfileWizardOutcome::Activate { .. })
        ));
    }

    #[test]
    fn wizard_model_step_defaults_to_current_model_and_back_keeps_format() {
        let mut groups = sample_groups();
        groups[1].profiles[0].model = "claude-y".into();
        let mut wizard = ProfileWizardState::new(groups, formats()).unwrap();
        wizard.apply_key(&key(KeyCode::Enter));
        wizard.apply_key(&key(KeyCode::Enter));
        assert_eq!(wizard.step, ProfileWizardStep::Model);
        assert_eq!(wizard.cursor(), 1);
        assert_eq!(wizard.item_labels()[1], "claude-y (current)");

        wizard.apply_key(&key(KeyCode::Escape));
        assert_eq!(wizard.step, ProfileWizardStep::Format);
        assert_eq!(wizard.cursor(), 2);
    }

    #[test]
    fn wizard_escape_on_first_step_cancels_without_outcome_other_than_cancel() {
        let mut wizard = ProfileWizardState::new(sample_groups(), formats()).unwrap();
        wizard.apply_key(&key(KeyCode::Escape));
        assert_eq!(wizard.outcome(), Some(&ProfileWizardOutcome::Cancelled));
        // 取消后再确认不会产生激活结果。
        wizard.apply_key(&key(KeyCode::Enter));
        assert_eq!(wizard.outcome(), Some(&ProfileWizardOutcome::Cancelled));
    }

    #[test]
    fn wizard_render_never_contains_api_key() {
        // 向导数据结构不含 api_key 字段，渲染输出也不应出现任何密钥文本。
        let wizard = ProfileWizardState::new(sample_groups(), formats()).unwrap();
        let rendered = format!("{:?}", wizard.render());
        assert!(rendered.contains("Anthropic (active)"));
        assert!(!rendered.contains("sk-"));
    }
}
