use crate::{SelectOption, TextStyle, TuiError, UiNode, select};
use poem_i18n::t;

/// 主题模式。
///
/// 模式覆盖终端 UI 的浅色、深色和系统跟随。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    /// 深色。
    Dark,
    /// 浅色。
    Light,
    /// 跟随系统。
    System,
}

/// 设置状态。
///
/// 状态保存模型、语言和主题。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsState {
    /// 模型名。
    pub model: String,
    /// 语言。
    pub locale: String,
    /// 主题。
    pub theme: ThemeMode,
}

impl SettingsState {
    /// 创建默认设置。
    ///
    /// 返回值不读取真实配置文件。
    pub fn snapshot() -> Self {
        Self {
            model: "model not selected".to_string(),
            locale: "zh".to_string(),
            theme: ThemeMode::Dark,
        }
    }
}

/// 向导步骤。
///
/// 步骤覆盖旧首次运行向导的常见页面。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WizardStep {
    /// 步骤标题。
    pub title: String,
    /// 步骤说明。
    pub body: String,
}

impl WizardStep {
    /// 创建向导步骤。
    ///
    /// `title` 是标题；`body` 是说明。
    pub fn new(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
        }
    }
}

/// 渲染设置页。
///
/// `state` 是设置状态；返回值是稳定 UI。
pub fn settings_screen(state: &SettingsState) -> UiNode {
    UiNode::column(vec![
        UiNode::styled_text(poem_i18n::t("ui.text.df3d58c7d84b"), TextStyle::bold()),
        UiNode::text(format!("model: {}", state.model)),
        UiNode::text(format!("locale: {}", state.locale)),
        UiNode::text(format!("theme: {:?}", state.theme)),
    ])
}

/// 渲染 HelpV2 页面。
///
/// `commands` 是命令列表；返回值是帮助 UI。
pub fn help_v2(commands: &[(&str, &str)]) -> UiNode {
    let mut rows = vec![UiNode::styled_text(
        poem_i18n::t("tui.text.b79cac926e0b"),
        TextStyle::bold(),
    )];
    rows.extend(
        commands
            .iter()
            .map(|(name, desc)| UiNode::text(format!("/{name:<12} {desc}"))),
    );
    UiNode::column(rows)
}

/// 渲染设置向导。
///
/// `steps` 是步骤；`selected_index` 是当前索引。
pub fn wizard(steps: &[WizardStep], selected_index: usize) -> Result<UiNode, TuiError> {
    if steps.is_empty() {
        return Err(TuiError::InvalidInput {
            reason: t("tui.error.wizardStepsEmpty"),
        });
    }
    let options = steps
        .iter()
        .enumerate()
        .map(|(index, step)| SelectOption::new(index.to_string(), step.title.clone(), index == 0))
        .collect::<Vec<_>>();
    let current = steps
        .get(selected_index)
        .ok_or_else(|| TuiError::InvalidInput {
            reason: t("tui.error.wizardIndexOutOfRange"),
        })?;
    Ok(UiNode::column(vec![
        UiNode::styled_text(poem_i18n::t("tui.text.dfcce1df7656"), TextStyle::bold()),
        UiNode::text(current.body.clone()),
        UiNode::EmptyLine,
        select(&options, selected_index)?,
    ]))
}
