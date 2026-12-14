# 第三轮补充简报：剩余文案（先读 BRIEF.md，本文件只补充/覆盖差异）

目标：处理 `scan.py` / `scan2.py` 还报告的剩余文案。工作方式、键名约定、片段文件格式、校验脚本全部同 BRIEF.md。
你的片段文件是 `fragments/<X>.json`（X 为 R1/R2/R3/R4），键前缀沿用 `cli.<模块>.<含义>`。新增键前先
`grep -c '"键名"' D:/poem/poemcomputer/crates/poem-gui/ui/src/locales/en-US.json` 确认没有重名；已有且文案相同就直接复用该键、不再写进片段。
你的文件清单：`block_<X>_files.txt`。R4 只负责 `tui_app.rs`，并遵守 BRIEF_TUI.md 的规则 2/3/4/7/8/9（键前缀用 `cli.tui.r4.`）。

## 这一轮要区分的两类
**A. 该迁移（自然语言句子）**：错误原因、提示、说明、状态描述、`reason:` 字段、`hint=`/`note=`/`message=`/`blocked=`/`reason=` 后面的句子。
对形如 `format!("hint={}", ...)` 或 `"hint=Use ...".to_string()` 的行：**保留 `hint=` 前缀原样，只把后面的句子换成 t(...)**，
例如 `format!("hint={}", t("cli.xxx.hint"))`。前缀是机器可读格式的一部分。

**B. 不要迁移（直接跳过并记入报告）**：
- 形如 `auth: status`、`mcp: servers`、`fast: status`、`ide: list` 的头部标识行（命令名 + 动作，是标识符）。
- `usage [explain]`、`plugin package <source> [output.pvix]` 这类命令语法。
- `requires=a,b,c` 这类标识符列表；`multipart/form-data; boundary=..`、`Bearer {key}`、URL、协议值。
- 测试夹具/数据写入故障（如 `injected recovery I/O failure`、`model fixture accept failed`）、`expect/unwrap/panic` 内部消息。
- 发给模型的文本（提示词，例如 multimodal.rs 里要求模型描述图片的那句）。
- `unknown panic payload` 这类纯内部诊断；`plugin_commands.rs` 的配额类内部错误、`plugin_tools.rs` 的能力描述若被代码解析则跳过。
- `runtime.rs`/`tui_app.rs` 里 `matched configured permissions.allow rule` 这类权限原因串（多处消费，不确定是否被解析）。
不确定就跳过。

## 测试依赖（重要）
测试进程默认语言不固定。原文是英文的，`en` 保持原文；原文是**中文**的，测试多半断言中文，迁移后英文版与原中文不同会让测试失败：
先 `grep` 测试里有没有该中文/英文原文，有依赖就跳过并记入报告，不要改测试。

## 编译与改法
不要运行 cargo。源码可能是 CRLF 行尾，只用 Edit 工具改，不要用脚本批量改源码。
