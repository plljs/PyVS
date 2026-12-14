//! 补全列表单行的布局：命令名靠左，说明靠右对齐到行尾。
//!
//! 只做宽度计算，不涉及颜色和渲染；用显示宽度（中文占两列）而不是字符数，
//! 所以中英文说明都能严格对齐到同一列。

use crate::text_width::{text_display_width, truncate_display_width};

/// 说明至少要有这么多列才值得显示，太窄就只显示命令名。
pub const MIN_DESCRIPTION_COLUMNS: usize = 8;
/// 命令名和说明之间至少留的空格数。
pub const MIN_GAP: usize = 2;

/// 一行补全的布局结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionRow {
    /// 命令名（可能已按宽度截断）。
    pub label: String,
    /// 命令名与说明之间的填充空格数（说明靠右时用来撑开）。
    pub gap: usize,
    /// 说明（已按剩余宽度截断）；放不下时为 `None`。
    pub description: Option<String>,
}

/// 把说明里的换行、多余空白折叠成单个空格，避免破坏单行布局。
fn normalize(description: &str) -> String {
    description.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 计算一行补全。
///
/// - `total_width`：这一行（不含前面的指针/图标）可用的总列数。
/// - `label_cap`：命令名最多占的列数。
/// - `description_cap`：说明最多占的列数（再宽也不会把说明拉得太长）。
///
/// 说明右对齐：`label + gap + description` 的总显示宽度恰好等于 `total_width`；
/// 空间不够时先截断说明，仍不够（少于 `MIN_DESCRIPTION_COLUMNS`）就整个隐藏说明。
pub fn layout_completion_row(
    label: &str,
    description: Option<&str>,
    total_width: usize,
    label_cap: usize,
    description_cap: usize,
) -> CompletionRow {
    let label = truncate_display_width(label, total_width.min(label_cap));
    let label_width = text_display_width(&label);
    let Some(description) = description.map(normalize).filter(|text| !text.is_empty()) else {
        return CompletionRow {
            label,
            gap: 0,
            description: None,
        };
    };
    let room = total_width.saturating_sub(label_width + MIN_GAP);
    if room < MIN_DESCRIPTION_COLUMNS {
        return CompletionRow {
            label,
            gap: 0,
            description: None,
        };
    }
    let shown = if text_display_width(&description) > room.min(description_cap) {
        // 截断时用省略号收尾，让用户知道说明没显示完。
        let cap = room.min(description_cap);
        format!(
            "{}…",
            truncate_display_width(&description, cap.saturating_sub(1))
        )
    } else {
        description
    };
    let gap = total_width
        .saturating_sub(label_width + text_display_width(&shown))
        .max(MIN_GAP);
    CompletionRow {
        label,
        gap,
        description: Some(shown),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn total(row: &CompletionRow) -> usize {
        text_display_width(&row.label)
            + row.gap
            + row
                .description
                .as_deref()
                .map(text_display_width)
                .unwrap_or(0)
    }

    #[test]
    fn description_is_right_aligned_to_the_full_width() {
        for width in [40, 60, 80, 120] {
            let row = layout_completion_row("/help", Some("Show help"), width, 32, 54);
            assert_eq!(total(&row), width, "宽度 {width}");
            assert_eq!(row.description.as_deref(), Some("Show help"));
        }
    }

    #[test]
    fn all_rows_end_at_the_same_column_regardless_of_label_length() {
        let rows = [
            layout_completion_row("/help", Some("Show help"), 60, 32, 54),
            layout_completion_row("/permissions", Some("Manage permissions"), 60, 32, 54),
            layout_completion_row("/m", Some("短说明"), 60, 32, 54),
        ];
        for row in &rows {
            assert_eq!(total(row), 60, "{row:?}");
        }
    }

    #[test]
    fn chinese_descriptions_align_by_display_width_not_char_count() {
        let row = layout_completion_row("/权限", Some("查看和管理权限预设"), 50, 32, 54);
        assert_eq!(total(&row), 50);
        let english = layout_completion_row("/ab", Some("Manage presets"), 50, 32, 54);
        assert_eq!(total(&english), 50);
    }

    #[test]
    fn long_descriptions_are_truncated_with_an_ellipsis_and_still_aligned() {
        let long = "A very long description that cannot possibly fit on a narrow terminal line";
        let row = layout_completion_row("/help", Some(long), 40, 32, 54);
        let shown = row.description.as_deref().unwrap();
        assert!(shown.ends_with('…'), "{shown}");
        assert_eq!(total(&row), 40);
        let zh = layout_completion_row(
            "/help",
            Some("这是一段很长很长很长很长很长很长很长的中文说明文字"),
            36,
            32,
            54,
        );
        assert!(zh.description.as_deref().unwrap().ends_with('…'));
        assert_eq!(total(&zh), 36);
    }

    #[test]
    fn description_is_hidden_when_there_is_not_enough_room() {
        let row = layout_completion_row("/help", Some("Show help"), 12, 32, 54);
        assert_eq!(row.description, None);
        assert_eq!(row.gap, 0);
        let none = layout_completion_row("/help", None, 80, 32, 54);
        assert_eq!(none.description, None);
    }

    #[test]
    fn multiline_or_padded_descriptions_are_collapsed_to_one_line() {
        let row = layout_completion_row("/x", Some("  first\n  second   third "), 60, 32, 54);
        assert_eq!(row.description.as_deref(), Some("first second third"));
    }

    #[test]
    fn long_labels_are_capped_and_never_overflow() {
        let long = "/".to_string() + &"a".repeat(80);
        let row = layout_completion_row(&long, Some("desc description"), 50, 32, 54);
        assert!(text_display_width(&row.label) <= 32);
        assert!(total(&row) <= 50);
    }
}
