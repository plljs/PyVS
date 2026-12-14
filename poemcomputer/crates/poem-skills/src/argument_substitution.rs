//! 技能参数替换和变量展开。
//!
//! 本模块复刻 TS `loadSkillsDir.ts` 中的 `substituteArguments()`、
//! `${POEM_SKILL_DIR}` 和 `${POEM_SESSION_ID}` 替换逻辑。

use poem_i18n::t_with_params;

/// 替换技能内容中的参数和内置变量。
///
/// 按以下顺序执行替换：
/// 1. `${POEM_SKILL_DIR}` → 技能目录路径（Windows 下反斜杠转正斜杠）
/// 2. `${POEM_SESSION_ID}` → 当前会话 ID
/// 3. 位置参数 `$1`, `$2`, ... → `args` 中对应的参数值
/// 4. 命名参数 `${arg_name}` → `named_args` 中对应的值
///
/// 对齐 TS `substituteArguments()` + `POEM_SKILL_DIR`/`POEM_SESSION_ID` 替换。
pub fn substitute_arguments(
    content: &str,
    args: &str,
    named_args: &[String],
    skill_dir: Option<&str>,
    session_id: Option<&str>,
) -> String {
    let mut result = content.to_string();

    // 1. 替换 ${POEM_SKILL_DIR}
    if let Some(dir) = skill_dir {
        let normalized_dir = if cfg!(target_os = "windows") {
            dir.replace('\\', "/")
        } else {
            dir.to_string()
        };
        result = result.replace("${POEM_SKILL_DIR}", &normalized_dir);
    }

    // 2. 替换 ${POEM_SESSION_ID}
    if let Some(sid) = session_id {
        result = result.replace("${POEM_SESSION_ID}", sid);
    }

    // 3. 替换位置参数 $1, $2, ...
    let arg_parts = split_args(args);
    for (index, arg_value) in arg_parts.iter().enumerate() {
        let placeholder = format!("${}", index + 1);
        result = result.replace(&placeholder, arg_value);
    }

    // 4. 替换命名参数 ${arg_name}
    for (index, arg_name) in named_args.iter().enumerate() {
        let placeholder = format!("${{{}}}", arg_name);
        let value = arg_parts.get(index).map(String::as_str).unwrap_or("");
        result = result.replace(&placeholder, value);
    }

    result
}

/// 按空格拆分参数字符串，尊重引号。
///
/// `"hello world" foo` → `["hello world", "foo"]`
fn split_args(args: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_single_quote = false;
    let mut in_double_quote = false;

    for ch in args.chars() {
        match ch {
            '\'' if !in_double_quote => {
                in_single_quote = !in_single_quote;
            }
            '"' if !in_single_quote => {
                in_double_quote = !in_double_quote;
            }
            ' ' | '\t' if !in_single_quote && !in_double_quote => {
                if !current.is_empty() {
                    parts.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}

/// 替换技能内容中的 shell 命令注入。
///
/// TS 使用 `executeShellCommandsInPrompt()` 处理 `!`command`` 和
/// ```! ... ``` 语法，在技能 prompt 中内联执行 shell 命令。
///
/// 出于安全考虑，MCP 来源的技能不执行 shell 注入（与 TS 行为一致）。
/// 对于本地技能，本函数在内容中查找 `!`...`` 和 ```! ... ``` 模式，
/// 执行对应的 shell 命令并用标准输出替换。
pub fn execute_shell_commands_in_prompt(
    content: &str,
    skill_root: Option<&str>,
    is_mcp_source: bool,
) -> Result<String, SkillShellError> {
    if is_mcp_source {
        // MCP 技能是远程和不可信的，永远不执行内联 shell 命令
        return Ok(content.to_string());
    }

    let mut result = content.to_string();

    // 替换 ```! ... ``` 多行 shell 命令块
    result = replace_multiline_shell_blocks(&result, skill_root)?;

    // 替换 `!`command`` 行内 shell 命令
    result = replace_inline_shell_commands(&result, skill_root)?;

    Ok(result)
}

/// Shell 命令执行错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillShellError {
    /// 命令执行失败。
    ExecutionFailed {
        /// 命令文本。
        command: String,
        /// 错误原因。
        reason: String,
    },
    /// 命令超时。
    TimedOut {
        /// 命令文本。
        command: String,
    },
}

impl std::fmt::Display for SkillShellError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            SkillShellError::ExecutionFailed { command, reason } => {
                write!(
                    f,
                    "[{code}] {}",
                    t_with_params(
                        "skills.shellCommandExecutionFailed",
                        &[("command", command), ("reason", reason)]
                    )
                )
            }
            SkillShellError::TimedOut { command } => {
                write!(
                    f,
                    "[{code}] {}",
                    t_with_params("skills.shellCommandTimedOut", &[("command", command)])
                )
            }
        }
    }
}

impl SkillShellError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-skills 参数替换子范围 0xP0001081–0xP0001082。
    pub fn error_code(&self) -> &'static str {
        match self {
            SkillShellError::ExecutionFailed { .. } => "0xP0001081",
            SkillShellError::TimedOut { .. } => "0xP0001082",
        }
    }
}

impl std::error::Error for SkillShellError {}

/// 替换 ```! ... ``` 多行 shell 命令块。
fn replace_multiline_shell_blocks(
    content: &str,
    skill_root: Option<&str>,
) -> Result<String, SkillShellError> {
    let mut result = String::with_capacity(content.len());
    let mut remaining = content;

    while let Some(start) = remaining.find("```!") {
        result.push_str(&remaining[..start]);

        // 跳过 ```! 前缀
        let after_prefix = &remaining[start + 4..];

        // 找到闭合 ```
        if let Some(end) = after_prefix.find("\n```") {
            let command = after_prefix[..end].trim();
            let output = execute_shell_command(command, skill_root)?;
            result.push_str(&output);

            // 跳过闭合 ``` 和换行
            remaining = &after_prefix[end + 4..];
            if remaining.starts_with('\n') {
                remaining = &remaining[1..];
            }
        } else {
            // 没有闭合标记，保留原样
            result.push_str("```!");
            remaining = after_prefix;
        }
    }

    result.push_str(remaining);
    Ok(result)
}

