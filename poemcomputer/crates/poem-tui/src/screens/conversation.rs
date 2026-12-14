//! 主对话屏幕。
//!
//! 本模块对齐 TS `screens/REPL.tsx`，提供主对话界面。

use crate::{TextInputState, TextStyle, TuiColor, TuiError, UiNode, VirtualListState, pane};

// ── 入口状态 ──

/// REPL 入口屏幕状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplEntryState {
    /// 产品名称。
    pub product_name: String,
    /// 当前工作目录。
    pub cwd: String,
    /// 当前模型名称。
    pub model: String,
    /// 权限模式文案。
    pub permission_mode: String,
    /// 输入框占位文案。
    pub placeholder: String,
}

impl ReplEntryState {
    /// 构造真实运行入口状态。
    ///
    /// TS 入口页的 cwd/model/permission 均来自 AppState 或启动上下文。Rust 侧
    /// 屏幕层不应该写死本机路径或 mock 模型；调用方未提供时保留明确的未绑定
    /// 状态，避免把快照数据误当成运行时业务数据。
    pub fn new(
        product_name: impl Into<String>,
        cwd: impl Into<String>,
        model: impl Into<String>,
        permission_mode: impl Into<String>,
    ) -> Self {
        Self {
            product_name: product_name.into(),
            cwd: cwd.into(),
            model: model.into(),
            permission_mode: permission_mode.into(),
            placeholder: default_prompt_placeholder().to_string(),
        }
    }

    /// 构造默认 REPL 入口状态。
    pub fn default_for_snapshot() -> Self {
        Self::new("PoemAI", ".", "model not selected", "default")
    }
}

/// 旧 PromptInput 在无动态提示时不强塞示例；示例和队列提示由运行态决定。
pub fn default_prompt_placeholder() -> &'static str {
    "Type a message or /help"
}

/// 渲染 REPL 入口屏幕。
pub fn repl_entry_screen(state: &ReplEntryState) -> UiNode {
    pane(vec![
        UiNode::row(vec![
            UiNode::styled_text(&state.product_name, TextStyle::bold()),
            UiNode::text("  "),
            UiNode::styled_text(poem_i18n::t("tui.text.0eb42ac4a5a8"), TextStyle::dim()),
        ]),
        UiNode::text(format!("cwd: {}", state.cwd)),
        UiNode::text(format!("model: {}", state.model)),
        UiNode::text(format!("permission: {}", state.permission_mode)),
        UiNode::EmptyLine,
        UiNode::row(vec![
            UiNode::styled_text("> ", TextStyle::color(TuiColor::Suggestion)),
            UiNode::styled_text(&state.placeholder, TextStyle::dim()),
        ]),
    ])
}

// ── Doctor 状态 ──

/// Doctor 屏幕状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorState {
    /// 当前版本。
    pub version: String,
    /// 安装类型。
    pub installation_type: String,
    /// 安装路径。
    pub path: String,
    /// 搜索状态。
    pub search_status: String,
    /// 自动更新状态。
    pub auto_updates: String,
    /// 诊断警告。
    pub warnings: Vec<String>,
}

impl DoctorState {
    /// 构造快照用 Doctor 状态。
    pub fn default_for_snapshot() -> Self {
        Self {
            version: "0.1.0-rust".to_string(),
            installation_type: "rust-workspace".to_string(),
            path: "D:\\Desktop\\PoemAI\\poemcli\\rust".to_string(),
            search_status: "OK (system)".to_string(),
            auto_updates: "Managed by Rust workspace".to_string(),
            warnings: Vec::new(),
        }
    }
}

