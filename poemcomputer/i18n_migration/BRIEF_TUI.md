# tui_app.rs 分段迁移补充简报（先读 BRIEF.md，本文件只补充差异）

`D:/poem/poemcomputer/crates/poem-cli/src/tui_app.rs` 约 45000 行，是 TUI 主文件。有 3 个 agent **同时修改这一个文件**，
各自只负责一段行号范围。规则：

1. **只处理你范围内的行**（用 `python D:/poem/poemcomputer/i18n_migration/scan.py tui_app.rs` 列出，按行号筛选）。
   别人的范围内的条目一概不碰，即使你看到了。
2. 修改一律用 Edit，且 old_string 要包含足够上下文以唯一匹配；**Edit 前先 Read 目标行附近**（别人可能刚改过，行号会漂移，
   以文本为准，不以行号为准）。如果 Edit 报"不唯一"，加上下文再试。
3. **文件顶部的 `use poem_i18n::{t, t_with_params};` 已经存在**（第 77 行），不要再加、不要动。
4. 只改第一个真正的测试模块 `#[cfg(test)] mod tests {` 之前的生产代码。`#[cfg(test)]` 在 895 行附近只是个辅助项，其后到约 24811 行仍是生产代码。
5. 你的翻译片段文件是你自己的 `fragments/<X>.json`，键前缀统一用 `cli.tui.`，并在后面加一个**你自己段的标识**避免互相撞键：
   - 段 T1 用 `cli.tui.s1.<含义>`，段 T2 用 `cli.tui.s2.<含义>`，段 T3 用 `cli.tui.s3.<含义>`。
6. 注意这是**弹窗、状态栏、提示、帮助**等界面文案，有大量带 `{}` 的 `format!`，要转成命名占位符的 `t_with_params`。
7. 这个文件的测试大量依赖英文原文（如 `contains("Esc 停止")`、权限弹窗选项、状态栏文字）。凡是你拿不准会不会被测试用 `contains`/`assert_eq!` 依赖的，
   先 `grep -n "那段英文" tui_app.rs` 看测试里有没有（测试模块在 24811 行之后）。有依赖就保持 en 为原文，不改测试。
8. 不要翻译：`UiNode` 里的纯符号/图标/分隔线，键盘快捷键名（Esc、Enter、Shift+Tab），`/command` 命令名，
   `"destination": "session"` 这类 JSON 协议值，发给模型的文本。
9. 括号配平：之前出过把 `format!(` 留在 `t_with_params(...)` 外面、或 `t_with_params(...)` 后多一个 `)` 的错误。每个 Edit 后检查。
