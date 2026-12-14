//! 与权限询问同款的「列表型面板」渲染（`/permissions list` 使用）。
//!
//! 配色和结构完全照搬 `PermissionConfirmState::render_dock`：顶部一行边框色，
//! 中间是 `element` 背景的内容区，选中项用警告色高亮，底部一行 `panel` 背景。
//! 这里只负责把纯数据画出来，不持有任何状态；按键与数据由调用方的状态机管理。

use crate::text_width::{text_display_width, truncate_display_width, wrap_display_width};
use crate::{TextStyle, TuiColor, UiNode};

/// 面板里的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelRow {
    /// 分区标题（例如“权限预设”）；`Some` 表示这一行之前先画一个分区标题。
    pub section: Option<String>,
    /// 左侧主文本（过长会按宽度截断）。
    pub label: String,
    /// 右对齐的状态/说明文本（如 `已信任`、`allow`）；放不下会先于主文本被隐藏。
    pub trailing: Option<String>,
    /// 是否是当前光标所在的行。
    pub selected: bool,
    /// 是否有「当前生效」标记（预设里正在使用的那个）。
    pub current: bool,
}

/// 详情页的一个字段：`label: value`，value 不截断而是折行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelField {
    pub label: String,
    pub value: String,
}

/// 详情页里可左右切换的选项（例如 `信任 / 不信任`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelChoice {
    pub label: String,
    pub options: Vec<String>,
    pub selected: usize,
}

/// 整个面板的内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelModel {
    pub title: String,
    pub subtitle: Option<String>,
    /// 列表层的行；详情层为空。
    pub rows: Vec<PanelRow>,
    /// 列表上方被滚出可见区域的条数。
    pub more_above: usize,
    /// 列表下方还没显示的条数。
    pub more_below: usize,
    /// 详情层的字段。
    pub fields: Vec<PanelField>,
    pub choice: Option<PanelChoice>,
    /// 操作结果提示。
    pub notice: Option<String>,
    /// 最底部的按键提示。
    pub footer: String,
    /// `位置/总数`。
    pub position: Option<String>,
}

