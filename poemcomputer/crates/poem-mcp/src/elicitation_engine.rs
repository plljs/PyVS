//! MCP 引导决策引擎。
//!
//! 级联决策系统，从 Codex MCP 采纳的模式：
//! 1. 自动拒绝（安全策略）
//! 2. 自动接受（安全操作）
//! 3. 策略拒绝（显式规则）
//! 4. 审核者要求（人工审核）
//! 5. 用户交互（最终回退）

use crate::McpToolInfo;
use parking_lot::RwLock;
use poem_i18n::t_with_params;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 级联决策模式。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CascadeMode {
    /// 自动拒绝（危险操作）。
    AutoDeny {
        /// 拒绝原因。
        reason: String,
    },
    /// 自动接受（安全操作）。
    AutoAccept {
        /// 批准理由。
        justification: String,
    },
    /// 策略拒绝（显式规则）。
    PolicyReject {
        /// 策略 ID。
        policy_id: String,
    },
    /// 需要审核者审核。
    ReviewerRequired {
        /// 审核者标识。
        reviewer: String,
    },
    /// 需要用户交互。
    UserInteraction {
        /// 提示信息。
        prompt: String,
    },
}

/// 决策步骤（用于审计追踪）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecisionStep {
    /// 步骤名称。
    pub step: String,
    /// 匹配结果。
    pub matched: bool,
    /// 决策（如果有）。
    pub decision: Option<CascadeMode>,
}

/// 引导决策。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ElicitationDecision {
    /// 最终决策模式。
    pub mode: CascadeMode,
    /// 决策链（审计追踪）。
    pub decision_chain: Vec<DecisionStep>,
}

impl ElicitationDecision {
    /// 是否自动接受。
    pub fn is_auto_accepted(&self) -> bool {
        matches!(self.mode, CascadeMode::AutoAccept { .. })
    }

    /// 是否被拒绝。
    pub fn is_denied(&self) -> bool {
        matches!(
            self.mode,
            CascadeMode::AutoDeny { .. } | CascadeMode::PolicyReject { .. }
        )
    }

    /// 是否需要用户交互。
    pub fn requires_user(&self) -> bool {
        matches!(
            self.mode,
            CascadeMode::UserInteraction { .. } | CascadeMode::ReviewerRequired { .. }
        )
    }
}

/// 策略决策。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyDecision {
    /// 是否允许。
    pub allowed: bool,
    /// 策略 ID（可选）。
    pub policy_id: Option<String>,
    /// 原因。
    pub reason: String,
}

/// 引导请求。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ElicitationRequest {
    /// 请求 ID。
    pub request_id: String,
    /// 服务器名。
    pub server_name: String,
    /// 工具信息（可选）。
    pub tool_info: Option<McpToolInfo>,
    /// 请求类型。
    pub request_type: ElicitationRequestType,
    /// 提示消息。
    pub message: String,
}

/// 引导请求类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ElicitationRequestType {
    /// 工具调用许可。
    ToolInvocation,
    /// 资源访问许可。
    ResourceAccess,
    /// OAuth 认证。
    OAuthAuthentication,
    /// 自定义请求。
    Custom,
}

/// 引导响应。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElicitationResponse {
    /// 请求 ID。
    pub request_id: String,
    /// 响应决策。
    pub decision: ElicitationResponseDecision,
    /// 用户输入（可选）。
    pub user_input: Option<String>,
}

/// 引导响应决策。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ElicitationResponseDecision {
    /// 接受。
    Accept,
    /// 拒绝。
    Decline,
    /// 取消。
    Cancel,
}

/// 决策规则。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecisionRule {
    /// 规则 ID。
    pub id: String,
    /// 规则描述。
    pub description: String,
    /// 匹配模式。
    pub pattern: DecisionPattern,
    /// 匹配后的决策。
    pub decision: CascadeMode,
    /// 是否启用。
    pub enabled: bool,
}

/// 决策匹配模式。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionPattern {
    /// 工具名匹配（支持通配符）。
    ToolName {
        /// 模式。
        pattern: String,
    },
    /// 服务器名匹配。
    ServerName {
        /// 模式。
        pattern: String,
    },
    /// 工具属性匹配。
    ToolProperty {
        /// 属性名。
        property: String,
        /// 属性值。
        value: String,
    },
    /// 破坏性操作。
    DestructiveOperation,
    /// 只读操作。
    ReadOnlyOperation,
    /// 组合模式（AND）。
    And {
        /// 子模式。
        patterns: Vec<DecisionPattern>,
    },
    /// 组合模式（OR）。
    Or {
        /// 子模式。
        patterns: Vec<DecisionPattern>,
    },
}

