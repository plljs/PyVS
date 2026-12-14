# 块 B 迁移报告（部分完成，已停在第 2 个文件之前）

## 1. 已处理文件
| 文件 | 迁移条数 | 状态 |
|---|---|---|
| memos_service_runtime.rs | 58（scan 原 59，剩 1） | 完成 |

剩余未处理（按清单顺序）：plugin.rs 起，共 37 个文件，全部未动。
接手时从 `plugin.rs` 继续，`memos_service_runtime.rs` 不要再碰。

## 2. 跳过清单
- memos_service_runtime.rs:317 `tracing::warn!(%error, "PRO chat fell back to ordinary chat")`：日志里给开发者看的诊断信息，不是用户可见文案，保持原样。
- memos_service_runtime.rs:397 `tracing::warn!("MOS activation applies only to native HF; ...")`：同上，仅日志，未迁移（scan 未列出该条，属于 tracing 内部日志）。
- 测试代码（第 2527 行 `#[cfg(test)]` 之后）未动。测试里的 `error.contains("injected scoped failure")` 等断言依赖的是测试自身注入的字符串，不是本文件迁移的字符串，因此不受影响。

## 3. 片段文件
- 路径：`D:/poem/poemcomputer/i18n_migration/fragments/B.json`
- `check_fragment.py` 输出：`67 keys OK`
- 键前缀统一为 `cli.memosService.*`。

## 4. 给主 agent 的编译注意事项
- 文件顶部新增 `use poem_i18n::{t, t_with_params};`，两者都已用到。
- `ServiceRuntimeError::fmt` 里 `t_with_params("...", &[("op", *op)])`：`op` 是 `&&'static str`，已解引用为 `&str`，应可编译。
- `invalid` 闭包在不同函数中签名不同：
  - 第 149 行 `|reason: &str|`，因此调用处写成 `invalid(&t(...))`。
  - 第 267、393、501、1017、1669、1708 行 `|reason| CliError::Config { reason }`，接收 `String`，因此调用处写成 `invalid(t(...))`（不带 `&`）。
  - 第 2304 行 `|reason| CliError::InvalidInput { reason }`，接收 `String`。
  - 如果编译报类型不匹配（`&str` 与 `String`），请按闭包签名调整 `&` 有无。这是本文件最需要编译检查的地方。
- `installCompletedWithCleanupError` / `installFailed` 中 `error.to_string()` 与 `cleanup.as_str()`：`install` 结果的错误是 `CliError`，`cleanup_staging` 返回 `Result<(), String>`，类型已核对。
- 第 1341 行附近 `(Ok(()), Err(reason))` 中的 `reason` 是 `String`，改为 `reason.as_str()`，已核对。
- `feedbackPayloadInvalid` 与 `mosKvSnapshotInvalid`：`error.to_string().as_str()` 这种写法在 `&[...]` 数组字面量里产生临时值，同一表达式内有效，编译应无问题。
- 没有运行 cargo，以上均为静态检查。
