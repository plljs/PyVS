# H5b 报告

## 1. 已处理文件与迁移条数（新增 24 个键，fragments/H5b.json）
- advisor.rs: 2（reason 两处，含占位符 model）
- command_kernel.rs: 3（usage/diff/tasks 用法）
- branch.rs: 1
- config.rs: 1
- cost.rs: 2（标题与 TS 等效说明）
- share.rs: 1（占位符 id）
- cross_session_transport.rs: 1
- process_entry.rs: 6（Prometheus 启动/监听、OTLP 启动/失败、Computer Use 拒绝、MCP 停止；均为 eprintln 用户可见）
- plugin_group_transaction.rs: 2
- memos_update_runtime.rs: 2（ok_or 改为 ok_or_else）
- memos_scheduler_runtime.rs: 1
- session.rs: 2（bundle 无效、多标题匹配）

未动（无需迁移或已完成）：memos_redis_scheduler/config_assist/plugin_index_revision/model_agent_hook/plan/export（按指示不动）。

## 2. 跳过清单
- ide.rs:67,87,141,277,607 `ide: status/list/selector/open/installed`；:290 `message=...`：机器可读输出，跳过。
- memos_multimodal_pipeline.rs:173,517,538,572,581：全部为 tracing::warn 日志，跳过。
- session.rs:51,55,176 `session: ...` / `resume: ...`：机器可读输出，跳过。
- session.rs:142,165 中文输出 `工作区：` / `会话 ID：...`：**测试依赖**，session.rs:1916 与 2990 断言中文 `会话 ID：session-real`、`会话 ID：resume-first`，不能改；已跳过。主 agent 请注意此中文断言测试（建议给这些测试加 scoped_language，或保持原样）。
- session.rs:477 之外 `Found ... sessions matching` 的测试 session.rs:2843 断言英文，en 保持原文，仍通过。
- mcp_failure_supervisor.rs:51,60,76：**逻辑依赖**，`error.contains("quota")` / `contains("budget is full")` 用于分类错误，翻译会破坏分支；另 `Err(...)` 字符串在 load/change 中被直接写入 host_errors，整体跳过。
- process_entry.rs:331 之外无其它跳过；`init_startup_language` 行未动。
- plugin_group_transaction.rs:45 `committed_recovery_pending: {error}`：机器可读前缀，跳过。
- plugin_repair_fence.rs:51 `repair_in_progress: ...`：机器可读前缀，跳过（不在 H5b 清单内本就不改；仅记录）。
- config.rs:66 `config: list`、fast.rs:99,103,104、agent_worktree.rs:167,216、command_kernel.rs 之外的 `hint=`/tracing：均为机器可读或 tracing，跳过。
- memos_scheduler_runtime.rs:214、compound_ai_config.rs:266、memos_skill_files.rs 全部 tracing，跳过。
- cost.rs/share.rs 的测试断言保留英文，en 为原文，仍通过。

## 3. 片段与校验
- 片段：D:/poem/poemcomputer/i18n_migration/fragments/H5b.json（24 键，en/zh 占位符一致，与其它片段无冲突）
- `check_fragment.py`: `24 keys OK`
- `check_keys.py` 只核对语言文件 en-US/zh-CN，不读取片段，因此本块新键显示为 MISSING 属预期；合并片段后应消失。

## 4. 编译注意点（主 agent 留意，未运行 cargo）
- 新增 import：advisor.rs 改为 `use poem_i18n::{t, t_with_params};`；cost.rs 新增 `use poem_i18n::t;`；share.rs 新增 `use poem_i18n::t_with_params;`；cross_session_transport.rs 新增 `use poem_i18n::t;`。
- process_entry.rs 使用完整路径 `poem_i18n::t` / `poem_i18n::t_with_params`，无需新增 import。
- session.rs 的 bundleInvalid 参数数组为 `&[("path", &path.display().to_string()), ("error", &error.to_string())]`，参数值为 &String，依赖 tuple 字段的 deref 强制转换；如编译报错，改为 `.as_str()` 形式。
- memos_update_runtime.rs：`.ok_or_else(|| t(...))?` 返回 String，与原 &str 的 `?` 转换一致。
- memos_scheduler_runtime.rs：`failure(t_with_params(...))`，failure 接收 String，类型一致。