impl DecisionPattern {
    /// 检查是否匹配工具。
    pub fn matches(&self, tool: &McpToolInfo) -> bool {
        match self {
            DecisionPattern::ToolName { pattern } => {
                if pattern == "*" {
                    return true;
                }
                if pattern.ends_with('*') {
                    let prefix = &pattern[..pattern.len() - 1];
                    return tool.raw_name.starts_with(prefix);
                }
                tool.raw_name == *pattern
            }
            DecisionPattern::ServerName { pattern } => {
                if pattern == "*" {
                    return true;
                }
                if pattern.ends_with('*') {
                    let prefix = &pattern[..pattern.len() - 1];
                    return tool.server_name.starts_with(prefix);
                }
                tool.server_name == *pattern
            }
            DecisionPattern::ToolProperty { property, value } => match property.as_str() {
                "destructive" => tool.is_destructive().to_string() == *value,
                "read_only" => tool.is_read_only().to_string() == *value,
                "tier" => format!("{:?}", tool.tier) == *value,
                _ => false,
            },
            DecisionPattern::DestructiveOperation => tool.is_destructive(),
            DecisionPattern::ReadOnlyOperation => tool.is_read_only(),
            DecisionPattern::And { patterns } => patterns.iter().all(|p| p.matches(tool)),
            DecisionPattern::Or { patterns } => patterns.iter().any(|p| p.matches(tool)),
        }
    }
}

/// MCP 引导决策引擎。
///
/// 级联决策流程：
/// 1. 检查自动拒绝规则
/// 2. 检查自动接受规则
/// 3. 检查策略拒绝
/// 4. 检查是否需要审核者
/// 5. 回退到用户交互
pub struct McpElicitationEngine {
    /// 决策规则。
    rules: RwLock<Vec<DecisionRule>>,

    /// 策略缓存。
    policy_cache: RwLock<HashMap<String, PolicyDecision>>,

    /// 自动拒绝模式列表。
    auto_deny_patterns: RwLock<Vec<String>>,

    /// 自动接受模式列表。
    auto_accept_patterns: RwLock<Vec<String>>,
}

impl McpElicitationEngine {
    /// 创建引导引擎。
    pub fn new() -> Self {
        Self {
            rules: RwLock::new(Vec::new()),
            policy_cache: RwLock::new(HashMap::new()),
            auto_deny_patterns: RwLock::new(Self::default_auto_deny_patterns()),
            auto_accept_patterns: RwLock::new(Self::default_auto_accept_patterns()),
        }
    }

    /// 默认自动拒绝模式。
    fn default_auto_deny_patterns() -> Vec<String> {
        vec![
            // 危险操作
            "system.*".to_string(),
            "admin.*".to_string(),
            "exec".to_string(),
        ]
    }

    /// 默认自动接受模式。
    fn default_auto_accept_patterns() -> Vec<String> {
        vec![
            // 只读操作
            "read*".to_string(),
            "list*".to_string(),
            "get*".to_string(),
            "search*".to_string(),
        ]
    }

    /// 评估引导请求。
    ///
    /// 按级联顺序决策：
    /// 1. 自动拒绝
    /// 2. 自动接受
    /// 3. 策略拒绝
    /// 4. 审核者
    /// 5. 用户交互
    pub fn evaluate(&self, request: &ElicitationRequest) -> ElicitationDecision {
        let mut decision_chain = Vec::new();

        // 1. 检查自动拒绝
        if let Some(decision) = self.check_auto_deny(request) {
            decision_chain.push(DecisionStep {
                step: "auto_deny".to_string(),
                matched: true,
                decision: Some(decision.clone()),
            });
            return ElicitationDecision {
                mode: decision,
                decision_chain,
            };
        }
        decision_chain.push(DecisionStep {
            step: "auto_deny".to_string(),
            matched: false,
            decision: None,
        });

        // 2. 检查自动接受
        if let Some(decision) = self.check_auto_accept(request) {
            decision_chain.push(DecisionStep {
                step: "auto_accept".to_string(),
                matched: true,
                decision: Some(decision.clone()),
            });
            return ElicitationDecision {
                mode: decision,
                decision_chain,
            };
        }
        decision_chain.push(DecisionStep {
            step: "auto_accept".to_string(),
            matched: false,
            decision: None,
        });

        // 3. 检查策略拒绝
        if let Some(decision) = self.check_policy_reject(request) {
            decision_chain.push(DecisionStep {
                step: "policy_reject".to_string(),
                matched: true,
                decision: Some(decision.clone()),
            });
            return ElicitationDecision {
                mode: decision,
                decision_chain,
            };
        }
        decision_chain.push(DecisionStep {
            step: "policy_reject".to_string(),
            matched: false,
            decision: None,
        });

        // 4. 检查审核者
        if let Some(decision) = self.check_reviewer(request) {
            decision_chain.push(DecisionStep {
                step: "reviewer".to_string(),
                matched: true,
                decision: Some(decision.clone()),
            });
            return ElicitationDecision {
                mode: decision,
                decision_chain,
            };
        }
        decision_chain.push(DecisionStep {
            step: "reviewer".to_string(),
            matched: false,
            decision: None,
        });

        // 5. 回退到用户交互
        let decision = CascadeMode::UserInteraction {
            prompt: t_with_params(
                "mcp.elicitation.allowPrompt",
                &[("server", &request.server_name)],
            ),
        };
        decision_chain.push(DecisionStep {
            step: "user_interaction".to_string(),
            matched: true,
            decision: Some(decision.clone()),
        });

        ElicitationDecision {
            mode: decision,
            decision_chain,
        }
    }

