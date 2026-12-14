# H3c 迁移报告（部分完成，已按上下文上限停下）

Bash 正常可用，scan.py / scan2.py / check_fragment.py / check_keys.py 均成功运行，未出现"Bash 被拒"。所有修改均为 Edit 手动完成，未运行 cargo，未删除文件。

## 1. 已完成文件（9 个）及迁移条数

| 文件 | 迁移条数 | 说明 |
|---|---|---|
| auth.rs | 2 | `login: cannot resolve parent directory`、`Account API returned` |
| terminal_setup.rs | 6 | Terminal.app 的 4 类错误/恢复信息（含 2 个 `{}` 路径占位） |
| mcp.rs | 4 | grant 拒绝、unknown server、非 stdio、consent 变更失败 |
| permissions.rs | 1 | permission mode 无可写设置路径 |
| memos_multimodal_fine_runtime.rs | 4 | 4 处 `ok_or`/`map_err` 文案，新增 `use poem_i18n::t;` |
| plugin_enable_guard.rs | 3 | 插件启用设置相关错误，新增 `use poem_i18n::t;` |
| rate_limit_options.rs | 2 | `Upgrade your plan`、`Stop and wait for limit to reset`（英文原文保持不变，测试依赖） |
| typed_plan_runtime.rs | 3 | read/MCP 续传被拒、游标不匹配 |
| effort.rs | 2 | effort auto / effort {level} 无可写设置路径，新增 `use poem_i18n::{t, t_with_params};` |

合计迁移 27 个键（片段 27 条，en/zh 键集一致）。

scan 与 scan2 剩余情况：terminal_setup.rs、memos_multimodal_fine_runtime.rs、effort.rs、rate_limit_options.rs、typed_plan_runtime.rs、plugin_enable_guard.rs 两个扫描器均为 0（plugin_enable_guard.rs 的 scan 剩 0，scan2 剩 0）。

## 2. 跳过清单

- auth.rs：`key=value`/状态行，如 `login: local-api-key`、`login: oauth`、`logout: local`、`auth: status`、`note=...`、`api_key_creation=skipped ({e})`，属机器可读输出，保留。
- mcp.rs:1050 `outcome_unknown: {method}; automatic replay disabled; {reason}`：`outcome_unknown:` 为稳定错误前缀标记，保留。
- mcp.rs 其余：`mcp: servers`、`mcp: enable/approve/disable`、`hint=Use poem mcp list ...`，属输出头和机器可读行，保留。
- permissions.rs：`PoemAI permissions`（输出标题，两处）、`permissions: add/remove`、`mode=`，保留。
- hooks.rs：`hooks: read-only HooksConfigMenu catalog`、`hook: event={}`，机器可读，保留。
- teleport.rs：`teleport: plan`、`Poem teleport session`，输出标识，保留。
- rate_limit_options.rs：`dialog_title=`、`next=`、`result=ok`，key=value 输出，保留。
- effort.rs 与 vim.rs/advisor.rs：这些"requires writable TS user settings path" 字符串属于其它文件的同类文案，本块仅处理 effort.rs。

## 3. 片段文件与校验

- 片段路径：D:/poem/poemcomputer/i18n_migration/fragments/H3c.json（27 个键，en/zh 一致）
- `check_fragment.py`：输出 `27 keys OK`
- 手工核对：9 个已改文件里所有 `cli.*` 键均可在 H3c.json 或 en-US.json 中找到，缺失为 0。
- `check_keys.py` 当前仅报告 auth.rs 两个键缺失，原因是它只检查语言文件而不读片段；这两个键在 H3c.json 中已存在，合并片段后即消失。

## 4. 测试依赖与中文断言

- rate_limit_options.rs 的测试（约第 195–241 行）用 `contains("option_1=cancel:Stop and wait for limit to reset")`、`contains("option_2=upgrade:Upgrade your plan")` 断言英文。`en` 保持原文，默认英文下仍通过。
- 未发现测试断言中文的情况。
- effort.rs 与 vim.rs 中的 "writable TS user settings path" 相关断言：vim.rs:217 断言英文 `"writable TS user settings path"`，与本块无关，未改动。

## 5. 未处理的文件（11 个，剩余）

仅对以下 11 个文件做了扫描，未修改，未处理：
- memos_dream_inference.rs（scan 4 / scan2 4）
- mcp_runtime_controller.rs（scan 2 / scan2 0）
- memos_embedding_runtime.rs（scan 0 / scan2 1）
- command.rs（scan 1 / scan2 0）
- context.rs（scan 0 / scan2 1）
- files.rs（scan 1 / scan2 0）
- hooks.rs（scan 2 / scan2 0）
- teleport.rs（scan 2 / scan2 0）
- memos_service_runtime.rs（scan 1 / scan2 0）
- memos_cube_runtime.rs（scan 0 / scan2 1）
- memos_polardb_cube.rs（scan 1 / scan2 0）

注意：memos_service_runtime.rs、memos_cube_runtime.rs、memos_polardb_cube.rs 已被前任处理，剩余量很少，需要确认是否为误报。

## 6. 主 agent 编译时需要留意的点

- auth.rs 与 terminal_setup.rs、mcp.rs、permissions.rs 已有 `use poem_i18n::{t, t_with_params};`，无需新增。
- memos_multimodal_fine_runtime.rs 新增了 `use poem_i18n::t;`；该文件中 `ok_or_else(|| t(...))` 返回 `String`，函数返回类型为 `Result<_, String>`，类型应一致。
- plugin_enable_guard.rs 新增了 `use poem_i18n::t;`，`Err(t(...))` 返回 `String`，与该处 `Result<_, String>` 一致。
- rate_limit_options.rs 新增了 `use poem_i18n::t;`，`RateLimitOption.label` 为 `String`，与 `t()` 返回值匹配。
- effort.rs 新增了 `use poem_i18n::{t, t_with_params};`；`reason` 字段是 `String`，使用的是 `t(...)` 与 `t_with_params(...)`，无 `.to_string()` 冗余。
- typed_plan_runtime.rs 中 `WorkflowError::TaskFailed` / `InvalidWorkflow` 的参数为 `String`，改为 `t(...)` 后已去掉 `.to_string()`。
- mcp.rs 中 `consentChangeFailed` 使用了 `reason.as_str()`，`reason` 来自 `map_err(|reason| ...)`，类型为 `String`，已确认。
- 未运行 cargo，编译未验证。
