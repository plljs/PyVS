//! SubAgentSpec 规范定义。
//!
//! 学习 OpenDev 的 SubAgentSpec 设计，提供完整的 subagent 配置规范。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Agent 模式分类。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentMode {
    /// 主 Agent，用于顶层对话。
    Primary,
    /// 只能作为 subagent 启动。
    #[default]
    Subagent,
    /// 可以作为主 Agent 或 subagent。
    All,
}

impl AgentMode {
    /// 是否可以作为 subagent。
    pub fn can_be_subagent(&self) -> bool {
        matches!(self, Self::Subagent | Self::All)
    }

    /// 是否可以作为主 Agent。
    pub fn can_be_primary(&self) -> bool {
        matches!(self, Self::Primary | Self::All)
    }
}

/// 权限动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionAction {
    Allow,
    Deny,
    Ask,
}

/// 权限规则。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PermissionRule {
    /// 单一动作适用于该工具的所有模式。
    Action(PermissionAction),
    /// Glob 模式到动作的映射。
    Patterns(HashMap<String, PermissionAction>),
}

/// 权限模式。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentPermissionMode {
    /// 继承父 Agent 权限。
    #[default]
    Inherit,
    /// 自主模式，自动执行。
    Autonomous,
    /// 手动模式，每次询问。
    Manual,
}

/// 隔离模式。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IsolationMode {
    /// 无隔离。
    #[default]
    None,
    /// Worktree 隔离。
    Worktree,
}

/// Subagent 类型（内置）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentType {
    /// 代码库探索 Agent。
    CodeExplorer,
    /// 实现计划 Agent。
    Planner,
    /// 通用任务 Agent。
    General,
    /// 构建/测试 Agent。
    Build,
    /// 验证/审查 Agent。
    Verification,
    /// 项目初始化 Agent。
    ProjectInit,
}

impl SubagentType {
    /// 从名称解析类型。
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "Explore" | "CodeExplorer" => Some(Self::CodeExplorer),
            "Planner" => Some(Self::Planner),
            "General" => Some(Self::General),
            "Build" => Some(Self::Build),
            "Verification" | "Review" => Some(Self::Verification),
            "ProjectInit" | "project_init" => Some(Self::ProjectInit),
            _ => None,
        }
    }

    /// 获取默认工具列表。
    pub fn default_tools(&self) -> &'static [&'static str] {
        match self {
            Self::CodeExplorer => &["Read", "Grep", "Glob", "Bash", "ast_grep"],
            Self::Planner => &["Read", "Grep", "Glob", "Write", "Edit"],
            Self::General => &[], // 继承父 Agent 所有工具
            Self::Build => &["Read", "Grep", "Glob", "Bash", "Edit", "Write"],
            Self::Verification => &["Read", "Grep", "Glob", "Bash"],
            Self::ProjectInit => &["Read", "Glob", "Grep", "Bash"],
        }
    }

    /// 是否默认后台运行。
    pub fn default_background(&self) -> bool {
        matches!(self, Self::Verification)
    }

    /// 获取默认最大步数。
    pub fn default_max_steps(&self) -> u32 {
        match self {
            Self::CodeExplorer => 100,
            Self::Planner => 25,
            Self::General => 25,
            Self::Build => 50,
            Self::Verification => 30,
            Self::ProjectInit => 20,
        }
    }
}

/// SubAgent 配置规范。
///
/// 学习 OpenDev 的 SubAgentSpec 设计，支持：
/// - 工具限制
/// - 权限规则
/// - 模型覆盖
/// - 隔离模式
/// - 后台运行
/// - 最大步数限制
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubAgentSpec {
    /// Subagent 类型唯一标识。
    pub name: String,
    /// 人类可读描述。
    pub description: String,
    /// 系统提示词。
    pub system_prompt: String,
    /// 可用工具列表（空 = 继承父 Agent 所有工具）。
    #[serde(default)]
    pub tools: Vec<String>,
    /// 模型覆盖。
    #[serde(default)]
    pub model: Option<String>,
    /// 最大 ReAct 循环迭代数。
    #[serde(default)]
    pub max_steps: Option<u32>,
    /// 是否从 UI/菜单隐藏。
    #[serde(default)]
    pub hidden: bool,
    /// 温度覆盖。
    #[serde(default)]
    pub temperature: Option<f32>,
    /// Agent 模式分类。
    #[serde(default = "AgentMode::default_mode")]
    pub mode: AgentMode,
    /// 每工具权限规则。
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub permission: HashMap<String, PermissionRule>,
    /// 是否禁用。
    #[serde(default)]
    pub disable: bool,
    /// 权限模式覆盖。
    #[serde(default)]
    pub permission_mode: AgentPermissionMode,
    /// 隔离策略。
    #[serde(default)]
    pub isolation: IsolationMode,
    /// 默认后台运行。
    #[serde(default)]
    pub background: bool,
}

