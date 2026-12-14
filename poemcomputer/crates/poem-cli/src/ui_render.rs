//! CLI UI 公共渲染模块
//!
//! 按照设计规范实现统一的终端输出格式：
//! - 任务渲染器：● 标记 + 树形缩进
//! - Diff 渲染器：行号 + +/- 前缀 + ANSI 颜色
//! - Bash 渲染器：$ 提示符 + ⎿ 输出标记
//!
//! ## 设计规范
//! - 绿色 ●/✓：任务条目、成功操作、新增行
//! - 蓝色 ◐：运行中
//! - 红色 ✗/⊘：删除行、失败、拒绝
//! - 灰色 ○：待执行

use poem_i18n::t_with_params;
use std::path::Path;

// ============================================================================
// 状态图标常量（全局统一语义）
// ============================================================================

/// 成功/完成
pub const ICON_DONE: &str = "✓";
/// 运行中
pub const ICON_RUNNING: &str = "◐";
/// 待执行/排队
pub const ICON_PENDING: &str = "○";
/// 错误/失败
pub const ICON_ERROR: &str = "✗";
/// 拒绝
pub const ICON_REJECTED: &str = "⊘";
/// 任务块标题
pub const ICON_TREE_ITEM: &str = "●";
/// 任务从属项
pub const ICON_TREE_SUB: &str = "└";
/// Bash 输出
pub const ICON_BASH_OUTPUT: &str = "⎿";

// ============================================================================
// ANSI 颜色常量（符合设计规范的调色板）
// ============================================================================

/// ANSI 颜色转义序列
pub mod ansi {
    /// 重置所有样式
    pub const RESET: &str = "\x1b[0m";

    /// 绿色（任务标记、新增行）
    pub const GREEN: &str = "\x1b[32m";
    /// 亮绿色
    pub const GREEN_BRIGHT: &str = "\x1b[92m";

    /// 红色（删除行、错误）
    pub const RED: &str = "\x1b[31m";
    /// 亮红色
    pub const RED_BRIGHT: &str = "\x1b[91m";

    /// 黄色（常量、标识符）
    pub const YELLOW: &str = "\x1b[33m";
    /// 亮黄色
    pub const YELLOW_BRIGHT: &str = "\x1b[93m";

    /// 蓝色（链接）
    pub const BLUE: &str = "\x1b[34m";
    /// 亮蓝色
    pub const BLUE_BRIGHT: &str = "\x1b[94m";

    /// 洋红/粉色（关键字）
    pub const MAGENTA: &str = "\x1b[35m";
    /// 亮洋红
    pub const MAGENTA_BRIGHT: &str = "\x1b[95m";

    /// 青色（注释）
    pub const CYAN: &str = "\x1b[36m";
    /// 亮青色
    pub const CYAN_BRIGHT: &str = "\x1b[96m";

    /// 白色（普通文本）
    pub const WHITE: &str = "\x1b[37m";
    /// 亮白色
    pub const WHITE_BRIGHT: &str = "\x1b[97m";

    /// 灰色/暗白色（元信息、行号）
    pub const DIM: &str = "\x1b[90m";

    /// 粗体
    pub const BOLD: &str = "\x1b[1m";
    /// 下划线
    pub const UNDERLINE: &str = "\x1b[4m";
}

// ============================================================================
// 任务渲染器
// ============================================================================

/// 任务类型
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskKind {
    /// Shell 命令
    Bash,
    /// 文件更新
    Update,
    /// 文件新增
    Added,
    /// 文件删除
    Removed,
    /// 文本说明
    Text,
    /// 错误
    Error,
    /// 待办
    Todo,
}

impl TaskKind {
    /// 获取任务标记符号
    pub fn marker(&self) -> &'static str {
        "●"
    }

    /// 获取任务类型名称
    pub fn label(&self) -> &'static str {
        match self {
            TaskKind::Bash => "Bash",
            TaskKind::Update => "Update",
            TaskKind::Added => "Added",
            TaskKind::Removed => "Removed",
            TaskKind::Text => "",
            TaskKind::Error => "Error",
            TaskKind::Todo => "",
        }
    }
}

/// 任务渲染器
pub struct TaskRenderer {
    /// 是否启用 ANSI 颜色
    color: bool,
    /// 是否显示行号
    line_numbers: bool,
}

impl Default for TaskRenderer {
    fn default() -> Self {
        Self {
            color: true,
            line_numbers: false,
        }
    }
}

