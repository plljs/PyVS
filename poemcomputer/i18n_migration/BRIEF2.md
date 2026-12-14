# 补充简报（第二阶段，先读 BRIEF.md，本文件覆盖/补充其中的规则）

## 两个扫描脚本，都要用
- `python D:/poem/poemcomputer/i18n_migration/scan.py <文件名>`：抓 `format!/println!/reason:` 等出口上的文案。
- `python D:/poem/poemcomputer/i18n_migration/scan2.py <文件名>`：抓 scan.py 的盲区——`Err("...".into())`、`.ok_or("...")`、
  `.map_err(|_| "...")`、`return Err(...)`。**每个文件两个都要跑**，两个都归零（或只剩你记录过的跳过项）才算完成。

## 已经证实的判断标准（不用再调查）
1. **默认语言下输出不能变**：测试进程默认英文，`en` 必须与原来代码里的英文原文逐字一致，这样既有测试里的 `contains("英文")` 才不会失败。
2. **以下一律保持原样，只记入跳过清单**：
   - 机器可读输出：`key=value`、`status:`、`hint=`、`result=ok`、`memory: edit` 这类被程序或测试解析的行；
   - tracing/log 日志、`expect("...")`/`unwrap` 的内部断言消息、`panic!`；
   - 发给模型的文本（提示词、工具描述、转录）、写入数据库/持久化的文本、git 署名这类外部产物；
   - 协议字段值（`"allow"`、`"session"` 之类）和命令名、标志名。
3. **被测试依赖的文案**：先 `grep -rn "那段英文" crates/poem-cli/src` 看测试里有没有 `contains/assert_eq`。有依赖，`en` 保持原文即可（默认英文测试仍通过）；
   如果测试断言的是**中文**，要在报告里指出测试名（主 agent 会给该测试加 `scoped_language`），不要自己改测试。
4. **键必须真的被写进片段文件**：之前出过两次事故——有的 agent 写了代码里的键却没把对应条目写进 `fragments/<X>.json`，
   运行时就会显示键名本身（`cli.xxx.yyy`）。每个文件改完，用下面命令核对"代码里用到的键都在片段或语言文件里"：
   `python D:/poem/poemcomputer/i18n_migration/check_keys.py`（它会列出缺失的键；缺失里属于你文件的必须补上）。
5. **括号配平**：`format!(...)` 要整个被 `t_with_params(...)` 替换，不能套在外面；`t_with_params(...)` 后面不能多一个 `)`。
6. 错误类型不是 String 时（如 `SideQueryError`）要 `&error.to_string()`；`ok_or(t(..))` 写成 `ok_or_else(|| t(..))`。

## 工作方式
- 只改你清单里的文件；片段文件用你自己的 `fragments/<X>.json`；不运行 cargo；不删除文件；写文件优先用 Write/Edit，别用含多行字符串的 python 一行命令。
- 上下文接近 80k token 时停下，写报告：已完成文件、跳过清单（文件:行号、原文、原因）、剩余文件。
- 报告里列出你认为**可能被中文断言依赖**的测试（若有）。