    /// 检查自动拒绝。
    fn check_auto_deny(&self, request: &ElicitationRequest) -> Option<CascadeMode> {
        let patterns = self.auto_deny_patterns.read();
        let tool_name = request
            .tool_info
            .as_ref()
            .map(|t| t.raw_name.as_str())
            .unwrap_or("");

        for pattern in patterns.iter() {
            if Self::pattern_matches(pattern, tool_name) {
                return Some(CascadeMode::AutoDeny {
                    reason: t_with_params(
                        "mcp.elicitation.toolAutoDenyPattern",
                        &[("tool", tool_name), ("pattern", pattern)],
                    ),
                });
            }
        }

        // 检查工具是否为破坏性操作
        if let Some(tool) = &request.tool_info {
            if tool.is_destructive() {
                return Some(CascadeMode::AutoDeny {
                    reason: t_with_params(
                        "mcp.elicitation.toolDestructive",
                        &[("tool", &tool.raw_name)],
                    ),
                });
            }
        }

        None
    }

    /// 检查自动接受。
    fn check_auto_accept(&self, request: &ElicitationRequest) -> Option<CascadeMode> {
        let patterns = self.auto_accept_patterns.read();
        let tool_name = request
            .tool_info
            .as_ref()
            .map(|t| t.raw_name.as_str())
            .unwrap_or("");

        for pattern in patterns.iter() {
            if Self::pattern_matches(pattern, tool_name) {
                return Some(CascadeMode::AutoAccept {
                    justification: t_with_params(
                        "mcp.elicitation.toolAutoAcceptPattern",
                        &[("tool", tool_name), ("pattern", pattern)],
                    ),
                });
            }
        }

        // 检查工具是否为只读
        if let Some(tool) = &request.tool_info {
            if tool.is_read_only() {
                return Some(CascadeMode::AutoAccept {
                    justification: t_with_params(
                        "mcp.elicitation.toolReadOnly",
                        &[("tool", &tool.raw_name)],
                    ),
                });
            }
        }

        None
    }

    /// 检查策略拒绝。
    fn check_policy_reject(&self, request: &ElicitationRequest) -> Option<CascadeMode> {
        let rules = self.rules.read();
        let cache = self.policy_cache.read();

        // 检查缓存
        let cache_key = format!("{}_{}", request.server_name, request.request_id);
        if let Some(cached) = cache.get(&cache_key) {
            if !cached.allowed {
                return Some(CascadeMode::PolicyReject {
                    policy_id: cached.policy_id.clone().unwrap_or_default(),
                });
            }
        }

        // 检查规则
        for rule in rules.iter() {
            if !rule.enabled {
                continue;
            }
            if let Some(tool) = &request.tool_info {
                if rule.pattern.matches(tool) {
                    return Some(rule.decision.clone());
                }
            }
        }

        None
    }

    /// 检查审核者。
    fn check_reviewer(&self, request: &ElicitationRequest) -> Option<CascadeMode> {
        // 对于需要确认的工具，要求审核者
        if let Some(tool) = &request.tool_info {
            if tool.requires_confirmation() {
                return Some(CascadeMode::ReviewerRequired {
                    reviewer: "default".to_string(),
                });
            }
        }

        None
    }

    /// 模式匹配（简单通配符）。
    fn pattern_matches(pattern: &str, value: &str) -> bool {
        if pattern == "*" {
            return true;
        }
        if pattern.ends_with('*') {
            let prefix = &pattern[..pattern.len() - 1];
            return value.starts_with(prefix);
        }
        if pattern.starts_with('*') {
            let suffix = &pattern[1..];
            return value.ends_with(suffix);
        }
        value == pattern
    }

    /// 添加规则。
    pub fn add_rule(&self, rule: DecisionRule) {
        self.rules.write().push(rule);
    }