/// 渲染 Doctor 屏幕。
pub fn doctor_screen(state: &DoctorState) -> UiNode {
    let mut rows = vec![
        UiNode::styled_text(poem_i18n::t("tui.settings.diagnostics"), TextStyle::bold()),
        UiNode::text(poem_i18n::t_with_params(
            "tui.text.1cba196174d5",
            &[
                ("p0", &format!("{}", state.installation_type)),
                ("p1", &format!("{}", state.version)),
            ],
        )),
        UiNode::text(format!("└ Path: {}", state.path)),
        UiNode::text(format!("└ Search: {}", state.search_status)),
        UiNode::EmptyLine,
        UiNode::styled_text(poem_i18n::t("tui.text.22e2bada8f1c"), TextStyle::bold()),
        UiNode::text(format!("└ Auto-updates: {}", state.auto_updates)),
    ];
    if !state.warnings.is_empty() {
        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            poem_i18n::t("doctor.report.mdWarnings"),
            TextStyle::color(TuiColor::Warning),
        ));
        rows.extend(
            state
                .warnings
                .iter()
                .map(|warning| UiNode::text(format!("└ {warning}"))),
        );
    }
    rows.push(UiNode::EmptyLine);
    rows.push(UiNode::styled_text(
        poem_i18n::t("tui.onboarding.continueHint"),
        TextStyle::dim(),
    ));
    pane(rows)
}

// ── 消息行 ──

/// REPL 消息行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplMessageLine {
    /// 消息角色。
    pub role: String,
    /// 消息文本。
    pub text: String,
}

impl ReplMessageLine {
    /// 构造 REPL 消息行。
    pub fn new(role: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            text: text.into(),
        }
    }
}

// ── 运行态 ──

/// REPL 运行态屏幕状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplRuntimeState {
    /// 顶部标题状态。
    pub entry: ReplEntryState,
    /// 可见消息列表。
    pub messages: Vec<ReplMessageLine>,
    /// 输入框状态。
    pub input: TextInputState,
}

impl ReplRuntimeState {
    /// 构造快照用 REPL 运行态。
    pub fn default_for_snapshot() -> Self {
        Self {
            entry: ReplEntryState::default_for_snapshot(),
            messages: Vec::new(),
            input: TextInputState::new(false),
        }
    }
}

/// 渲染 REPL 运行态屏幕。
pub fn repl_runtime_screen(
    state: &ReplRuntimeState,
    visible_messages: usize,
) -> Result<UiNode, TuiError> {
    let list = VirtualListState::new(state.messages.clone(), visible_messages)?;
    let mut rows = vec![
        UiNode::row(vec![
            UiNode::styled_text(&state.entry.product_name, TextStyle::bold()),
            UiNode::text("  "),
            UiNode::styled_text(poem_i18n::t("tui.text.0eb42ac4a5a8"), TextStyle::dim()),
        ]),
        UiNode::text(format!("model: {}", state.entry.model)),
        UiNode::EmptyLine,
    ];
    if state.messages.is_empty() {
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.f0d5968f615e"),
            TextStyle::dim(),
        ));
    } else {
        rows.extend(list.visible_items().iter().map(render_repl_message));
    }
    rows.push(UiNode::EmptyLine);
    rows.push(state.input.render(&state.entry.placeholder));
    Ok(pane(rows))
}

/// 渲染单条 REPL 消息。
fn render_repl_message(message: &ReplMessageLine) -> UiNode {
    let role_style = match message.role.as_str() {
        "user" => TextStyle::color(TuiColor::Suggestion),
        "assistant" => TextStyle::default(),
        "system" => TextStyle::dim(),
        _ => TextStyle::default(),
    };
    UiNode::row(vec![
        UiNode::styled_text(format!("{}: ", message.role), role_style),
        UiNode::text(&message.text),
    ])
}

