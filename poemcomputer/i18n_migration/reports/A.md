# 块 A 迁移报告（部分完成，已停在第 2 个文件之前）

## 1. 已处理文件及条数
- `memos_polardb_cube.rs`：scan 原报 61 条，剩余 1 条（见下方跳过清单）；另外 grep 补出 13 处 scan 漏报的 `ok_or("...")` / `map_err(|_| "...")` 形式错误文案，也已迁移。源码中共 104 处 `cli.memosPolardbCube.` 调用，对应 97 个不同键（部分键被多处复用）。
  - 新增 `use poem_i18n::{t, t_with_params};`。
  - 片段键统一前缀 `cli.memosPolardbCube.`，共 97 个键（部分文案共用同一键）。

未处理（剩余 38 个文件，按清单顺序）：
memos_openai_runtime.rs, chrome.rs, plugin_commands.rs, mcp.rs, session_agent_state.rs, memos_update_runtime.rs, memos_feedback_runtime.rs, memos_skill_oss.rs, memos_llm_factory.rs, agent_worktree.rs, mcp_source_guard.rs, memos_os_runtime.rs, teleport.rs, rewind.rs, skill_enable_guard.rs, memos_reader_factory.rs, permission_preset_commands.rs, tui_app.rs, memos_tool_trajectory_runtime.rs, fast.rs, memos_multimodal_pipeline.rs, agent_runtime.rs, memos_structure_storage.rs, tag.rs, plugin_group_transaction.rs, mcp_oauth_broker.rs, doctor.rs, commit.rs, add_dir.rs, stats.rs, memos_rabbitmq_runtime.rs, hook_commands.rs, cross_session_transport.rs, branch.rs
（`tui_app.rs` 尚未动过，需按简报只看 scan 列出的行。）

## 2. 跳过清单
- `memos_polardb_cube.rs:468` 原文 `"PolarDB keyword scope search failed"`，位于 `tracing::warn!(%error, %scope, "...")` 中。属于日志文案，按简报"日志字段/错误码保持稳定"的规则跳过，不改。

## 3. 片段文件与校验
- 片段：`D:/poem/poemcomputer/i18n_migration/fragments/A.json`
- `check_fragment.py` 输出：`97 keys OK`
- 额外核对：源码中使用的 `cli.memosPolardbCube.*` 键（97 个）与片段 en 键集完全一致（无缺失、无多余）。

## 4. 给主 agent 的编译注意点（未运行 cargo，均为人工审读）
- 所有 `ok_or(...)` 中 `t(...)` 返回 `String`，对应的函数错误类型都是 `String`，`?` 可直接用。已确认 `failure` 闭包接收 `String`（`crate::CliError::Config { reason }`），`failure(t(...))` 类型正确。
- `enqueue` 返回的是 `crate::CliError`（不是 String）。对应处已改为 `e.to_string().as_str()`，请勿改回 `e.as_str()`。
- `t_with_params` 的参数值需要 `&str`。代码里所有 `e` 均为 `String`（`optimize_task`、`flush_organization_outbox`、`organize_with_task` 等返回 `Result<_, String>`），用的是 `e.as_str()`；`serde_json::Error` 那处用的是 `e.to_string().as_str()`。
- `ok_or(t(...))` 会在不报错时也求值，相比原来的 `&str` 多一次 String 分配，性能影响可忽略。
- `fail(t(...))`：`fail` 的参数是 `String`（`SideQueryError::RequestFailed { reason }`），与 `t` 返回类型一致。
- 没有新增 `use`，除了 `use poem_i18n::{t, t_with_params};`，该导入只加在了文件顶部。
- 需要主 agent 编译确认的一处：第 ~1077 行附近 `self.reranker.ok_or(t(...))?.rerank(` 的链式调用，原本是 `&str` 的 `ok_or`，现在是 `String`，类型应无问题，但请编译确认。