impl AgentMode {
    fn default_mode() -> Self {
        Self::default()
    }
}

impl SubAgentSpec {
    /// 创建新的 SubAgentSpec。
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        system_prompt: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            system_prompt: system_prompt.into(),
            tools: Vec::new(),
            model: None,
            max_steps: None,
            hidden: false,
            temperature: None,
            mode: AgentMode::Subagent,
            permission: HashMap::new(),
            disable: false,
            permission_mode: AgentPermissionMode::Inherit,
            isolation: IsolationMode::None,
            background: false,
        }
    }

    /// 设置工具列表。
    pub fn with_tools(mut self, tools: Vec<String>) -> Self {
        self.tools = tools;
        self
    }

    /// 设置模型覆盖。
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    /// 设置最大步数。
    pub fn with_max_steps(mut self, max_steps: u32) -> Self {
        self.max_steps = Some(max_steps);
        self
    }

    /// 设置后台运行。
    pub fn with_background(mut self, background: bool) -> Self {
        self.background = background;
        self
    }

    /// 设置温度。
    pub fn with_temperature(mut self, temperature: f32) -> Self {
        self.temperature = Some(temperature);
        self
    }

    /// 设置隐藏。
    pub fn with_hidden(mut self, hidden: bool) -> Self {
        self.hidden = hidden;
        self
    }

    /// 设置权限模式。
    pub fn with_permission_mode(mut self, mode: AgentPermissionMode) -> Self {
        self.permission_mode = mode;
        self
    }

    /// 设置隔离模式。
    pub fn with_isolation(mut self, isolation: IsolationMode) -> Self {
        self.isolation = isolation;
        self
    }

    /// 添加权限规则。
    pub fn with_permission_rule(mut self, tool: impl Into<String>, rule: PermissionRule) -> Self {
        self.permission.insert(tool.into(), rule);
        self
    }

    /// 是否有工具限制。
    pub fn has_tool_restriction(&self) -> bool {
        !self.tools.is_empty()
    }

    /// 获取被禁用的工具列表（根据权限规则）。
    pub fn disabled_tools(&self, all_tools: &[&str]) -> Vec<String> {
        let mut disabled = Vec::new();
        for tool in all_tools {
            if let Some(rule) = self.permission.get(*tool) {
                if Self::is_tool_denied(rule) {
                    disabled.push(tool.to_string());
                }
            }
        }
        disabled
    }

    /// 检查工具是否被拒绝。
    fn is_tool_denied(rule: &PermissionRule) -> bool {
        match rule {
            PermissionRule::Action(action) => *action == PermissionAction::Deny,
            PermissionRule::Patterns(patterns) => {
                // 如果所有模式都是 Deny，则视为完全拒绝
                patterns.values().all(|a| *a == PermissionAction::Deny)
            }
        }
    }
}

// ============================================================================
// 内置 Subagent 定义
// ============================================================================

/// 创建内置代码探索 Agent。
pub fn code_explorer_spec(system_prompt: &str) -> SubAgentSpec {
    SubAgentSpec::new(
        "Explore",
        "Deep LOCAL codebase exploration for research",
        system_prompt,
    )
    .with_tools(
        SubagentType::CodeExplorer
            .default_tools()
            .iter()
            .map(|s| s.to_string())
            .collect(),
    )
    .with_max_steps(SubagentType::CodeExplorer.default_max_steps())
}

