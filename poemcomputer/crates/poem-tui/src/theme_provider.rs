//! 主题提供者。
//!
//! 提供主题颜色和样式的统一管理。

use crate::{TextStyle, TuiColor};

/// 主题定义。
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeProvider {
    /// 主题 ID。
    pub id: String,
    /// 主题名称。
    pub name: String,
    /// 是否为暗色主题。
    pub is_dark: bool,
    /// 主色调。
    pub primary: TuiColor,
    /// 次要色。
    pub secondary: TuiColor,
    /// 背景色。
    pub background: TuiColor,
    /// 文本色。
    pub text: TuiColor,
    /// 成功色。
    pub success: TuiColor,
    /// 警告色。
    pub warning: TuiColor,
    /// 错误色。
    pub error: TuiColor,
    /// 信息色。
    pub info: TuiColor,
}

impl ThemeProvider {
    /// 创建主题。
    pub fn new(id: impl Into<String>, name: impl Into<String>, is_dark: bool) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            is_dark,
            primary: TuiColor::Suggestion,
            secondary: TuiColor::Dim,
            background: TuiColor::Text,
            text: TuiColor::Text,
            success: TuiColor::Success,
            warning: TuiColor::Warning,
            error: TuiColor::Error,
            info: TuiColor::AnsiCyan,
        }
    }

    /// 获取强调色样式。
    pub fn accent_style(&self) -> TextStyle {
        TextStyle::color(self.primary)
    }

    /// 获取次要样式。
    pub fn secondary_style(&self) -> TextStyle {
        TextStyle::color(self.secondary)
    }

    /// 获取成功样式。
    pub fn success_style(&self) -> TextStyle {
        TextStyle::color(self.success)
    }

    /// 获取警告样式。
    pub fn warning_style(&self) -> TextStyle {
        TextStyle::color(self.warning)
    }

    /// 获取错误样式。
    pub fn error_style(&self) -> TextStyle {
        TextStyle::color(self.error)
    }

    /// 获取信息样式。
    pub fn info_style(&self) -> TextStyle {
        TextStyle::color(self.info)
    }

    /// 获取 dim 样式。
    pub fn dim_style(&self) -> TextStyle {
        TextStyle::dim()
    }
}

/// 创建暗色主题。
pub fn dark_theme() -> ThemeProvider {
    let mut theme = ThemeProvider::new("dark", "Dark", true);
    theme.primary = TuiColor::AnsiCyan;
    theme.secondary = TuiColor::AnsiBlue;
    theme
}

/// 创建亮色主题。
pub fn light_theme() -> ThemeProvider {
    let mut theme = ThemeProvider::new("light", "Light", false);
    theme.primary = TuiColor::AnsiBlue;
    theme.secondary = TuiColor::AnsiMagenta;
    theme
}

/// 创建 Solarized Dark 主题。
pub fn solarized_dark_theme() -> ThemeProvider {
    let mut theme = ThemeProvider::new("solarized-dark", "Solarized Dark", true);
    theme.primary = TuiColor::AnsiCyan;
    theme.secondary = TuiColor::AnsiYellow;
    theme
}

/// 创建 Dracula 主题。
pub fn dracula_theme() -> ThemeProvider {
    let mut theme = ThemeProvider::new("dracula", "Dracula", true);
    theme.primary = TuiColor::AnsiMagenta;
    theme.secondary = TuiColor::AnsiCyan;
    theme
}

/// 获取默认主题列表。
pub fn default_themes() -> Vec<ThemeProvider> {
    vec![
        dark_theme(),
        light_theme(),
        solarized_dark_theme(),
        dracula_theme(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_provider_new() {
        let theme = ThemeProvider::new("test", "Test", true);
        assert_eq!(theme.id, "test");
        assert!(theme.is_dark);
    }

    #[test]
    fn theme_provider_styles() {
        let theme = dark_theme();
        let accent = theme.accent_style();
        let success = theme.success_style();
        let warning = theme.warning_style();
        // 只是验证它们不会 panic
        assert_ne!(format!("{:?}", accent), "");
        assert_ne!(format!("{:?}", success), "");
        assert_ne!(format!("{:?}", warning), "");
    }

    #[test]
    fn dark_theme_exists() {
        let theme = dark_theme();
        assert_eq!(theme.id, "dark");
        assert!(theme.is_dark);
    }

    #[test]
    fn light_theme_exists() {
        let theme = light_theme();
        assert_eq!(theme.id, "light");
        assert!(!theme.is_dark);
    }

    #[test]
    fn default_themes_list() {
        let themes = default_themes();
        assert!(themes.len() >= 3);
        assert!(themes.iter().any(|t| t.id == "dark"));
        assert!(themes.iter().any(|t| t.id == "light"));
    }

    #[test]
    fn theme_all_styles() {
        let theme = dracula_theme();
        // 验证所有样式方法有效
        let _ = theme.accent_style();
        let _ = theme.secondary_style();
        let _ = theme.success_style();
        let _ = theme.warning_style();
        let _ = theme.error_style();
        let _ = theme.info_style();
        let _ = theme.dim_style();
    }
}
