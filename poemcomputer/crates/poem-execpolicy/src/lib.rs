//! PoemAI 执行策略引擎。
//!
//! 本 crate 是以下两者的**融合**：
//!
//! ## Codex execpolicy
//!
//! - `Decision` 枚举（Allow/Prompt/Forbidden）
//! - 用于命令和网络匹配的 `PrefixRule` + `NetworkRule`
//! - 带启发式回退的 `Policy::check()`
//! - 携带匹配规则的 `Evaluation` 结果
//! - 规则文件解析（TOML/JSON）
//!
//! ## PoemAI 权限引擎
//!
//! - 会话级决策缓存（来自 `PermissionPolicy.session_cache`）
//! - 通过 bridge 特性与现有 `PathGuard` 集成
//! - 清晰的规则排序语义
//! - `PermissionDecision` 概念适配为 `ExecDecision`
//!
//! ## 本 crate 提供的能力
//!
//! 1. 多层级命令审批（前缀规则 → 启发式）
//! 2. 网络访问控制（主机 + 协议规则）
//! 3. 审批的会话级缓存
//! 4. 基于 TOML/JSON 的可配置策略
//! 5. 内置 safe/strict/default 策略
//! 6. 可选桥接到 `poem-permission` 以统一策略管理
//!
//! ## 特性：permission-bridge
//!
//! 启用 `permission-bridge` 特性可将现有 `PermissionRule`
//! 对象转换为 execpolicy 规则：
//!
//! ```toml
//! [dependencies]
//! poem-execpolicy = { features = ["permission-bridge"] }
//! ```
//!
//! ```rust,ignore
//! use poem_execpolicy::rule::permission_rules_to_exec_policy;
//!
//! let rules = vec![/* PermissionRule from poem-permission */];
//! let policy = permission_rules_to_exec_policy(&rules);
//! ```

pub mod command_line;
pub mod decision;
pub mod error;
pub mod parser;
pub mod policy;
pub mod rule;

pub use command_line::{
    contains_shell_control_syntax, tokenize_command_line, tokenize_powershell_command_line,
};
pub use decision::{Evaluation, ExecDecision, NetworkProtocol, RuleMatch};
pub use error::{ExecPolicyError, ExecPolicyResult};
pub use parser::PolicyParser;
pub use policy::{ExecPolicy, ExecPolicyOptions, ExecPolicySummary};
pub use rule::{ExecPolicyRules, NetworkRule, PatternToken, PrefixPattern, PrefixRule};

#[cfg(feature = "permission-bridge")]
pub use rule::{
    BridgedPermissionRule, permission_rule_to_prefix_rule, permission_rules_to_exec_policy,
};