impl TaskRenderer {
    /// 创建新渲染器
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置是否启用颜色
    pub fn with_color(mut self, enable: bool) -> Self {
        self.color = enable;
        self
    }

    /// 设置是否显示行号
    pub fn with_line_numbers(mut self, enable: bool) -> Self {
        self.line_numbers = enable;
        self
    }

    /// 渲染任务标题行
    ///
    /// 格式：`● TaskType(args)` 或 `● 纯文本说明`
    pub fn render_task_header(&self, kind: TaskKind, content: &str) -> String {
        if self.color {
            if kind.label().is_empty() {
                format!(
                    "{}{}{} {}",
                    ansi::GREEN,
                    kind.marker(),
                    ansi::RESET,
                    content
                )
            } else {
                format!(
                    "{}{}{} {}({})",
                    ansi::GREEN,
                    kind.marker(),
                    ansi::RESET,
                    kind.label(),
                    content
                )
            }
        } else {
            if kind.label().is_empty() {
                format!("{} {}", kind.marker(), content)
            } else {
                format!("{} {}({})", kind.marker(), kind.label(), content)
            }
        }
    }

    /// 渲染子信息行（带 └ 连接符）
    ///
    /// 格式：`    └ 子信息内容`
    pub fn render_sub_info(&self, content: &str) -> String {
        if self.color {
            format!("    {} {}{}", ansi::DIM, content, ansi::RESET)
        } else {
            format!("    └ {}", content)
        }
    }

    /// 渲染变更统计
    pub fn render_change_stats(&self, added: usize, removed: usize) -> String {
        if self.color {
            format!(
                "    {}Added {} lines, removed {} lines{}",
                ansi::DIM,
                added,
                removed,
                ansi::RESET
            )
        } else {
            format!("    └ Added {} lines, removed {} lines", added, removed)
        }
    }
}

// ============================================================================
// Diff 渲染器
// ============================================================================

/// Diff 行类型
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    /// 上下文行（无变化）
    Context,
    /// 新增行
    Added,
    /// 删除行
    Removed,
}

/// Diff 渲染器
pub struct DiffRenderer {
    /// 是否启用 ANSI 颜色
    color: bool,
    /// 是否显示行号
    line_numbers: bool,
    /// 上下文行数（前后保留多少行）
    context_lines: usize,
}

impl Default for DiffRenderer {
    fn default() -> Self {
        Self {
            color: true,
            line_numbers: true,
            context_lines: 3,
        }
    }
}

impl DiffRenderer {
    /// 创建新渲染器
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置是否启用颜色
    pub fn with_color(mut self, enable: bool) -> Self {
        self.color = enable;
        self
    }

    /// 设置是否显示行号
    pub fn with_line_numbers(mut self, enable: bool) -> Self {
        self.line_numbers = enable;
        self
    }

    /// 渲染单行 diff
    ///
    /// 格式：`    LINE_NUM +CONTENT` 或 `    LINE_NUM -CONTENT`
    pub fn render_line(&self, line_num: usize, kind: DiffLineKind, content: &str) -> String {
        let prefix = match kind {
            DiffLineKind::Context => " ",
            DiffLineKind::Added => "+",
            DiffLineKind::Removed => "-",
        };

        if self.color {
            let (num_color, prefix_color) = match kind {
                DiffLineKind::Context => (ansi::DIM, ansi::WHITE),
                DiffLineKind::Added => (ansi::DIM, ansi::GREEN),
                DiffLineKind::Removed => (ansi::DIM, ansi::RED),
            };

            if self.line_numbers {
                format!(
                    "    {}{:>4}{} {}{}{}{}",
                    num_color,
                    line_num,
                    ansi::RESET,
                    prefix_color,
                    prefix,
                    content,
                    ansi::RESET
                )
            } else {
                format!("    {}{}{}{}", prefix_color, prefix, content, ansi::RESET)
            }
        } else {
            if self.line_numbers {
                format!("    {:>4} {}{}", line_num, prefix, content)
            } else {
                format!("    {}{}", prefix, content)
            }
        }
    }

    /// 渲染省略行
    pub fn render_ellipsis(&self) -> String {
        if self.color {
            format!("    {}...{}", ansi::DIM, ansi::RESET)
        } else {
            "    ...".to_string()
        }
    }