/// 替换 `!`command`` 行内 shell 命令。
fn replace_inline_shell_commands(
    content: &str,
    skill_root: Option<&str>,
) -> Result<String, SkillShellError> {
    let mut result = String::with_capacity(content.len());
    let mut remaining = content;

    while let Some(start) = remaining.find("!`") {
        result.push_str(&remaining[..start]);

        let after_prefix = &remaining[start + 2..];

        // 找到闭合 `
        if let Some(end) = after_prefix.find('`') {
            let command = &after_prefix[..end];
            let output = execute_shell_command(command, skill_root)?;
            result.push_str(&output);

            remaining = &after_prefix[end + 1..];
        } else {
            // 没有闭合标记，保留原样
            result.push_str("!`");
            remaining = after_prefix;
        }
    }

    result.push_str(remaining);
    Ok(result)
}

/// 执行单个 shell 命令并返回标准输出。
fn execute_shell_command(
    command: &str,
    skill_root: Option<&str>,
) -> Result<String, SkillShellError> {
    use std::process::Command;

    let (shell, flag) = if cfg!(target_os = "windows") {
        ("cmd", "/C")
    } else {
        ("sh", "-c")
    };

    let mut cmd = Command::new(shell);
    cmd.arg(flag).arg(command);

    if let Some(root) = skill_root {
        cmd.current_dir(root);
    }

    // 设置环境变量
    if let Some(root) = skill_root {
        cmd.env("POEM_SKILL_DIR", root);
    }

    let output = cmd
        .output()
        .map_err(|error| SkillShellError::ExecutionFailed {
            command: command.to_string(),
            reason: error.to_string(),
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(SkillShellError::ExecutionFailed {
            command: command.to_string(),
            reason: format!(
                "exit code {}: {}",
                output.status.code().unwrap_or(-1),
                stderr.trim()
            ),
        });
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(stdout.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn substitute_positional_args() {
        let result = substitute_arguments("Run $1 with $2", "cargo test", &[], None, None);
        assert_eq!(result, "Run cargo with test");
    }

    #[test]
    fn substitute_named_args() {
        let result = substitute_arguments(
            "Build ${project} in ${mode}",
            "myapp release",
            &["project".to_string(), "mode".to_string()],
            None,
            None,
        );
        assert_eq!(result, "Build myapp in release");
    }

    #[test]
    fn substitute_skill_dir() {
        let result = substitute_arguments(
            "Dir: ${POEM_SKILL_DIR}",
            "",
            &[],
            Some("/home/user/.poem/skills/my-skill"),
            None,
        );
        assert_eq!(result, "Dir: /home/user/.poem/skills/my-skill");
    }

    #[test]
    fn substitute_session_id() {
        let result = substitute_arguments(
            "Session: ${POEM_SESSION_ID}",
            "",
            &[],
            None,
            Some("sess_abc123"),
        );
        assert_eq!(result, "Session: sess_abc123");
    }

    #[test]
    fn substitute_mixed_args_and_vars() {
        let result = substitute_arguments(
            "${POEM_SKILL_DIR}/run.sh $1 --session ${POEM_SESSION_ID}",
            "build",
            &[],
            Some("/opt/skills/demo"),
            Some("sess_xyz"),
        );
        assert_eq!(result, "/opt/skills/demo/run.sh build --session sess_xyz");
    }

    #[test]
    fn substitute_missing_named_arg_produces_empty() {
        let result = substitute_arguments("Hello ${name}", "", &["name".to_string()], None, None);
        assert_eq!(result, "Hello ");
    }

    #[test]
    fn substitute_no_args_preserves_content() {
        let result = substitute_arguments("No substitution needed", "", &[], None, None);
        assert_eq!(result, "No substitution needed");
    }

    #[test]
    fn split_args_respects_quotes() {
        assert_eq!(
            split_args(r#"hello "world foo" bar"#),
            vec!["hello", "world foo", "bar"]
        );
    }

    #[test]
    fn split_args_single_quotes() {
        assert_eq!(
            split_args("hello 'world foo' bar"),
            vec!["hello", "world foo", "bar"]
        );
    }

    #[test]
    fn split_args_empty_input() {
        assert_eq!(split_args(""), Vec::<String>::new());
    }

    #[test]
    fn mcp_skills_skip_shell_execution() {
        let content = "Run !`echo hello` here";
        let result = execute_shell_commands_in_prompt(content, None, true).unwrap();
        assert_eq!(result, content);
    }

    #[test]
    fn inline_shell_command_execution() {
        let content = "Result: !`echo hello` end";
        let result = execute_shell_commands_in_prompt(content, None, false).unwrap();
        assert!(result.contains("hello"));
        assert!(result.contains("Result:"));
    }

    #[test]
    fn multiline_shell_block_execution() {
        let content = "Before\n```!echo hello\n```\nAfter";
        let result = execute_shell_commands_in_prompt(content, None, false).unwrap();
        assert!(result.contains("hello"));
        assert!(result.contains("Before"));
        assert!(result.contains("After"));
    }

    #[test]
    fn unclosed_inline_command_preserved() {
        let content = "Broken !`echo hello";
        let result = execute_shell_commands_in_prompt(content, None, false).unwrap();
        assert!(result.contains("!`"));
    }
}
