//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：tool_risk.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 工具风险分级。
//!
//! 根据工具名称判断风险级别，用于自动模式下的权限决策。

use serde::{Deserialize, Serialize};

/// 工具风险级别。
///
/// 风险级别从低到高排列，用于自动模式下的权限决策。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ToolRisk {
    /// 安全操作（只读、无副作用）。
    Safe,
    /// 低风险操作（写用户数据）。
    LowRisk,
    /// 中风险操作（执行命令、网络请求）。
    MediumRisk,
    /// 高风险操作（删除文件、修改系统）。
    HighRisk,
}

impl ToolRisk {
    /// 返回风险级别名称。
    pub fn name(self) -> &'static str {
        match self {
            ToolRisk::Safe => "safe",
            ToolRisk::LowRisk => "low_risk",
            ToolRisk::MediumRisk => "medium_risk",
            ToolRisk::HighRisk => "high_risk",
        }
    }
}

/// 分类工具风险级别。
///
/// `tool_name` 是工具名称；返回值是风险级别。
/// 未知工具默认为中风险。
pub fn classify_tool(tool_name: &str) -> ToolRisk {
    match tool_name {
        // 只读工具：安全
        "Read" | "Glob" | "Grep" | "WebFetch" | "WebSearch" | "LSP" | "Skill" => ToolRisk::Safe,

        // 写入工具：低风险
        "Write" | "Edit" | "TodoWrite" | "NotebookEdit" => ToolRisk::LowRisk,

        // 命令执行：中风险
        "Shell" | "Bash" | "PowerShell" | "REPL" => ToolRisk::MediumRisk,

        // MCP 工具：中风险
        "McpCall" | "McpReadResource" | "McpGetPrompt" => ToolRisk::MediumRisk,

        // 破坏性操作：高风险
        "Delete" | "Remove" => ToolRisk::HighRisk,

        // 未知工具默认中风险
        _ => ToolRisk::MediumRisk,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验只读工具分类为安全。
    #[test]
    fn classify_read_only_as_safe() {
        assert_eq!(classify_tool("Read"), ToolRisk::Safe);
        assert_eq!(classify_tool("Glob"), ToolRisk::Safe);
        assert_eq!(classify_tool("Grep"), ToolRisk::Safe);
        assert_eq!(classify_tool("WebFetch"), ToolRisk::Safe);
        assert_eq!(classify_tool("WebSearch"), ToolRisk::Safe);
        assert_eq!(classify_tool("LSP"), ToolRisk::Safe);
        assert_eq!(classify_tool("Skill"), ToolRisk::Safe);
    }

    /// 校验写入工具分类为低风险。
    #[test]
    fn classify_write_as_low_risk() {
        assert_eq!(classify_tool("Write"), ToolRisk::LowRisk);
        assert_eq!(classify_tool("Edit"), ToolRisk::LowRisk);
        assert_eq!(classify_tool("TodoWrite"), ToolRisk::LowRisk);
        assert_eq!(classify_tool("NotebookEdit"), ToolRisk::LowRisk);
    }

    /// 校验命令执行工具分类为中风险。
    #[test]
    fn classify_shell_as_medium_risk() {
        assert_eq!(classify_tool("Shell"), ToolRisk::MediumRisk);
        assert_eq!(classify_tool("Bash"), ToolRisk::MediumRisk);
        assert_eq!(classify_tool("PowerShell"), ToolRisk::MediumRisk);
        assert_eq!(classify_tool("REPL"), ToolRisk::MediumRisk);
    }

    /// 校验 MCP 工具分类为中风险。
    #[test]
    fn classify_mcp_as_medium_risk() {
        assert_eq!(classify_tool("McpCall"), ToolRisk::MediumRisk);
        assert_eq!(classify_tool("McpReadResource"), ToolRisk::MediumRisk);
        assert_eq!(classify_tool("McpGetPrompt"), ToolRisk::MediumRisk);
    }

    /// 校验破坏性工具分类为高风险。
    #[test]
    fn classify_destructive_as_high_risk() {
        assert_eq!(classify_tool("Delete"), ToolRisk::HighRisk);
        assert_eq!(classify_tool("Remove"), ToolRisk::HighRisk);
    }

    /// 校验未知工具默认为中风险。
    #[test]
    fn classify_unknown_as_medium_risk() {
        assert_eq!(classify_tool("UnknownTool"), ToolRisk::MediumRisk);
        assert_eq!(classify_tool("CustomPlugin"), ToolRisk::MediumRisk);
    }

    /// 校验风险级别排序。
    #[test]
    fn risk_level_ordering() {
        assert!(ToolRisk::Safe < ToolRisk::LowRisk);
        assert!(ToolRisk::LowRisk < ToolRisk::MediumRisk);
        assert!(ToolRisk::MediumRisk < ToolRisk::HighRisk);
    }

    /// 校验风险级别名称。
    #[test]
    fn risk_level_names() {
        assert_eq!(ToolRisk::Safe.name(), "safe");
        assert_eq!(ToolRisk::LowRisk.name(), "low_risk");
        assert_eq!(ToolRisk::MediumRisk.name(), "medium_risk");
        assert_eq!(ToolRisk::HighRisk.name(), "high_risk");
    }

    /// 锁定自动权限中的只读/破坏性工具矩阵，避免 Windows 删除类工具降级为安全或低风险。
    #[test]
    fn classify_read_only_and_destructive_matrix() {
        let read_only = [
            "Read",
            "Glob",
            "Grep",
            "WebFetch",
            "WebSearch",
            "LSP",
            "Skill",
        ];
        for tool in read_only {
            assert_eq!(classify_tool(tool), ToolRisk::Safe, "{tool}");
        }

        let destructive = ["Delete", "Remove"];
        for tool in destructive {
            assert_eq!(classify_tool(tool), ToolRisk::HighRisk, "{tool}");
        }

        let command_execution = ["Shell", "Bash", "PowerShell", "REPL"];
        for tool in command_execution {
            assert_eq!(classify_tool(tool), ToolRisk::MediumRisk, "{tool}");
        }
    }
}
