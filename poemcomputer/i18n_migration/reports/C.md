# 块 C 迁移报告（进度：部分完成，交接中）

## 1. 已处理文件
- `memos_postgres_runtime.rs`：完成。scan 从 59 降到 1（剩余 1 条是有意跳过，见第 2 节）。共迁移 105 个键。
- 其余 37 个文件未动：`memory.rs` 起至 `agent_authoring.rs` 止，按 `block_C_files.txt` 顺序。

## 2. 跳过清单
- `memos_postgres_runtime.rs:122`，原文 `configured PostgreSQL Cube scope does not match current principal`。原因：测试 `assert!(backend.get("id").unwrap_err().contains("current principal"))`（约 2198–2246 行）依赖该子串，且默认语言为中文，迁移会改变测试所依赖的英文输出。保持原样。
- 测试代码（`#[cfg(test)]` 之后）未改动。
- 第 2058 行 `request.memory_scope.as_str()`、第 1941 行 `"All"`、第 706 行 `"currentSessionId"` 等是协议/数据值，未改动。

## 3. 片段与校验
- 片段文件：`D:/poem/poemcomputer/i18n_migration/fragments/C.json`（105 键，en/zh 键集一致，与源码中 `cli.memosPostgresRuntime.*` 键集完全一致）。
- `check_fragment.py` 输出：`105 keys OK`。

## 4. 给主 agent 的编译注意事项
- 文件顶部已新增 `use poem_i18n::{t, t_with_params};`。
- `t()` 返回 `String`。所有 `.ok_or("...")?`、`.map_err(|_| "...".into())` 已改为 `t(...)`，错误类型为 `String`，应可编译。
- 需要确认的类型：
  - `DurableSchedulerQueue::enqueue` 返回 `CliError`，已用 `e.to_string()`。
  - `plan_cluster` 返回 `SideQueryError`，已用 `error.to_string()`。
  - `task` 在 `optimize_task`/`cluster` 路径中是 `String`，已用 `task.as_str()`；`optimize` 中的 `task` 是 `String`，也已用 `task.as_str()`。
  - 若 `fail(...)` 的参数类型不是 `String`，第 1338 行 `fail(t(...))` 需要检查。
- 本文件没有运行 cargo，以上均为静态检查。
- `t_with_params` 的参数值一律为 `&str`；`index.to_string().as_str()` 是临时值，放在同一语句内，应可通过借用检查。

## 5. 剩余文件（需派人接手，按清单顺序）
`memory.rs`, `insights.rs`, `plugin_transaction.rs`, `memos_feedback_graph_runtime.rs`, `ide.rs`, `memos_preference_storage.rs`, `tasks.rs`, `multimodal.rs`, `auth.rs`, `mcp_failure_supervisor.rs`, `memos_reader_runtime.rs`, `memos_fusion_storage.rs`, `memos_structured_recall_runtime.rs`, `mcp_settings_guard.rs`, `memos_cube_worker.rs`, `model_agent_hook.rs`, `computer.rs`, `export.rs`, `process_entry.rs`, `memos_cube_repository.rs`, `remote_env.rs`, `permissions.rs`, `mcp_workspace_registry.rs`, `model.rs`, `memos_rate_runtime.rs`, `permission_updates.rs`, `hooks.rs`, `config.rs`, `android_forward.rs`, `usage.rs`, `summary.rs`, `prompt_operation.rs`, `install_github_app.rs`, `exit.rs`, `command.rs`, `agent_authoring.rs`

## 6. 经验提醒（给接手者）
- `scan.py` 只能检测字符串字面量中的部分模式，不覆盖 `.ok_or("...")`、`.map_err(|_| "...".into())`、`Err("...".into())`、`format!` 中以变量插值的句子。这些需要用 Grep 手动补查（例如 `grep -n 'ok_or("\|\.into())\|map_err(|_| "\|Err("'`）。
- `memos_postgres_runtime.rs` 中有大量"`format!` + 变量"与 `ok_or` 字面量，需要逐条核对是否使用 `.as_str()` / `.to_string()`。
- 键名前缀约定为 `cli.<文件名去掉 .rs>.<含义>`（驼峰），如 `cli.memosPostgresRuntime.invalidPort`。