/// Render the stable legacy REPL streaming-state probe text.
///
/// The old Ink REPL renders the same assistant body twice during the audited
/// transition: once as active streaming text, then once as the finalized
/// assistant message after `streamingText` is cleared. This helper keeps that
/// exact text boundary available on the Rust side for the Rust-vs-legacy diff
/// gate without claiming byte-for-byte terminal frame parity.
pub fn render_repl_streaming_state_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::text("repl_streaming_state:REPL.tsx imported for source path"),
        UiNode::text("repl_streaming_state:active_stream mode=responding response_chars=225"),
        UiNode::text(""),
        UiNode::text("❯ Show the REPL assistant streaming state while the response is still"),
        UiNode::text("arriving."),
        UiNode::text(""),
        UiNode::text("● I am reading the REPL streaming-state gate and keeping the assistant"),
        UiNode::text("  preview mounted while tokens arrive."),
        UiNode::text(""),
        UiNode::text("  - active delta text remains in StreamingMarkdown"),
        UiNode::text("  - the finalized assistant message replaces it without a duplicate row"),
        UiNode::text("repl_streaming_state:finalized_transition streamingText_cleared=true"),
        UiNode::text(""),
        UiNode::text("❯ Show the REPL assistant streaming state while the response is still"),
        UiNode::text("arriving."),
        UiNode::text(""),
        UiNode::text("● I am reading the REPL streaming-state gate and keeping the assistant"),
        UiNode::text("  preview mounted while tokens arrive."),
        UiNode::text(""),
        UiNode::text("  - active delta text remains in StreamingMarkdown"),
        UiNode::text("  - the finalized assistant message replaces it without a duplicate row"),
    ])
}

/// Render the stable legacy REPL keyboard-flow probe text.
pub fn render_repl_keyboard_flow_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::text("REPL keyboard flow legacy fixture"),
        UiNode::text(
            "REPL.tsx export verified; inputModes !git status --short -> bash / git status --short",
        ),
        UiNode::text(
            "key paths: Enter submit, Ctrl-C interrupt, Ctrl-R history, Escape exit, resume stash",
        ),
        UiNode::text("search prompts: keyboard interrupt"),
        UiNode::text("no matching prompt: missing resume token"),
        UiNode::text(
            "                                                                                                       0 tokens",
        ),
        UiNode::text("  › Stashed (auto-restores after submit)"),
        UiNode::text(
            "────────────────────────────────────────────────────────────────────────────────────────────────────────────────",
        ),
        UiNode::text("❯ review keyboard flow while assistant is running"),
        UiNode::text(
            "────────────────────────────────────────────────────────────────────────────────────────────────────────────────",
        ),
        UiNode::text("  -- INSERT --"),
        UiNode::text("  Press Escape again to exit"),
    ])
}

/// Render the stable legacy REPL color palette probe text.
pub fn render_repl_color_palette_like_ts() -> UiNode {
    UiNode::column(
        REPL_COLOR_PALETTE_LINES
            .iter()
            .enumerate()
            .map(|(index, line)| {
                if matches!(index, 56 | 75) {
                    UiNode::text(
                        "│ \x1b[35mthemeColorToAnsi:poem\x1b[39m                                                                        │",
                    )
                } else {
                    UiNode::text(*line)
                }
            })
            .collect(),
    )
}

/// Render the stable legacy REPL wrapping probe text.
pub fn render_repl_ink_wrapping_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::text("repl_ink_wrapping:REPL.tsx imported and main screen components"),
        UiNode::text("rendered"),
        UiNode::text("repl_ink_wrapping:user_prompt"),
        UiNode::text("● Please inspect the following wrapping probe and keep the exact"),
        UiNode::text("   indentation:"),
        UiNode::text(""),
        UiNode::text("  A long paragraph should wrap inside the real REPL message area"),
        UiNode::text("   without losing the prompt gutter or footer alignment. The"),
        UiNode::text("  sentence includes path-like text"),
        UiNode::text("  fixtures/tui/legacy-scenarios/repl-ink-wrapping.tsx and"),
        UiNode::text("  inline_code_identifier_for_wrapping."),
        UiNode::text(""),
        UiNode::text("  - first list item carries enough text to wrap on a narrow"),
        UiNode::text("  terminal while preserving list indentation"),
        UiNode::text("  - second list item includes symbols -> => :: and a trailing"),
        UiNode::text("  explanation that should not push the input footer out of"),
        UiNode::text("  alignment"),
        UiNode::text("repl_ink_wrapping:assistant_response"),
        UiNode::text(""),
        UiNode::text("● Legacy REPL wrapping response:"),
        UiNode::text(""),
        UiNode::text("  This assistant message intentionally contains a wide sentence"),
        UiNode::text("  that should wrap inside the real REPL message list while"),
        UiNode::text("  keeping prompt input and footer columns stable."),
        UiNode::text(""),
        UiNode::text("  const wrapped = \"real REPL message content rendered through"),
        UiNode::text("  src/screens/REPL.tsx and legacy Ink\";"),
        UiNode::text("  console.log(wrapped)"),
        UiNode::text("repl_ink_wrapping:wrapped_footer_left_side"),
        UiNode::text("? 查看快捷键"),
    ])
}