    /// 移除规则。
    pub fn remove_rule(&self, rule_id: &str) {
        self.rules.write().retain(|r| r.id != rule_id);
    }

    /// 添加自动拒绝模式。
    pub fn add_auto_deny_pattern(&self, pattern: String) {
        self.auto_deny_patterns.write().push(pattern);
    }

    /// 添加自动接受模式。
    pub fn add_auto_accept_pattern(&self, pattern: String) {
        self.auto_accept_patterns.write().push(pattern);
    }

    /// 缓存策略决策。
    pub fn cache_policy(&self, request_id: &str, server_name: &str, decision: PolicyDecision) {
        let cache_key = format!("{}_{}", server_name, request_id);
        self.policy_cache.write().insert(cache_key, decision);
    }

    /// 清除缓存。
    pub fn clear_cache(&self) {
        self.policy_cache.write().clear();
    }
}

impl Default for McpElicitationEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ToolAnnotations;

    fn make_tool(name: &str, server: &str) -> McpToolInfo {
        McpToolInfo::new(server, name)
    }

    fn make_destructive_tool(name: &str) -> McpToolInfo {
        McpToolInfo::new("server", name).with_annotations(ToolAnnotations {
            destructive: true,
            ..Default::default()
        })
    }

    fn make_readonly_tool(name: &str) -> McpToolInfo {
        McpToolInfo::new("server", name).with_annotations(ToolAnnotations {
            read_only: true,
            ..Default::default()
        })
    }

    #[test]
    fn engine_auto_denies_destructive_tools() {
        let engine = McpElicitationEngine::new();
        let tool = make_destructive_tool("delete_all");
        let request = ElicitationRequest {
            request_id: "req-1".to_string(),
            server_name: "server".to_string(),
            tool_info: Some(tool),
            request_type: ElicitationRequestType::ToolInvocation,
            message: "Confirm delete".to_string(),
        };

        let decision = engine.evaluate(&request);
        assert!(decision.is_denied());
    }

    #[test]
    fn engine_auto_accepts_readonly_tools() {
        let engine = McpElicitationEngine::new();
        let tool = make_readonly_tool("list_items");
        let request = ElicitationRequest {
            request_id: "req-1".to_string(),
            server_name: "server".to_string(),
            tool_info: Some(tool),
            request_type: ElicitationRequestType::ToolInvocation,
            message: "Confirm read".to_string(),
        };

        let decision = engine.evaluate(&request);
        assert!(decision.is_auto_accepted());
    }

    #[test]
    fn engine_requires_user_for_unknown() {
        let engine = McpElicitationEngine::new();
        let tool = make_tool("custom_action", "server");
        let request = ElicitationRequest {
            request_id: "req-1".to_string(),
            server_name: "server".to_string(),
            tool_info: Some(tool),
            request_type: ElicitationRequestType::ToolInvocation,
            message: "Confirm action".to_string(),
        };

        let decision = engine.evaluate(&request);
        assert!(decision.requires_user());
    }

    #[test]
    fn decision_pattern_matches_tool_name() {
        let tool = make_tool("create_issue", "github");

        let pattern = DecisionPattern::ToolName {
            pattern: "create*".to_string(),
        };
        assert!(pattern.matches(&tool));

        let pattern = DecisionPattern::ToolName {
            pattern: "delete*".to_string(),
        };
        assert!(!pattern.matches(&tool));
    }

    #[test]
    fn decision_pattern_combines_or() {
        let tool = make_tool("create_issue", "github");

        let pattern = DecisionPattern::Or {
            patterns: vec![
                DecisionPattern::ToolName {
                    pattern: "delete*".to_string(),
                },
                DecisionPattern::ServerName {
                    pattern: "github".to_string(),
                },
            ],
        };
        assert!(pattern.matches(&tool));
    }

    #[test]
    fn engine_respects_custom_rules() {
        let engine = McpElicitationEngine::new();
        engine.add_rule(DecisionRule {
            id: "rule-1".to_string(),
            description: "Deny admin tools".to_string(),
            pattern: DecisionPattern::ToolName {
                pattern: "admin*".to_string(),
            },
            decision: CascadeMode::PolicyReject {
                policy_id: "policy-admin".to_string(),
            },
            enabled: true,
        });

        let tool = make_tool("admin_settings", "server");
        let request = ElicitationRequest {
            request_id: "req-1".to_string(),
            server_name: "server".to_string(),
            tool_info: Some(tool),
            request_type: ElicitationRequestType::ToolInvocation,
            message: "Confirm admin".to_string(),
        };

        let decision = engine.evaluate(&request);
        assert!(decision.is_denied());
    }
}