/// 创建内置计划 Agent。
pub fn planner_spec(system_prompt: &str) -> SubAgentSpec {
    SubAgentSpec::new(
        "Planner",
        "Creates implementation plans with step-by-step breakdowns",
        system_prompt,
    )
    .with_tools(
        SubagentType::Planner
            .default_tools()
            .iter()
            .map(|s| s.to_string())
            .collect(),
    )
    .with_max_steps(SubagentType::Planner.default_max_steps())
}

/// 创建内置通用 Agent。
pub fn general_spec(system_prompt: &str) -> SubAgentSpec {
    SubAgentSpec::new(
        "General",
        "Versatile multi-step agent for complex tasks",
        system_prompt,
    )
    .with_max_steps(SubagentType::General.default_max_steps())
}

/// 创建内置构建 Agent。
pub fn build_spec(system_prompt: &str) -> SubAgentSpec {
    SubAgentSpec::new(
        "Build",
        "Build/test and fix compilation errors",
        system_prompt,
    )
    .with_tools(
        SubagentType::Build
            .default_tools()
            .iter()
            .map(|s| s.to_string())
            .collect(),
    )
    .with_max_steps(SubagentType::Build.default_max_steps())
}

/// 创建内置验证 Agent。
pub fn verification_spec(system_prompt: &str) -> SubAgentSpec {
    SubAgentSpec::new(
        "Verification",
        "Adversarial code review agent for quality checks",
        system_prompt,
    )
    .with_tools(
        SubagentType::Verification
            .default_tools()
            .iter()
            .map(|s| s.to_string())
            .collect(),
    )
    .with_max_steps(SubagentType::Verification.default_max_steps())
    .with_background(SubagentType::Verification.default_background())
}

/// 创建内置项目初始化 Agent。
pub fn project_init_spec(system_prompt: &str) -> SubAgentSpec {
    SubAgentSpec::new(
        "ProjectInit",
        "Generate project instructions and documentation",
        system_prompt,
    )
    .with_tools(
        SubagentType::ProjectInit
            .default_tools()
            .iter()
            .map(|s| s.to_string())
            .collect(),
    )
    .with_max_steps(SubagentType::ProjectInit.default_max_steps())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_new_and_with_methods() {
        let spec = SubAgentSpec::new("Test", "Test agent", "test prompt")
            .with_tools(vec!["Read".to_string()])
            .with_max_steps(10)
            .with_background(true);

        assert_eq!(spec.name, "Test");
        assert_eq!(spec.tools, vec!["Read"]);
        assert_eq!(spec.max_steps, Some(10));
        assert!(spec.background);
    }

    #[test]
    fn agent_mode_can_be_subagent() {
        assert!(AgentMode::Subagent.can_be_subagent());
        assert!(AgentMode::All.can_be_subagent());
        assert!(!AgentMode::Primary.can_be_subagent());
    }

    #[test]
    fn agent_mode_can_be_primary() {
        assert!(AgentMode::Primary.can_be_primary());
        assert!(AgentMode::All.can_be_primary());
        assert!(!AgentMode::Subagent.can_be_primary());
    }

    #[test]
    fn subagent_type_from_name() {
        assert_eq!(
            SubagentType::from_name("Explore"),
            Some(SubagentType::CodeExplorer)
        );
        assert_eq!(
            SubagentType::from_name("Planner"),
            Some(SubagentType::Planner)
        );
        assert_eq!(
            SubagentType::from_name("General"),
            Some(SubagentType::General)
        );
        assert_eq!(SubagentType::from_name("Unknown"), None);
    }

    #[test]
    fn subagent_type_default_tools() {
        let tools = SubagentType::CodeExplorer.default_tools();
        assert!(tools.contains(&"Read"));
        assert!(tools.contains(&"Grep"));
        assert!(tools.contains(&"Bash"));
    }

    #[test]
    fn disabled_tools_from_permission_rules() {
        let spec = SubAgentSpec::new("Test", "Test", "test")
            .with_permission_rule("Bash", PermissionRule::Action(PermissionAction::Deny));

        let disabled = spec.disabled_tools(&["Bash", "Read", "Edit"]);
        assert_eq!(disabled, vec!["Bash"]);
    }
}