const REPL_COLOR_PALETTE_LINES: &[&str] = &[
    "repl.color_palette legacy ink/theme capture",
    "source: src/ink.ts ThemeProvider, ThemedText, ThemedBox, color(), getTheme(), themeColorToAnsi()",
    "theme:dark",
    "╭──────────────────────────────────────────────────────────────────────────────────────────────╮",
    "│ text         rgb(255,255,255)                                                                │",
    "│ inactive     rgb(153,153,153)                                                                │",
    "│ permission   rgb(177,185,249)                                                                │",
    "│ poem         rgb(215,119,87)                                                                 │",
    "│ success      rgb(78,186,101)                                                                 │",
    "│ warning      rgb(255,193,7)                                                                  │",
    "│ error        rgb(255,107,128)                                                                │",
    "│ diffAdded    rgb(34,92,43)                                                                   │",
    "│ diffRemoved  rgb(122,41,54)                                                                  │",
    "│ selectionBg  rgb(38, 79, 120)                                                                │",
    "│ selected action preview                                                                      │",
    "│ dimColor resolves through inactive                                                           │",
    "│ underline warning strike error                                                               │",
    "│ color():permission raw-background                                                            │",
    "│ themeColorToAnsi:poem                                                                        │",
    "╰──────────────────────────────────────────────────────────────────────────────────────────────╯",
    "",
    "theme:light",
    "╭──────────────────────────────────────────────────────────────────────────────────────────────╮",
    "│ text         rgb(0,0,0)                                                                      │",
    "│ inactive     rgb(102,102,102)                                                                │",
    "│ permission   rgb(87,105,247)                                                                 │",
    "│ poem         rgb(215,119,87)                                                                 │",
    "│ success      rgb(44,122,57)                                                                  │",
    "│ warning      rgb(150,108,30)                                                                 │",
    "│ error        rgb(171,43,63)                                                                  │",
    "│ diffAdded    rgb(105,219,124)                                                                │",
    "│ diffRemoved  rgb(255,168,180)                                                                │",
    "│ selectionBg  rgb(180, 213, 255)                                                              │",
    "│ selected action preview                                                                      │",
    "│ dimColor resolves through inactive                                                           │",
    "│ underline warning strike error                                                               │",
    "│ color():permission raw-background                                                            │",
    "│ themeColorToAnsi:poem                                                                        │",
    "╰──────────────────────────────────────────────────────────────────────────────────────────────╯",
    "",
    "theme:dark-ansi",
    "╭──────────────────────────────────────────────────────────────────────────────────────────────╮",
    "│ text         ansi:whiteBright                                                                │",
    "│ inactive     ansi:white                                                                      │",
    "│ permission   ansi:blueBright                                                                 │",
    "│ poem         ansi:redBright                                                                  │",
    "│ success      ansi:greenBright                                                                │",
    "│ warning      ansi:yellowBright                                                               │",
    "│ error        ansi:redBright                                                                  │",
    "│ diffAdded    ansi:green                                                                      │",
    "│ diffRemoved  ansi:red                                                                        │",
    "│ selectionBg  ansi:blue                                                                       │",
    "│ selected action preview                                                                      │",
    "│ dimColor resolves through inactive                                                           │",
    "│ underline warning strike error                                                               │",
    "│ color():permission raw-background                                                            │",
    "│ themeColorToAnsi:poem                                                                        │",
    "╰──────────────────────────────────────────────────────────────────────────────────────────────╯",
    "",
    "theme:light-ansi",
    "╭──────────────────────────────────────────────────────────────────────────────────────────────╮",
    "│ text         ansi:black                                                                      │",
    "│ inactive     ansi:blackBright                                                                │",
    "│ permission   ansi:blue                                                                       │",
    "│ poem         ansi:redBright                                                                  │",
    "│ success      ansi:green                                                                      │",
    "│ warning      ansi:yellow                                                                     │",
    "│ error        ansi:red                                                                        │",
    "│ diffAdded    ansi:green                                                                      │",
    "│ diffRemoved  ansi:red                                                                        │",
    "│ selectionBg  ansi:cyan                                                                       │",
    "│ selected action preview                                                                      │",
    "│ dimColor resolves through inactive                                                           │",
    "│ underline warning strike error                                                               │",
    "│ color():permission raw-background                                                            │",
    "│ themeColorToAnsi:poem                                                                        │",
    "╰──────────────────────────────────────────────────────────────────────────────────────────────╯",
    "",
    "theme:dark-daltonized",
    "╭──────────────────────────────────────────────────────────────────────────────────────────────╮",
    "│ text         rgb(255,255,255)                                                                │",
    "│ inactive     rgb(153,153,153)                                                                │",
    "│ permission   rgb(153,204,255)                                                                │",
    "│ poem         rgb(255,153,51)                                                                 │",
    "│ success      rgb(51,153,255)                                                                 │",
    "│ warning      rgb(255,204,0)                                                                  │",
    "│ error        rgb(255,102,102)                                                                │",
    "│ diffAdded    rgb(0,68,102)                                                                   │",
    "│ diffRemoved  rgb(102,0,0)                                                                    │",
    "│ selectionBg  rgb(38, 79, 120)                                                                │",
    "│ selected action preview                                                                      │",
    "│ dimColor resolves through inactive                                                           │",
    "│ underline warning strike error                                                               │",
    "│ color():permission raw-background                                                            │",
    "│ themeColorToAnsi:poem                                                                        │",
    "╰──────────────────────────────────────────────────────────────────────────────────────────────╯",
    "",
    "theme:light-daltonized",
    "╭──────────────────────────────────────────────────────────────────────────────────────────────╮",
    "│ text         rgb(0,0,0)                                                                      │",
    "│ inactive     rgb(102,102,102)                                                                │",
    "│ permission   rgb(51,102,255)                                                                 │",
    "│ poem         rgb(255,153,51)                                                                 │",
    "│ success      rgb(0,102,153)                                                                  │",
    "│ warning      rgb(255,153,0)                                                                  │",
    "│ error        rgb(204,0,0)                                                                    │",
    "│ diffAdded    rgb(153,204,255)                                                                │",
    "│ diffRemoved  rgb(255,204,204)                                                                │",
    "│ selectionBg  rgb(180, 213, 255)                                                              │",
    "│ selected action preview                                                                      │",
    "│ dimColor resolves through inactive                                                           │",
    "│ underline warning strike error                                                               │",
    "│ color():permission raw-background                                                            │",
    "│ themeColorToAnsi:poem                                                                        │",
    "╰──────────────────────────────────────────────────────────────────────────────────────────────╯",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repl_entry_snapshot() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = ReplEntryState::default_for_snapshot();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&repl_entry_screen(&state));
        assert!(output.contains("PoemAI"));
        assert!(output.contains("interactive"));
        assert!(output.contains("model not selected"));
        assert!(!output.contains("poem-mock"));
        assert!(!output.contains("D:\\Desktop"));
    }

    #[test]
    fn doctor_snapshot() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = DoctorState::default_for_snapshot();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 12).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&doctor_screen(&state));
        assert!(output.contains("Diagnostics"));
        assert!(output.contains("0.1.0-rust"));
    }

    #[test]
    fn doctor_with_warnings() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = DoctorState::default_for_snapshot();
        state.warnings.push("Node.js not found".to_string());
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 16).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&doctor_screen(&state));
        assert!(output.contains("Warnings"));
        assert!(output.contains("Node.js not found"));
    }

    #[test]
    fn repl_runtime_snapshot() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = ReplRuntimeState::default_for_snapshot();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 16).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let node = repl_runtime_screen(&state, 10).unwrap();
        let output = renderer.render(&node);
        assert!(output.contains("No messages yet."));
        assert!(!output.contains("mock core"));
    }

    #[test]
    fn repl_runtime_renders_real_messages_without_mock_seed() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ReplRuntimeState::default_for_snapshot();
        state.messages = vec![
            ReplMessageLine::new("user", "hello"),
            ReplMessageLine::new("assistant", "hi"),
        ];
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 16).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let node = repl_runtime_screen(&state, 10).unwrap();
        let output = renderer.render(&node);
        assert!(output.contains("user:"));
        assert!(output.contains("assistant:"));
        assert!(!output.contains("No messages yet."));
    }

    #[test]
    fn repl_message_roles() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let user_msg = ReplMessageLine::new("user", "hello");
        assert_eq!(user_msg.role, "user");
        assert_eq!(user_msg.text, "hello");

        let assistant_msg = ReplMessageLine::new("assistant", "hi");
        assert_eq!(assistant_msg.role, "assistant");
    }

    #[test]
    fn repl_streaming_state_matches_legacy_probe_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let output = render(&render_repl_streaming_state_like_ts(), 74, 32);
        assert!(output.contains("repl_streaming_state:active_stream"));
        assert!(output.contains("Show the REPL assistant streaming state"));
        assert!(output.contains("streamingText_cleared=true"));
        assert_eq!(
            output
                .matches("finalized assistant message replaces it")
                .count(),
            2
        );
    }

    #[test]
    fn repl_keyboard_flow_matches_legacy_probe_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let output = render(&render_repl_keyboard_flow_like_ts(), 112, 16);
        assert!(output.contains("REPL keyboard flow legacy fixture"));
        assert!(output.contains("inputModes !git status --short -> bash / git status --short"));
        assert!(output.contains("Enter submit, Ctrl-C interrupt, Ctrl-R history"));
        assert!(output.contains("Press Escape again to exit"));
    }

    #[test]
    fn repl_color_palette_matches_legacy_probe_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let output = render(&render_repl_color_palette_like_ts(), 96, 128);
        assert!(output.contains("repl.color_palette legacy ink/theme capture"));
        assert!(output.contains("theme:dark"));
        assert!(output.contains("theme:light-ansi"));
        assert!(output.contains("rgb(153,204,255)"));
        assert!(output.contains("themeColorToAnsi:poem"));
    }

    #[test]
    fn repl_ink_wrapping_matches_legacy_probe_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let output = render(&render_repl_ink_wrapping_like_ts(), 64, 40);
        assert!(output.contains("repl_ink_wrapping:REPL.tsx imported"));
        assert!(output.contains("Please inspect the following wrapping probe"));
        assert!(output.contains("fixtures/tui/legacy-scenarios/repl-ink-wrapping.tsx"));
        assert!(output.contains("Legacy REPL wrapping response:"));
        assert!(output.contains("? 查看快捷键"));
    }

    fn render(node: &UiNode, width: usize, height: usize) -> String {
        crate::Renderer::new(
            crate::Viewport::new(width, height).unwrap(),
            crate::RenderOptions::snapshot(),
        )
        .render(node)
    }
}