    /// 渲染文件变更块
    ///
    /// 输入为 (old_line_num, new_line_num, kind, content) 迭代器
    pub fn render_diff_block<'a, I>(&self, lines: I) -> String
    where
        I: Iterator<Item = (usize, usize, DiffLineKind, &'a str)>,
    {
        let mut output = Vec::new();
        let mut _prev_kind = None;
        let mut context_count = 0;

        for (old_line, new_line, kind, content) in lines {
            // 检查是否需要插入省略号（连续上下文行超过阈值时）
            if kind == DiffLineKind::Context {
                context_count += 1;
                if context_count > self.context_lines * 2 + 1 {
                    continue;
                }
            } else {
                // 如果之前跳过了上下文行，插入省略号
                if context_count > self.context_lines * 2 + 1 {
                    output.push(self.render_ellipsis());
                }
                context_count = 0;
            }

            // 选择行号（新增用新行号，删除用旧行号）
            let line_num = match kind {
                DiffLineKind::Added => new_line,
                DiffLineKind::Removed => old_line,
                DiffLineKind::Context => new_line,
            };

            output.push(self.render_line(line_num, kind, content));
            _prev_kind = Some(kind);
        }

        output.join("\n")
    }
}

// ============================================================================
// Bash 渲染器
// ============================================================================

/// Bash 渲染器
pub struct BashRenderer {
    /// 是否启用 ANSI 颜色
    color: bool,
}

impl Default for BashRenderer {
    fn default() -> Self {
        Self { color: true }
    }
}

impl BashRenderer {
    /// 创建新渲染器
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置是否启用颜色
    pub fn with_color(mut self, enable: bool) -> Self {
        self.color = enable;
        self
    }

    /// 渲染命令输入行
    ///
    /// 格式：`$ command`
    pub fn render_input(&self, command: &str) -> String {
        if self.color {
            format!("{}$ {}{}", ansi::GREEN, command, ansi::RESET)
        } else {
            format!("$ {}", command)
        }
    }

    /// 渲染命令输出行
    ///
    /// 格式：`⎿ output line`
    pub fn render_output(&self, line: &str) -> String {
        if self.color {
            format!("{}⎿ {}{}", ansi::DIM, line, ansi::RESET)
        } else {
            format!("⎿ {}", line)
        }
    }

    /// 渲染退出码
    pub fn render_exit_code(&self, code: i32) -> String {
        if self.color {
            let text = t_with_params("cli.uiRender.exitCode", &[("code", &code.to_string())]);
            if code == 0 {
                format!("  {}{}{}", ansi::GREEN, text, ansi::RESET)
            } else {
                format!("  {}{}{}", ansi::RED, text, ansi::RESET)
            }
        } else {
            format!(
                "  {}",
                t_with_params("cli.uiRender.exitCode", &[("code", &code.to_string())])
            )
        }
    }

    /// 渲染超时标记
    pub fn render_timeout(&self, timeout_secs: u64) -> String {
        if self.color {
            format!(
                "  {}(Timeout {}s){}",
                ansi::YELLOW,
                timeout_secs,
                ansi::RESET
            )
        } else {
            format!("  (Timeout {}s)", timeout_secs)
        }
    }
}

// ============================================================================
// 辅助函数
// ============================================================================

/// 截断过长文本，保留前后部分
pub fn truncate_text(text: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max_lines {
        text.to_string()
    } else {
        let half = max_lines / 2;
        let mut result = lines[..half].join("\n");
        result.push_str("\n...\n");
        result.push_str(&lines[lines.len() - half..].join("\n"));
        result
    }
}

/// 格式化文件路径（相对路径）
pub fn format_path<P: AsRef<Path>>(path: P, base: Option<&Path>) -> String {
    let path = path.as_ref();
    if let Some(base) = base {
        if let Ok(relative) = path.strip_prefix(base) {
            return relative.display().to_string();
        }
    }
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_task_header() {
        let renderer = TaskRenderer::new();
        let output = renderer.render_task_header(TaskKind::Bash, "cargo check");
        assert!(output.contains("Bash"));
        assert!(output.contains("cargo check"));
    }

    #[test]
    fn test_diff_line() {
        let renderer = DiffRenderer::new();
        let added = renderer.render_line(100, DiffLineKind::Added, "fn new() {");
        assert!(added.contains("+"));
        assert!(added.contains("fn new()"));

        let removed = renderer.render_line(50, DiffLineKind::Removed, "old code");
        assert!(removed.contains("-"));
    }

    #[test]
    fn test_bash_render() {
        let renderer = BashRenderer::new();
        let input = renderer.render_input("cargo build");
        assert!(input.contains("$"));
        assert!(input.contains("cargo build"));

        let output = renderer.render_output("Compiling...");
        assert!(output.contains("⎿"));
    }
}
