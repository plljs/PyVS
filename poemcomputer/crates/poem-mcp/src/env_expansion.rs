//! MCP 配置环境变量展开。
//!
//! 对齐 TS `services/mcp/envExpansion.ts`。

/// 环境变量展开结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvExpansionResult {
    /// 展开后的字符串。
    pub expanded: String,
    /// 缺失的变量名。
    pub missing_vars: Vec<String>,
}

/// 使用调用方提供的环境查询函数展开 `${VAR}` 和 `${VAR:-default}`。
pub fn expand_env_vars_with<F>(value: &str, mut env: F) -> EnvExpansionResult
where
    F: FnMut(&str) -> Option<String>,
{
    let mut expanded = String::with_capacity(value.len());
    let mut missing_vars = Vec::new();
    let mut rest = value;

    while let Some(start) = rest.find("${") {
        expanded.push_str(&rest[..start]);
        let after_start = &rest[start + 2..];
        let Some(end) = after_start.find('}') else {
            expanded.push_str(&rest[start..]);
            return EnvExpansionResult {
                expanded,
                missing_vars,
            };
        };
        let var_content = &after_start[..end];
        let (var_name, default_value) = match var_content.split_once(":-") {
            Some((name, default_value)) => (name, Some(default_value)),
            None => (var_content, None),
        };
        if let Some(env_value) = env(var_name) {
            expanded.push_str(&env_value);
        } else if let Some(default_value) = default_value {
            expanded.push_str(default_value);
        } else {
            missing_vars.push(var_name.to_string());
            expanded.push_str("${");
            expanded.push_str(var_content);
            expanded.push('}');
        }
        rest = &after_start[end + 1..];
    }
    expanded.push_str(rest);

    EnvExpansionResult {
        expanded,
        missing_vars,
    }
}

/// 使用当前进程环境展开变量。
pub fn expand_env_vars_in_string(value: &str) -> EnvExpansionResult {
    expand_env_vars_with(value, |key| std::env::var(key).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn expands_env_vars_and_defaults() {
        let env = HashMap::from([("HOST", "localhost"), ("PORT", "8080")]);
        let result = expand_env_vars_with("http://${HOST}:${PORT}/${PATH:-mcp}", |key| {
            env.get(key).map(ToString::to_string)
        });
        assert_eq!(result.expanded, "http://localhost:8080/mcp");
        assert!(result.missing_vars.is_empty());
    }

    #[test]
    fn keeps_missing_vars_for_error_reporting() {
        let result = expand_env_vars_with("${TOKEN} ${TOKEN:-fallback}", |_| None);
        assert_eq!(result.expanded, "${TOKEN} fallback");
        assert_eq!(result.missing_vars, vec!["TOKEN"]);
    }

    #[test]
    fn leaves_unclosed_marker_unchanged() {
        let result = expand_env_vars_with("x ${TOKEN", |_| Some("secret".to_string()));
        assert_eq!(result.expanded, "x ${TOKEN");
        assert!(result.missing_vars.is_empty());
    }
}
