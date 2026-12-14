# H3b 迁移报告（部分完成，已停止）

## 停止原因
Bash 工具被自动权限分类器拒绝（两次调用均被拒），因此无法运行：
- `scan.py` / `scan2.py`（每次改完文件后的扫描确认）
- `check_fragment.py`（片段校验）
- `check_keys.py`（缺失键核对）
- 读取 `https://xxtf.baby/howto/work-habits.md`（工作习惯指南，同样被拒，未绕过）

改用 Read / Grep / Edit / Write 手动完成扫描和修改。由于无法运行 check_keys.py，键的完整性只做了 Grep 级别的人工核对，**尚未通过脚本验证**。

## 已完成文件
1. `memos_cube_worker.rs`：7 处迁移（全部为 `reason:` 字段中的错误文案）
   - 新增 `use poem_i18n::t;`
   - 键：`cli.memosCubeWorker.invalidDispatchLimit`、`exitedBeforeStartup`、`stopped`、`exited`、`panicked`、`invalidWorkerOptions`、`requiresNonActivation`
   - 未改（有意保留，见下方跳过清单）：`format!("{name}: {error}")` 与 `format!("{cube}: {error}")` 等仅拼接动态值的字符串；`tracing::warn!` 日志；`cube_config` / `mem_update` 等 label 标识符。
   - 该文件无 `#[cfg(test)]` 测试模块；grep 未发现任何测试断言这些文案。

## 片段文件
`D:/poem/poemcomputer/i18n_migration/fragments/H3b.json`：已写入上述 7 个键（en 为原英文原文，zh 为简体中文）。未运行 check_fragment.py。
键名 `cli.memosCubeWorker.*` 在片段目录和 GUI 语言文件中均无重复（已 grep）。

## 跳过清单
| 文件:行号 | 原文 | 原因 |
|---|---|---|
| memos_cube_worker.rs:135 | `format!("{name}: {error}")` | 仅拼接动态值，无可译句子；保留 |
| memos_cube_worker.rs:206 | `format!("{cube}: {error}")` | 同上 |
| memos_cube_worker.rs:132 / 173 / 203 | `"cube_config"` / `"mem_update"` / `phase.into()` 等 | 机器可读 label，协议标识 |
| memos_cube_worker.rs:304 | `tracing::warn!(... "Cube worker shutdown failed")` | 日志，按简报保留 |
| memos_cube_worker.rs:263 | `"Cube worker exited before startup completed"` 的 `_ =>` 分支 | 已迁移为 `t(...)`（不算跳过，列出以便核对） |

## 剩余文件（未处理）
auth.rs, terminal_setup.rs, mcp.rs, permissions.rs, memos_multimodal_fine_runtime.rs, memos_dream_inference.rs, plugin_enable_guard.rs, rate_limit_options.rs, typed_plan_runtime.rs, hooks.rs, effort.rs, teleport.rs, mcp_runtime_controller.rs, memos_cube_runtime.rs, memos_polardb_cube.rs, command.rs, context.rs, memos_embedding_runtime.rs, memos_service_runtime.rs, files.rs

（memos_service_runtime.rs、memos_cube_runtime.rs、memos_polardb_cube.rs 为前序 agent 处理过大半，未动，需先用 scan.py 扫描确认剩余漏项。）

## 给主 agent 的编译注意事项
- `memos_cube_worker.rs` 新增 `use poem_i18n::t;`，`t(...)` 返回 `String`，已替换的 `reason:` 字段类型均为 `String`，无需 `.into()`。
- 未运行 cargo，编译未验证。
- 需要主 agent 在有 Bash 权限时执行：`python scan.py memos_cube_worker.rs`、`scan2.py memos_cube_worker.rs`、`check_fragment.py .../fragments/H3b.json`、`check_keys.py`。
