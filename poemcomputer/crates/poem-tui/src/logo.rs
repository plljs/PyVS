use crate::{TextStyle, TuiColor, UiNode};
use poem_i18n::{I18nCatalog, Locale, get_language};

/// Logo ASCII 艺术。
const LOGO_ART: &str = r#"██████  ██████  ███████ ███    ███  █████  ██
██   ██ ██    ██ ██      ████  ████ ██   ██ ██
██████  ██    ██ █████   ██ ████ ██ ███████ ██
██      ██    ██ ██      ██  ██  ██ ██   ██ ██
██       ██████  ███████ ██      ██ ██   ██ ██"#;

/// Logo 状态。
///
/// 状态保存产品信息和欢迎配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogoState {
    /// 产品名称。
    pub product_name: String,
    /// 版本号。
    pub version: String,
    /// 当前工作目录。
    pub cwd: String,
    /// 当前模型。
    pub model: String,
    /// 权限模式。
    pub permission_mode: String,
    /// 是否显示 ASCII Logo。
    pub show_art: bool,
    /// 欢迎消息。
    pub welcome_message: Option<String>,
}

impl LogoState {
    /// 创建默认 Logo 状态。
    pub fn default_for_snapshot() -> Self {
        Self {
            product_name: "PoemAI".to_string(),
            version: "0.1.0-rust".to_string(),
            cwd: ".".to_string(),
            model: "model not selected".to_string(),
            permission_mode: "default".to_string(),
            show_art: true,
            welcome_message: None,
        }
    }

    /// 设置欢迎消息。
    pub fn with_welcome(mut self, message: impl Into<String>) -> Self {
        self.welcome_message = Some(message.into());
        self
    }

    /// 隐藏 ASCII Logo。
    pub fn without_art(mut self) -> Self {
        self.show_art = false;
        self
    }

    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染 Logo 屏幕。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = Vec::new();

        if self.show_art {
            for line in LOGO_ART.lines() {
                rows.push(UiNode::styled_text(
                    line.to_string(),
                    TextStyle::color(TuiColor::Suggestion),
                ));
            }
            rows.push(UiNode::EmptyLine);
        }

        rows.push(UiNode::row(vec![
            UiNode::styled_text(&self.product_name, TextStyle::bold()),
            UiNode::text("  "),
            UiNode::styled_text(format!("v{}", self.version), TextStyle::dim()),
        ]));
        rows.push(UiNode::text(catalog.t_with_params(
            locale,
            "tui.logo.cwd",
            &[("path", &self.cwd)],
        )));
        rows.push(UiNode::text(catalog.t_with_params(
            locale,
            "tui.logo.model",
            &[("name", &self.model)],
        )));
        rows.push(UiNode::text(catalog.t_with_params(
            locale,
            "tui.logo.permission",
            &[("mode", &self.permission_mode)],
        )));

        if let Some(msg) = &self.welcome_message {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(msg, TextStyle::dim()));
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::row(vec![
            UiNode::styled_text("> ", TextStyle::color(TuiColor::Suggestion)),
            UiNode::styled_text(catalog.t(locale, "tui.logo.inputHint"), TextStyle::dim()),
        ]));
        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.logo.copyright"),
            TextStyle::dim(),
        ));
        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.logo.license"),
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }
}

/// 渲染紧凑 Logo（单行）。
pub fn logo_compact(product_name: &str, version: &str) -> UiNode {
    UiNode::row(vec![
        UiNode::styled_text(product_name, TextStyle::bold()),
        UiNode::text("  "),
        UiNode::styled_text(format!("v{version}"), TextStyle::dim()),
    ])
}

/// 渲染欢迎横幅。
pub fn welcome_banner(product_name: &str, username: Option<&str>) -> UiNode {
    welcome_banner_for_locale(product_name, username, get_language())
}

/// 按指定语言渲染欢迎横幅。
pub fn welcome_banner_for_locale(
    product_name: &str,
    username: Option<&str>,
    locale: Locale,
) -> UiNode {
    let catalog = I18nCatalog::builtin();
    let greeting_key = if username.is_some() {
        "tui.logo.welcomeBack"
    } else {
        "tui.logo.welcome"
    };
    let greeting_param = username.unwrap_or(product_name);
    let greeting = catalog.t_with_params(locale, greeting_key, &[("name", greeting_param)]);
    UiNode::column(vec![
        UiNode::styled_text(&greeting, TextStyle::bold()),
        UiNode::styled_text(catalog.t(locale, "tui.logo.startHint"), TextStyle::dim()),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logo_default_snapshot() {
        let state = LogoState::default_for_snapshot();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 25).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("PoemAI"));
        assert!(output.contains("v0.1.0-rust"));
        assert!(output.contains("cwd:"));
        assert!(output.contains("model:"));
        assert!(output.contains("Type a message or /help"));
        assert!(output.contains("Copyright"));
        assert!(output.contains("JensenLi"));
        assert!(!output.contains("poem-mock"));
        assert!(!output.contains("D:\\Desktop"));
    }

    #[test]
    fn logo_with_ascii_art() {
        let state = LogoState::default_for_snapshot();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 25).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("██████"));
        assert!(output.contains("██"));
    }

    #[test]
    fn logo_without_art() {
        let state = LogoState::default_for_snapshot().without_art();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 15).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(!output.contains("____"));
        assert!(output.contains("PoemAI"));
    }

    #[test]
    fn logo_with_welcome_message() {
        let state = LogoState::default_for_snapshot().with_welcome("Hello, world!");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 15).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("Hello, world!"));
    }

    #[test]
    fn logo_compact_snapshot() {
        let node = logo_compact("PoemAI", "1.0.0");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);
        assert!(output.contains("PoemAI"));
        assert!(output.contains("v1.0.0"));
    }

    #[test]
    fn welcome_banner_with_username() {
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&welcome_banner_for_locale(
            "PoemAI",
            Some("Alice"),
            poem_i18n::Locale::En,
        ));
        assert!(output.contains("Welcome back, Alice!"));
    }

    #[test]
    fn welcome_banner_without_username() {
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&welcome_banner_for_locale(
            "PoemAI",
            None,
            poem_i18n::Locale::En,
        ));
        assert!(output.contains("Welcome to PoemAI!"));
    }
}
