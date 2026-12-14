//! IDE 状态指示器。
//!
//! 提供 IDE 连接状态和集成状态的显示。

use crate::{TextStyle, TuiColor, UiNode};

/// IDE 类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdeType {
    /// VS Code。
    VsCode,
    /// JetBrains。
    JetBrains,
    /// Neovim。
    Neovim,
    /// 其他。
    Other,
}

impl IdeType {
    /// 返回名称。
    pub fn name(self) -> &'static str {
        match self {
            IdeType::VsCode => "VS Code",
            IdeType::JetBrains => "JetBrains",
            IdeType::Neovim => "Neovim",
            IdeType::Other => "IDE",
        }
    }

    /// 返回图标。
    pub fn icon(self) -> &'static str {
        match self {
            IdeType::VsCode => "📝",
            IdeType::JetBrains => "🧠",
            IdeType::Neovim => "🌙",
            IdeType::Other => "💻",
        }
    }
}

/// IDE 连接状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdeConnectionStatus {
    /// 未连接。
    Disconnected,
    /// 连接中。
    Connecting,
    /// 已连接。
    Connected,
    /// 错误。
    Error,
}

impl IdeConnectionStatus {
    /// 返回样式。
    pub fn style(self) -> TextStyle {
        match self {
            IdeConnectionStatus::Disconnected => TextStyle::dim(),
            IdeConnectionStatus::Connecting => TextStyle::color(TuiColor::Warning),
            IdeConnectionStatus::Connected => TextStyle::color(TuiColor::Success),
            IdeConnectionStatus::Error => TextStyle::color(TuiColor::Error),
        }
    }

    /// 返回标签。
    pub fn label(self) -> &'static str {
        match self {
            IdeConnectionStatus::Disconnected => "Disconnected",
            IdeConnectionStatus::Connecting => "Connecting...",
            IdeConnectionStatus::Connected => "Connected",
            IdeConnectionStatus::Error => "Error",
        }
    }
}

/// IDE 状态。
#[derive(Debug, Clone, PartialEq)]
pub struct IdeStatusState {
    /// IDE 类型。
    pub ide_type: IdeType,
    /// 连接状态。
    pub status: IdeConnectionStatus,
    /// 工作区路径。
    pub workspace: Option<String>,
    /// 打开的文件数。
    pub open_files: usize,
    /// 诊断数量。
    pub diagnostics_count: usize,
}

impl IdeStatusState {
    /// 创建 IDE 状态。
    pub fn new(ide_type: IdeType) -> Self {
        Self {
            ide_type,
            status: IdeConnectionStatus::Disconnected,
            workspace: None,
            open_files: 0,
            diagnostics_count: 0,
        }
    }

    /// 渲染状态指示器。
    pub fn render(&self) -> UiNode {
        UiNode::row(vec![
            UiNode::styled_text(format!("{} ", self.ide_type.icon()), TextStyle::default()),
            UiNode::styled_text(self.ide_type.name(), TextStyle::default()),
            UiNode::styled_text(" ", TextStyle::default()),
            UiNode::styled_text(poem_i18n::t_label(self.status.label()), self.status.style()),
            if self.open_files > 0 {
                UiNode::styled_text(format!(" ({} files)", self.open_files), TextStyle::dim())
            } else {
                UiNode::text("")
            },
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ide_type_display() {
        assert_eq!(IdeType::VsCode.name(), "VS Code");
        assert!(!IdeType::JetBrains.icon().is_empty());
    }

    #[test]
    fn ide_status_new() {
        let state = IdeStatusState::new(IdeType::VsCode);
        assert_eq!(state.ide_type, IdeType::VsCode);
        assert_eq!(state.status, IdeConnectionStatus::Disconnected);
    }

    #[test]
    fn ide_status_connected() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = IdeStatusState::new(IdeType::Neovim);
        state.status = IdeConnectionStatus::Connected;
        state.open_files = 3;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Neovim"));
        assert!(output.contains("Connected"));
        assert!(output.contains("3 files"));
    }

    #[test]
    fn ide_connection_status_labels() {
        assert_eq!(IdeConnectionStatus::Connected.label(), "Connected");
        assert_eq!(IdeConnectionStatus::Error.label(), "Error");
    }
}
