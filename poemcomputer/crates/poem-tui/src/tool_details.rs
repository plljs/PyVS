//! CLI result adapters: parse before limiting terminal rendering; preserve unknown fields.
use serde_json::Value;
#[derive(Debug, Clone)]
pub struct Detail {
    pub label: String,
    pub content: String,
    pub language: Option<&'static str>,
    pub error: bool,
}
fn row(label: &str, content: impl Into<String>, language: Option<&'static str>) -> Detail {
    Detail {
        label: label
            .split(" · ")
            .map(poem_i18n::t)
            .collect::<Vec<_>>()
            .join(" · "),
        content: content.into(),
        language,
        error: label.split(" · ").any(|part| {
            part == label_key("error")
                || part == label_key("isError")
                || part == label_key("stderr")
        }),
    }
}
fn label_key(key: &str) -> &str {
    match key {
        "command" | "cmd" => "ui.text.928f87d4507b",
        "pattern" => "ui.text.5b863d058e35",
        "glob" => "ui.text.91a490f23569",
        "offset" => "ui.text.f905e85ff3b2",
        "limit" => "ui.text.5e29d121dda0",
        "output_mode" => "ui.text.c25a1af82895",
        "timeout" | "timeout_ms" => "ui.text.e512cf016f96",
        "server" => "ui.text.2388cbc6a486",
        "tool" | "toolName" => "ui.text.5ca6730d4415",
        "filePath" | "file_path" | "notebook_path" => "ui.text.39932f24fe11",
        "startLine" => "ui.text.42d42701cb04",
        "numLines" => "ui.text.b64884b06989",
        "totalLines" => "ui.text.7400c9266491",
        "numFiles" | "fileCount" => "ui.text.b3fa95f830ed",
        "numMatches" | "resultCount" => "ui.text.9bb46f055429",
        "exitCode" | "exit_code" => "tui.conversation.exitCode",
        "durationMs" => "ui.text.0e964b9cc83c",
        "interrupted" => "ui.text.88cf2dc00c34",
        "timed_out" => "ui.text.73ce15fee42e",
        "status" => "ui.text.6320b4a8722a",
        "success" => "ui.text.053461ce86d2",
        "error" => "ui.text.0bc1fb72ae1b",
        "message" => "ui.text.4262c45dc797",
        "stdout" => "ui.text.070073c02179",
        "stderr" => "ui.text.c7a2084a61c2",
        "mode" => "structured.pattern",
        "operation" => "ui.text.ed31fbb483ee",
        "query" => "ui.text.bcd6771e08ec",
        "url" | "uri" => "ui.text.5684b0d2cb6a",
        "title" => "ui.text.c3405f8c7d9d",
        "snippet" => "ui.text.21c04b2eeeb4",
        "description" => "ui.text.dc2ba467fc7a",
        "path" => "ui.text.77e1ea5c5688",
        "line" => "ui.text.4cc7b00050cb",
        "character" => "ui.text.c06d21404eee",
        "owner" => "ui.text.a525346277ed",
        "id" | "taskId" | "task_id" => "ui.text.160691af2acc",
        "agentId" => "ui.text.413637e0f32f",
        "subject" => "tui.team.tasks",
        "outputFile" | "outputFilePath" | "persistedOutputPath" => "structured.outputFile",
        "retrieval_status" => "ui.text.76eebeacfc30",
        "canReadOutputFile" => "ui.text.44b7a6a3811f",
        "humanSchedule" => "ui.text.45e03e436ed0",
        "recurring" => "ui.text.9b5a9efc309f",
        "durable" => "ui.text.57882f3d1ad1",
        "expiresAt" => "ui.text.9ca4b75d0326",
        "nextRunAt" => "ui.text.b8e094966dc0",
        "prompt" => "ui.text.2b7e32bffda6",
        "jobs" => "ui.text.3c39e9bde120",
        "commandName" => "ui.text.99aea2f9131a",
        "allowedTools" => "ui.text.0c6c2b628b93",
        "model" => "ui.text.c98e118e0a43",
        "setting" => "ui.text.44bc7ccc3677",
        "value" => "ui.text.cda1d55c5231",
        "newValue" => "ui.text.f1f1b44c5224",
        "behavior" => "ui.text.e1b10e4b4ac1",
        "permission" => "ui.text.3930c4e121a8",
        "answers" => "ui.text.60f035b81dd3",
        "cell_id" => "ui.text.ecbbb8b830c6",
        "cell_type" | "cellType" => "ui.text.f82e1bef6210",
        "language" => "ui.text.9f6fee1aba17",
        "edit_mode" => "ui.text.9bb2e2c45565",
        "execution_count" => "ui.text.601fca74a086",
        "pending_mcp_servers" => "ui.text.be9ce90ad5ce",
        "matches" => "ui.text.fd78c7e04c22",
        "resources" => "ui.text.daa6d02a55bc",
        "isError" => "ui.text.056b2d17ae55",
        _ => key,
    }
}
fn clean_path(s: &str) -> String {
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else {
        s.strip_prefix(r"\\?\").unwrap_or(s).into()
    }
}
fn code_language(path: &str) -> &'static str {
    match path
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "rs" => "rust",
        "py" => "python",
        "js" | "jsx" => "javascript",
        "ts" | "tsx" => "typescript",
        "json" => "json",
        "md" => "markdown",
        "sh" => "bash",
        "ps1" => "powershell",
        "toml" => "toml",
        "html" => "html",
        "css" => "css",
        _ => "text",
    }
}
fn parsed(content: &str) -> Option<Value> {
    let content = content.trim();
    let content = if content.starts_with("```") {
        content.split_once('\n')?.1.strip_suffix("```")?.trim()
    } else {
        content
    };
    let mut value: Value = serde_json::from_str(content).ok()?;
    for _ in 0..3 {
        if let Value::String(s) = &value {
            if let Ok(inner) = serde_json::from_str(s) {
                value = inner;
                continue;
            }
        }
        break;
    }
    Some(value)
}
fn fields(value: &Value, omit: &[&str], out: &mut Vec<Detail>) {
    if let Some(object) = value.as_object() {
        if object.is_empty() {
            out.push(row(
                "ui.text.bb7ef73495dd",
                poem_i18n::t("structured.emptyObject"),
                None,
            ));
        }
        for (key, item) in object {
            if !omit.contains(&key.as_str()) {
                semantic(item, label_key(key), 0, out);
            }
        }
    } else {
        semantic(value, "ui.text.bb7ef73495dd", 0, out);
    }
}
fn semantic(value: &Value, key: &str, depth: usize, out: &mut Vec<Detail>) {
    if out.len() >= 400 {
        return;
    }
    if depth > 10 {
        out.push(row(key, poem_i18n::t("ui.text.644cd3dc4d80"), None));
        return;
    }
    match value {
        Value::Object(object) => {
            if object.is_empty() {
                out.push(row(key, poem_i18n::t("structured.emptyObject"), None));
            }
            for (name, item) in object {
                semantic(
                    item,
                    &format!("{key} · {}", label_key(name)),
                    depth + 1,
                    out,
                );
            }
        }
        Value::Array(items) => {
            if items.is_empty() {
                out.push(row(key, poem_i18n::t("structured.emptyList"), None));
            }
            for (index, item) in items.iter().enumerate() {
                semantic(item, &format!("{key} · {}", index + 1), depth + 1, out);
                if out.len() >= 400 {
                    break;
                }
            }
        }
        Value::String(s) => {
            if key.ends_with("base64")
                || key.ends_with("b64_json")
                || key.ends_with("image_data")
                || key.ends_with("blob")
            {
                out.push(row(
                    key,
                    poem_i18n::t_with_params(
                        "ui.text.51f213e5a3be",
                        &[("count", &s.len().to_string())],
                    ),
                    None,
                ));
                return;
            }
            if (s.trim().starts_with('{') || s.trim().starts_with('['))
                && let Some(nested) = parsed(s)
            {
                semantic(&nested, key, depth + 1, out);
                return;
            }
            let display = if key.split(" · ").any(|part| {
                [
                    label_key("filePath"),
                    label_key("path"),
                    label_key("outputFile"),
                ]
                .contains(&part)
            }) {
                clean_path(s)
            } else if s.is_empty() {
                poem_i18n::t("ui.text.2f33473fc36f")
            } else {
                s.clone()
            };
            out.push(row(key, display, None));
        }
        other => out.push(row(key, other.to_string(), None)),
    }
}
fn read(value: &Value, out: &mut Vec<Detail>) {
    let file = value.get("file").unwrap_or(value);
    if file.get("cells").is_some() {
        notebook(file, out);
        fields(value, &["file"], out);
        return;
    }
    let path = file
        .get("filePath")
        .or_else(|| file.get("file_path"))
        .and_then(Value::as_str)
        .unwrap_or("");
    fields(file, &["content"], out);
    if let Some(content) = file.get("content") {
        if let Some(s) = content.as_str() {
            out.push(row("ui.text.5310f1c1cce4", s, Some(code_language(path))));
        } else {
            semantic(content, "ui.text.5310f1c1cce4", 0, out);
        }
    }
    if value.get("file").is_some() {
        fields(value, &["file"], out);
    }
}
fn shell(value: &Value, out: &mut Vec<Detail>) {
    fields(value, &["stdout", "stderr"], out);
    for key in ["stdout", "stderr"] {
        if let Some(content) = value.get(key) {
            if let Some(s) = content.as_str() {
                out.push(row(
                    label_key(key),
                    if s.is_empty() {
                        poem_i18n::t("structured.noOutput")
                    } else {
                        s.to_owned()
                    },
                    Some("text"),
                ));
            } else {
                semantic(content, label_key(key), 0, out);
            }
        }
    }
}
fn search(value: &Value, out: &mut Vec<Detail>) {
    fields(value, &["filenames", "files", "content", "results"], out);
    for key in ["filenames", "files", "results"] {
        if let Some(items) = value.get(key) {
            semantic(
                items,
                if key == "results" {
                    "search.resultsTitle"
                } else {
                    "ui.text.b8a7413d2eb5"
                },
                0,
                out,
            );
        }
    }
    if let Some(content) = value.get("content") {
        semantic(content, "ui.text.f56dd05e1d51", 0, out);
    }
}
fn web(value: &Value, out: &mut Vec<Detail>) {
    fields(value, &["results", "result", "content"], out);
    for key in ["results", "result", "content"] {
        if let Some(items) = value.get(key) {
            semantic(items, "ui.text.deae31fc3f6f", 0, out);
        }
    }
}
fn tasks(value: &Value, out: &mut Vec<Detail>) {
    fields(value, &["task", "tasks", "todos", "output", "content"], out);
    for key in ["task", "tasks", "todos", "output", "content"] {
        if let Some(item) = value.get(key) {
            semantic(
                item,
                if key == "output" || key == "content" {
                    "ui.text.c6aab97ced51"
                } else {
                    "ui.text.56b3909705f3"
                },
                0,
                out,
            );
        }
    }
}
fn notebook(value: &Value, out: &mut Vec<Detail>) {
    for key in ["new_source", "original_file", "updated_file"] {
        if let Some(item) = value.get(key).filter(|v| !v.is_string()) {
            semantic(item, key, 0, out);
        }
    }
    if let Some(cells) = value.get("cells").filter(|v| !v.is_array()) {
        semantic(cells, "ui.text.056a19211c99", 0, out);
    }
    fields(
        value,
        &["cells", "new_source", "original_file", "updated_file"],
        out,
    );
    if let Some(source) = value.get("new_source").and_then(Value::as_str) {
        out.push(row(
            "ui.text.18a64954bef4",
            source,
            Some(notebook_language(value)),
        ));
    }
    if let Some(cells) = value.get("cells").and_then(Value::as_array) {
        for (index, cell) in cells.iter().enumerate().take(50) {
            fields(cell, &["source", "outputs"], out);
            if let Some(source) = cell.get("source") {
                let source = source.as_str().map(str::to_owned).unwrap_or_else(|| {
                    source
                        .as_array()
                        .map(|a| a.iter().filter_map(Value::as_str).collect::<String>())
                        .unwrap_or_default()
                });
                out.push(row(
                    &poem_i18n::t_with_params(
                        "ui.text.b64f32022e66",
                        &[("index", &(index + 1).to_string())],
                    ),
                    source,
                    Some(notebook_language(cell)),
                ));
            }
            if let Some(outputs) = cell.get("outputs") {
                semantic(outputs, "ui.text.5216b7b16dc1", 0, out);
            }
        }
    }
    // Preserve the before/after documents as readable content rather than escaped JSON.
    for key in ["original_file", "updated_file"] {
        if let Some(item) = value.get(key) {
            if let Some(s) = item.as_str() {
                if let Some(parsed) = parsed(s) {
                    semantic(&parsed, key, 0, out);
                } else {
                    semantic(item, key, 0, out);
                }
            }
        }
    }
}
fn mcp(value: &Value, out: &mut Vec<Detail>) {
    fields(value, &["content", "structuredContent", "results"], out);
    if let Some(result) = value.get("structuredContent") {
        semantic(result, "ui.text.0aa3cde47087", 0, out);
    }
    if let Some(results) = value.get("results").and_then(Value::as_array) {
        for result in results.iter().take(50) {
            mcp(result, out);
        }
    }
    if let Some(content) = value.get("content").filter(|v| !v.is_array()) {
        semantic(content, "ui.text.7a688306423b", 0, out);
    }
    if let Some(results) = value.get("results").filter(|v| !v.is_array()) {
        semantic(results, "ui.text.bb7ef73495dd", 0, out);
    }
    if let Some(blocks) = value.get("content").and_then(Value::as_array) {
        for block in blocks.iter().take(50) {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(s) = block.get("text").and_then(Value::as_str) {
                        if let Some(v) = parsed(s) {
                            adapt("", &v, out);
                        } else {
                            out.push(row("ui.text.dd81861811e5", s, None));
                        }
                    }
                    if let Some(text) = block.get("text").filter(|v| !v.is_string()) {
                        semantic(text, "ui.text.dd81861811e5", 0, out);
                    }
                    fields(block, &["type", "text"], out);
                }
                Some("image" | "audio") => {
                    let kind = block["type"].as_str().unwrap_or("media");
                    out.push(row("ui.text.fa33e1000975", kind, None));
                    fields(block, &["data", "type"], out);
                    if let Some(data) = block.get("data").and_then(Value::as_str) {
                        out.push(row(
                            "ui.text.34e90add9503",
                            poem_i18n::t_with_params(
                                "ui.text.51f213e5a3be",
                                &[("count", &data.len().to_string())],
                            ),
                            None,
                        ));
                    }
                }
                Some("resource") => {
                    if let Some(resource) = block.get("resource") {
                        semantic(resource, "ui.text.b4649300565b", 0, out);
                    }
                    fields(block, &["resource", "type"], out);
                }
                _ => semantic(block, "ui.text.73012a38cd4e", 0, out),
            }
        }
    }
}
fn adapt(name: &str, value: &Value, out: &mut Vec<Detail>) {
    match name
        .to_ascii_lowercase()
        .replace(['_', '-', ' '], "")
        .as_str()
    {
        "imagegenerate" => {
            fields(value, &[], out);
        }
        "read" => read(value, out),
        "bash" | "powershell" | "pwsh" | "shell" | "repl" | "executecode" => shell(value, out),
        "grep" | "glob" | "toolsearch" => search(value, out),
        "webfetch" | "websearch" => web(value, out),
        "notebookedit" => notebook(value, out),
        "agent" | "taskcreate" | "taskget" | "taskupdate" | "tasklist" | "taskoutput"
        | "taskstop" | "todowrite" => tasks(value, out),
        "mcpcall" | "readmcpresourcetool" | "listmcpresourcestool" | "mcpauth" => mcp(value, out),
        "lsp" => {
            fields(value, &["result"], out);
            if let Some(result) = value.get("result") {
                semantic(result, "ui.text.f39fc92d7424", 0, out);
            }
        }
        "croncreate" | "crondelete" | "cronlist" | "schedulecron" => fields(value, &[], out),
        "skill"
        | "config"
        | "goalupdate"
        | "enterplanmode"
        | "exitplanmode"
        | "enterworktree"
        | "exitworktree"
        | "sendmessage"
        | "teamcreate"
        | "teamdelete"
        | "askuserquestion"
        | "sendusermessage"
        | "structuredoutput"
        | "syntheticoutput"
        | "sleep"
        | "echo"
        | "suggestbackgroundpr"
        | "verifyplanexecution"
        | "tungsten"
        | "remotetrigger" => fields(value, &[], out),
        _ => {
            if value.get("stdout").is_some() || value.get("stderr").is_some() {
                shell(value, out);
            } else if value.get("structuredContent").is_some()
                || value.get("content").is_some_and(Value::is_array)
            {
                mcp(value, out);
            } else if value.get("file").is_some() {
                read(value, out);
            } else {
                fields(value, &[], out);
            }
        }
    }
}
fn notebook_language(value: &Value) -> &'static str {
    match value
        .get("language")
        .and_then(Value::as_str)
        .unwrap_or("text")
    {
        "python" | "py" => "python",
        "javascript" | "js" => "javascript",
        "typescript" | "ts" => "typescript",
        "rust" | "rs" => "rust",
        "markdown" | "md" => "markdown",
        _ => "text",
    }
}
pub fn result(name: &str, content: &str) -> Option<Vec<Detail>> {
    let value = parsed(content)?;
    let mut out = Vec::new();
    adapt(name, &value, &mut out);
    if out.len() >= 400 {
        out.push(row(
            "ui.text.7b54bdd760bd",
            poem_i18n::t("ui.text.7600d1089f8b"),
            None,
        ));
    }
    Some(out)
}
pub fn input(content: &str) -> Option<String> {
    let value = parsed(content)?;
    let mut out = Vec::new();
    for key in ["file_path", "filePath", "path", "command"] {
        if let Some(item) = value.get(key) {
            semantic(item, label_key(key), 0, &mut out);
        }
    }
    fields(
        &value,
        &["file_path", "filePath", "path", "command"],
        &mut out,
    );
    Some(
        out.into_iter()
            .map(|r| {
                poem_i18n::t_with_params(
                    "ui.tool.inputPair",
                    &[("label", &r.label), ("value", &r.content)],
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn english_labels_preserve_payload_paths_and_error_flags() {
        let _scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let out = result(
            "PowerShell",
            r#"{"stderr":"原始工具输出","error":"failure","path":"\\\\?\\C:\\demo.py"}"#,
        )
        .unwrap();
        assert!(
            out.iter()
                .any(|r| r.label == "Error output" && r.content == "原始工具输出" && r.error)
        );
        assert!(out.iter().any(|r| r.label == "Error" && r.error));
        assert!(out.iter().any(|r| r.content == r"C:\demo.py"));
        assert!(!out.iter().any(|r| r.label.starts_with("ui.text.")));
    }
    #[test]
    fn command_keeps_both_streams_and_zero_flags() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::Zh);
        let out=result("PowerShell",r#"{"stdout":"hello\nworld","stderr":"warning","exitCode":0,"interrupted":false,"extra":null}"#).unwrap();
        assert!(
            out.iter()
                .any(|r| r.label == "标准输出" && r.content == "hello\nworld")
        );
        assert!(
            out.iter()
                .any(|r| r.label == "错误输出" && r.content == "warning")
        );
        assert!(out.iter().any(|r| r.label == "退出码" && r.content == "0"));
        assert!(out.iter().any(|r| r.content == "false"));
        assert!(
            out.iter()
                .any(|r| r.label == "extra" && r.content == "null")
        );
    }
    #[test]
    fn read_preserves_range_and_code() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::Zh);
        let out=result("Read",r#"{"file":{"filePath":"a.py","content":"print(1)\n  # note","startLine":20,"numLines":2,"totalLines":40}}"#).unwrap();
        assert!(out.iter().any(|r| r.label == "起始行" && r.content == "20"));
        assert!(
            out.iter()
                .any(|r| r.language == Some("python") && r.content.contains("  # note"))
        );
    }
    #[test]
    fn mcp_nested_text_and_media_are_not_raw_json() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::Zh);
        let out=result("mcp__custom__call",r#"{"content":[{"type":"text","text":"{\"success\":false,\"error\":\"failed\"}"},{"type":"image","mimeType":"image/png","data":"AAAA"}]}"#).unwrap();
        assert!(
            out.iter()
                .any(|r| r.label == "成功" && r.content == "false")
        );
        assert!(
            out.iter()
                .any(|r| r.label == "错误" && r.content == "failed")
        );
        assert!(!out.iter().any(|r| r.content == "AAAA"));
    }
    #[test]
    fn unknown_fields_empty_arrays_and_inputs_are_retained() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::Zh);
        let out = result(
            "future_tool",
            r#"{"future":0,"blank":"","list":[],"object":{}}"#,
        )
        .unwrap();
        assert_eq!(out.len(), 4);
        let input = input(r#"{"pattern":"foo","file_path":"a.py"}"#).unwrap();
        assert!(input.contains("文件：a.py") && !input.contains('{'));
    }
    #[test]
    fn all_named_families_accept_nested_returns() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::Zh);
        for name in [
            "Grep",
            "Glob",
            "ToolSearch",
            "WebSearch",
            "WebFetch",
            "Agent",
            "TaskGet",
            "TaskList",
            "TaskOutput",
            "TodoWrite",
            "NotebookEdit",
            "LSP",
            "CronList",
            "Skill",
            "Config",
            "GoalUpdate",
            "McpAuth",
        ] {
            let out=result(name,r#"{"success":false,"unknown":{"a":null},"results":[{"title":"Result","url":"https://example.com"}]}"#).unwrap();
            assert!(!out.is_empty(), "{name}");
            assert!(
                out.iter()
                    .any(|r| r.label.contains("unknown") && r.content == "null"),
                "{name}"
            );
        }
    }
}
