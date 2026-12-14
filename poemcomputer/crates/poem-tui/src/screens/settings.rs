//! 设置屏幕。
//!
//! 本模块包装 `settings_v2` 模块，提供屏幕管理器兼容的设置界面。

use crate::settings_v2::{SettingsPageState, SettingsSection};
use crate::{KeyCode, KeyEvent, UiNode};

/// 设置屏幕状态。
///
/// 包装 `SettingsPageState` 并添加屏幕级元数据。
#[derive(Debug, Clone)]
pub struct SettingsScreenState {
    /// 设置页状态。
    pub page: SettingsPageState,
    /// 是否已完成（保存并退出）。
    pub done: bool,
}

impl SettingsScreenState {
    /// 创建设置屏幕。
    pub fn new(sections: Vec<SettingsSection>) -> Result<Self, crate::TuiError> {
        Ok(Self {
            page: SettingsPageState::new(sections)?,
            done: false,
        })
    }

    /// 默认设置。
    pub fn default_settings() -> Result<Self, crate::TuiError> {
        Self::new(vec![
            SettingsSection::new(
                "tui.settings.statusGroup",
                vec![
                    crate::settings_v2::SettingItem::text(
                        "diagnostics",
                        "tui.settings.diagnostics",
                        "tui.settings.notLoaded",
                    )
                    .with_description("tui.settings.diagnosticsHelp"),
                ],
            ),
            SettingsSection::new(
                "tui.settings.configGroup",
                vec![
                    crate::settings_v2::SettingItem::text(
                        "source",
                        "tui.settings.source",
                        "tui.settings.runtimeConfig",
                    )
                    .with_description("tui.settings.openConfig"),
                ],
            ),
            SettingsSection::new(
                "tui.settings.usageGroup",
                vec![
                    crate::settings_v2::SettingItem::text(
                        "usage",
                        "tui.settings.usageGroup",
                        "tui.settings.notLoaded",
                    )
                    .with_description("tui.settings.usageHelp"),
                ],
            ),
        ])
    }

    /// 处理按键。
    pub fn handle_key(&mut self, event: &KeyEvent) {
        match event.code {
            KeyCode::Escape => {
                self.page.cancelled = true;
                self.done = true;
            }
            KeyCode::Enter
                if self.page.current_item().is_some_and(|i| {
                    matches!(i.value_type, crate::settings_v2::SettingItemType::Button)
                }) =>
            {
                // 按钮动作由外部处理
                self.done = true;
            }
            _ => self.page.apply_key(event),
        }
    }

    /// 渲染设置屏幕。
    pub fn render(&self) -> UiNode {
        self.page.render()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_screen_render() {
        let state = SettingsScreenState::default_settings().unwrap();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.page.render_for_locale(poem_i18n::Locale::En));
        assert!(output.contains("Settings"));
        assert!(output.contains("Status"));
        assert!(output.contains("Config"));
        assert!(output.contains("Usage"));
        assert!(!output.contains("poem-mock"));
    }

    #[test]
    fn settings_screen_navigation() {
        let mut state = SettingsScreenState::default_settings().unwrap();
        assert_eq!(state.page.selected_section, 0);
        assert_eq!(state.page.selected_item, 0);

        state.handle_key(&KeyEvent::plain(KeyCode::Down));
        assert_eq!(state.page.selected_section, 1);
        assert_eq!(state.page.selected_item, 0);

        state.handle_key(&KeyEvent::plain(KeyCode::Down));
        assert_eq!(state.page.selected_section, 2);
        assert_eq!(state.page.selected_item, 0);
    }

    #[test]
    fn settings_screen_toggle() {
        let mut state = SettingsScreenState::default_settings().unwrap();
        state.handle_key(&KeyEvent::plain(KeyCode::Enter));
        assert_eq!(state.page.selected_section, 0);
        assert_eq!(state.page.selected_item, 0);
    }

    #[test]
    fn settings_screen_cancel() {
        let mut state = SettingsScreenState::default_settings().unwrap();
        state.handle_key(&KeyEvent::plain(KeyCode::Escape));
        assert!(state.page.cancelled);
        assert!(state.done);
    }
}
