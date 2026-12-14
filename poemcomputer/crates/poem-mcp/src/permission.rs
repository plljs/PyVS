use crate::McpError;
use poem_i18n::t;

/// MCP 权限模式。
///
/// 模式用于表达 allow、deny、ask 三态权限行为。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpPermissionMode {
    /// 允许执行。
    Allow,
    /// 拒绝执行。
    Deny,
    /// 需要询问。
    Ask,
}

/// MCP 权限门。
///
/// 权限门按工具名称保存三态规则，为 MCP 工具调用提供安全边界。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct McpPermissionGate {
    /// 工具权限规则。
    pub tool_rules: Vec<(String, McpPermissionMode)>,
}

impl McpPermissionGate {
    /// 设置工具权限。
    ///
    /// `tool_name` 是工具名；`mode` 是权限模式。
    pub fn with_tool_rule(mut self, tool_name: impl Into<String>, mode: McpPermissionMode) -> Self {
        self.tool_rules.push((tool_name.into(), mode));
        self
    }

    /// 校验工具权限。
    ///
    /// `tool_name` 是工具名；返回值表示是否允许立即执行。
    pub fn require_tool_allowed(&self, tool_name: &str) -> Result<(), McpError> {
        match self
            .tool_rules
            .iter()
            .rev()
            .find(|(name, _)| name == tool_name || name == "*")
            .map(|(_, mode)| *mode)
            .unwrap_or(McpPermissionMode::Ask)
        {
            McpPermissionMode::Allow => Ok(()),
            McpPermissionMode::Deny => Err(McpError::Unauthorized),
            McpPermissionMode::Ask => Err(McpError::InvalidInput {
                reason: t("mcp.toolRequiresUserConfirmation").to_string(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{McpPermissionGate, McpPermissionMode};
    use crate::McpError;

    /// 校验权限 allow 和 deny。
    #[test]
    fn permission_gate_handles_allow_and_deny() {
        let gate = McpPermissionGate::default()
            .with_tool_rule("read", McpPermissionMode::Allow)
            .with_tool_rule("write", McpPermissionMode::Deny);
        assert!(gate.require_tool_allowed("read").is_ok());
        assert!(matches!(
            gate.require_tool_allowed("write"),
            Err(McpError::Unauthorized)
        ));
    }
}
