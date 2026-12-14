# H4b 迁移报告

Bash 未被拒，scan.py / scan2.py / check_fragment.py / check_keys.py 均正常运行。未运行 cargo，未删除文件，未动其它文件。全部用 Edit / Write 手动修改。

## 1. 已处理文件及迁移条数（40 个 cli.* 键）

| 文件 | 迁移条数 | 剩余（scan / scan2） |
|---|---|---|
| memos_media_fine_runtime.rs | 7 | 0 / 0 |
| memos_structure_storage.rs | 5 | 0 / 0 |
| skills.rs | 3 | 3 / 0（均为跳过项） |
| memos_preference_storage.rs | 4 | 0 / 0 |
| plugin_transaction.rs | 2 | 1 / 1（均为跳过项） |
| memos_reader_runtime.rs | 3 | 0 / 0 |
| oauth.rs | 3 | 0 / 0 |
| memos_tree_runtime.rs | 3 | 0 / 0 |
| memos_structure_runtime.rs | 2 | 0 / 0 |
| diff.rs | 2 | 0 / 0 |
| goal.rs | 2 | 0 / 0 |
| browser.rs | 2 | 0 / 0 |
| vim.rs | 1 | 0 / 0 |
| heapdump.rs | 1 | 0 / 0 |
| plugin_repair_archive.rs | 1 | 0 / 0 |
| ui_render.rs | 1 | 0 / 0 |
| ide_runtime.rs | 0 | 1 / 0（跳过） |
| prompt_operation.rs | 0 | 1 / 0（跳过） |
| memos_feedback_graph_runtime.rs | 0 | 1 / 0（跳过） |
| bridge.rs | 0 | 6 / 0（跳过，机器可读） |
| voice.rs | 0 | 4 / 0（跳过，机器可读） |

memos_reader_runtime.rs 中的 `cube access denied` 位于 `#[cfg(test)]` 内，未改。memos_media_fine_runtime.rs 的 `memos_media_fine_runtime` 文件名前缀 `cli.memosMediaFineRuntime` 等键名遵循"模块名 + 含义"。

## 2. 跳过清单

- bridge.rs:115 `bridge: plan`，193 `remote-setup: plan`：状态行，按简报视为机器可读，未逐行深入检查。
- bridge.rs:138、139、211、212 `blocked=` / `reason=`：机器可读，lib.rs 测试依赖，保持原样。
- voice.rs:189、256 `voice: inactive`，261 `reason=...`，414 `voice: commands`：机器可读，保持原样。
- skills.rs:28 `title=Skills;subtitle=No skills found`，`empty_hint=` 行：key=value 机器可读。
- skills.rs:95 `skills validate: valid`：被 skills.rs:496 测试 `contains` 断言，且是机器可读行。
- skills.rs:247 `loadedFrom=skills source could not be mapped...`：以 `loadedFrom=` 开头，视为机器可读前缀，跳过（如主 agent 认为应迁移，可单独处理）。
- plugin_transaction.rs:321 `injected recovery I/O failure`：位于 `#[cfg(test)]` 内。
- prompt_operation.rs:309 `Native review contract: ...`：发给模型的提示词。
- memos_feedback_graph_runtime.rs:911 `Knowledge Base Memory Update: {} changes.`：写入数据库的 log_content，属于持久化文本。
- ide_runtime.rs:802 `PID eq {pid}`：tasklist 过滤参数，协议字符串。

## 3. 片段与校验

- 片段文件：D:/poem/poemcomputer/i18n_migration/fragments/H4b.json
- check_fragment.py 输出：`40 keys OK`
- 代码侧核对：40 个键均在代码中恰好被引用一次（通过 grep 核对）。
- check_keys.py：报告 H4b 键为 MISSING 属预期，因为它只读取 GUI 语言 JSON，未读取片段；合并片段后会消失。`placeholder mismatches: 0`。
- 英文 `en` 文案逐字保持原文；中文 `zh` 写简体中文。
- 复用已有键：`cli.memosTreeRuntime.topKRange`（en 文案相同，直接引用，不新建重复键）。

## 4. 测试依赖

- 与英文原文相关的测试：browser.rs:169（`Invalid URL protocol`）、diff.rs:505（`Working tree is clean`）、skills.rs:496（`skills validate: valid`，未迁移）、memos_reader_runtime.rs:1912（`cube access denied`，在测试内）、prompt_operation.rs:735（未迁移）。`en` 均保持原文，英文环境下仍通过。
- 未发现依赖中文断言的测试。

## 5. 编译风险（主 agent 请注意）

1. memos_tree_runtime.rs 中 `enqueue_organization` 的 `failure` 闭包是 `|reason: &str|`，已用 `&t(...)`；`execute_with_task` 中的 `failure` 是 `|reason: String|`，已用 `t(...)`。两处区别需注意。
2. memos_structure_storage.rs：`invalid` 闭包改为 `|reason: String|`，调用处用 `t(...)`。
3. memos_structure_runtime.rs：`invalid` 闭包是 `|reason: &str|`，调用处用 `&t(...)`。
4. 多处 `t_with_params` 的参数使用 `&x.to_string()` 或 `&body`（String 对 &str 的强转写在元组数组中）。若编译报类型错误，改为 `.as_str()` 或先绑定局部变量。涉及：skills.rs（validateFailed、validateExpectedSkillFile）、oauth.rs（三处）、heapdump.rs、ui_render.rs。
5. 新增 import：memos_media_fine_runtime.rs（`poem_i18n::t`）、memos_structure_storage.rs（`poem_i18n::t`）、skills.rs（`poem_i18n::{t, t_with_params}`）、memos_preference_storage.rs 已有、memos_reader_runtime.rs 已有、diff.rs（改为 `{t, t_with_params}`）、vim.rs（改为 `{t, t_with_params}`）、heapdump.rs（`poem_i18n::t_with_params`）、plugin_repair_archive.rs（`poem_i18n::t`）、ui_render.rs（`poem_i18n::t_with_params`）。
6. memos_media_fine_runtime.rs 中 `ok_or_else(|| t(...))?` 依赖外层返回的错误类型能接收 `String`，原来是 `&str` 的 `.into()`；若外层为其他错误类型，需复核。
7. browser.rs 的 `validate_browser_url` 返回 `Result<(), String>`，`t_with_params` 返回 String，类型匹配。