/// 把面板画成 `UiNode`。`width` 是整个终端宽度；`max_rows` 是最多占多少行。
pub fn render_permission_panel(model: &PanelModel, width: usize, max_rows: usize) -> UiNode {
    let warning = crate::theme_opencode::warning();
    let success = crate::theme_opencode::success();
    let panel = crate::theme_opencode::background_panel();
    let element = crate::theme_opencode::background_element();
    let menu = crate::theme_opencode::background_menu();
    let text = crate::theme_opencode::text();
    let muted = crate::theme_opencode::text_muted();
    // 与权限询问一致：左侧留 1 列 gutter，所有行的背景宽度统一为 content_width。
    let content_width = width.saturating_sub(1).max(20);

    let fill = |value: &str, style: TextStyle, background: TuiColor| -> UiNode {
        let value = truncate_display_width(value, content_width);
        let pad = content_width.saturating_sub(text_display_width(&value));
        UiNode::styled_text(
            format!("{value}{}", " ".repeat(pad)),
            style.merge(&TextStyle::background(background)),
        )
    };
    // 左文本 + 右对齐文本，右侧文本放不下时隐藏。
    let two_column =
        |left: &str, right: Option<&str>, style: TextStyle, background: TuiColor| -> UiNode {
            let right = right.unwrap_or("");
            let right_width = text_display_width(right);
            let gap = 2;
            let (left_text, right_text) = if right_width > 0
                && text_display_width(left) + gap + right_width <= content_width
            {
                (left.to_string(), right.to_string())
            } else if right_width > 0 && right_width + gap + 6 <= content_width {
                (
                    truncate_display_width(left, content_width - right_width - gap),
                    right.to_string(),
                )
            } else {
                (truncate_display_width(left, content_width), String::new())
            };
            let pad = content_width
                .saturating_sub(text_display_width(&left_text) + text_display_width(&right_text));
            UiNode::styled_text(
                format!("{left_text}{}{right_text}", " ".repeat(pad)),
                style.merge(&TextStyle::background(background)),
            )
        };

    let mut rows: Vec<UiNode> = Vec::new();
    rows.push(fill(
        &format!(" △ {}", model.title),
        TextStyle::color(text),
        element,
    ));
    if let Some(subtitle) = &model.subtitle {
        for line in wrap_display_width(&format!("  {subtitle}"), content_width) {
            rows.push(fill(&line, TextStyle::color(muted), element));
        }
    }
    rows.push(fill("", TextStyle::color(text), element));

    if model.more_above > 0 {
        rows.push(fill(
            &format!("  ↑ {} more above", model.more_above),
            TextStyle::color(muted),
            element,
        ));
    }
    for row in &model.rows {
        if let Some(section) = &row.section {
            rows.push(fill(
                &format!("  {section}"),
                TextStyle::color(muted),
                element,
            ));
        }
        let prefix = if row.selected { "▸" } else { " " };
        let mark = if row.current { "✓" } else { " " };
        let left = format!(" {prefix} {mark} {}", row.label);
        // 选中行与权限询问的选项一样：警告色底；其它行用 menu 底。
        let (style, background) = if row.selected {
            (TextStyle::color_with_background(text, warning), warning)
        } else {
            (TextStyle::color_with_background(muted, menu), menu)
        };
        rows.push(two_column(
            &left,
            row.trailing.as_deref(),
            style,
            background,
        ));
    }
    if model.more_below > 0 {
        rows.push(fill(
            &format!("  ↓ {} more below", model.more_below),
            TextStyle::color(muted),
            element,
        ));
    }

    for field in &model.fields {
        let prefix = format!("  {:<10} ", field.label);
        let indent = " ".repeat(text_display_width(&prefix));
        let body_width = content_width
            .saturating_sub(text_display_width(&prefix))
            .max(1);
        let wrapped = wrap_display_width(&field.value, body_width);
        let wrapped = if wrapped.is_empty() {
            vec![String::new()]
        } else {
            wrapped
        };
        for (index, line) in wrapped.into_iter().enumerate() {
            let lead = if index == 0 {
                prefix.clone()
            } else {
                indent.clone()
            };
            rows.push(fill(
                &format!("{lead}{line}"),
                TextStyle::color(text),
                element,
            ));
        }
    }
    if let Some(choice) = &model.choice {
        let mut spans = format!("  {:<10} ", choice.label);
        for (index, option) in choice.options.iter().enumerate() {
            let chosen = index == choice.selected;
            spans.push_str(&if chosen {
                format!("[{option}]  ")
            } else {
                format!(" {option}   ")
            });
        }
        rows.push(fill(spans.trim_end(), TextStyle::color(warning), element));
    }
    if let Some(notice) = &model.notice {
        for line in wrap_display_width(&format!("  {notice}"), content_width) {
            rows.push(fill(&line, TextStyle::color(success), element));
        }
    }
    if let Some(position) = &model.position {
        rows.push(fill(
            &format!("  {position}"),
            TextStyle::color(muted),
            element,
        ));
    }
    rows.push(fill(
        &format!("  {}", model.footer),
        TextStyle::color(muted),
        element,
    ));

    // 太矮时保留标题与最后的提示，裁掉中间。
    let max_rows = max_rows.max(5);
    if rows.len() > max_rows {
        let tail = 2.min(rows.len());
        let head = max_rows.saturating_sub(tail + 1).max(1);
        let tail_rows: Vec<UiNode> = rows.split_off(rows.len() - tail);
        rows.truncate(head);
        rows.push(fill("  …", TextStyle::color(muted), element));
        rows.extend(tail_rows);
    }

    UiNode::Box {
        direction: crate::Direction::Column,
        padding_left: 1,
        children: vec![
            UiNode::styled_text(
                " ".repeat(content_width),
                TextStyle::color_with_background(warning, panel),
            ),
            UiNode::column(rows),
            UiNode::styled_text(" ".repeat(content_width), TextStyle::background(panel)),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(node: &UiNode) -> String {
        crate::Renderer::new(
            crate::Viewport::new(100, 40).unwrap(),
            crate::RenderOptions::snapshot(),
        )
        .render(node)
    }

    fn model() -> PanelModel {
        PanelModel {
            title: "Permissions".into(),
            subtitle: Some("Presets and this project's terminal rules".into()),
            rows: vec![
                PanelRow {
                    section: Some("Presets".into()),
                    label: "ask_external  Request approval".into(),
                    trailing: Some("ask_external".into()),
                    selected: true,
                    current: true,
                },
                PanelRow {
                    section: None,
                    label: "risk_only  Approve for me".into(),
                    trailing: Some("risk_only".into()),
                    selected: false,
                    current: false,
                },
                PanelRow {
                    section: Some("Project trust".into()),
                    label: "D:/proj".into(),
                    trailing: Some("untrusted".into()),
                    selected: false,
                    current: false,
                },
            ],
            more_above: 0,
            more_below: 3,
            fields: vec![],
            choice: None,
            notice: None,
            footer: "↑↓ move · Enter details · Esc close".into(),
            position: Some("1/6".into()),
        }
    }

    #[test]
    fn panel_renders_title_sections_marks_and_footer() {
        let out = text_of(&render_permission_panel(&model(), 80, 30));
        for needle in [
            "△ Permissions",
            "Presets",
            "▸ ✓ ask_external",
            "Project trust",
            "↓ 3 more below",
            "1/6",
            "Esc close",
        ] {
            assert!(out.contains(needle), "缺少 {needle}: {out}");
        }
    }

    #[test]
    fn trailing_text_is_right_aligned_to_the_same_column() {
        let out = text_of(&render_permission_panel(&model(), 80, 30));
        let col = |needle: &str| {
            out.lines()
                .find(|l| l.contains(needle))
                .map(|l| text_display_width(l.trim_end()))
        };
        assert_eq!(
            col("ask_external  Request"),
            col("risk_only  Approve"),
            "{out}"
        );
    }

    #[test]
    fn every_line_fits_the_terminal_width_even_when_narrow_or_wide_chars() {
        let mut m = model();
        m.rows[0].label = "非常长的中文预设名称非常长的中文预设名称非常长的中文预设名称".into();
        m.rows[2].label =
            "D:/a/very/long/path/that/keeps/going/and/going/and/going/forever/project".into();
        for width in [24, 40, 80] {
            let out = text_of(&render_permission_panel(&m, width, 30));
            for line in out.lines() {
                assert!(
                    text_display_width(line.trim_end()) <= width,
                    "宽 {width} 超出: {line:?}"
                );
            }
        }
    }

    #[test]
    fn detail_fields_wrap_and_choice_marks_the_selected_option() {
        let mut m = model();
        m.rows.clear();
        m.more_below = 0;
        m.fields = vec![PanelField {
            label: "Pattern".into(),
            value: "x".repeat(120),
        }];
        m.choice = Some(PanelChoice {
            label: "Choose".into(),
            options: vec!["Trust".into(), "Untrust".into()],
            selected: 1,
        });
        m.notice = Some("Project untrusted (this project only).".into());
        let out = text_of(&render_permission_panel(&m, 50, 30));
        assert!(
            out.contains("[Untrust]") && out.contains(" Trust "),
            "{out}"
        );
        assert!(
            out.replace(['\n', ' '], "").contains(&"x".repeat(120)),
            "详情里要完整折行显示"
        );
        assert!(out.contains("untrusted"), "{out}");
    }

    #[test]
    fn short_terminals_keep_title_and_footer() {
        let out = text_of(&render_permission_panel(&model(), 60, 6));
        assert!(
            out.contains("△ Permissions") && out.contains("Esc close"),
            "{out}"
        );
        assert!(out.lines().count() <= 8, "{out}");
    }
}
