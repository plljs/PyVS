//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：lib.rs
//! 作者：JensenLi
//! 时间：2026/6

//! PoemAI 权限规则引擎。
//!
//! 本 crate 重建 allow、deny、ask、path guard 和 policy 的核心边界。
//! 它不读取环境变量、不访问网络，也不绕过调用方传入的安全根目录。

pub mod auto_mode;
pub mod bash_classifier;
pub mod bypass;
pub mod config;
pub mod dangerous_patterns;
pub mod decision;
pub mod denial_tracking;
pub mod engine;
pub mod error;
pub mod explainer;
pub mod filesystem;
pub mod glob_match;
pub mod logging;
pub mod matcher;
pub mod mode;
pub mod path_guard;
pub mod path_validation;
pub mod policy;
pub mod profile_transforms;
pub mod rule;
pub mod rule_parser;
pub mod security_transcript;
pub mod shadowed_rules;
pub mod tool_risk;
pub mod updates;

pub use auto_mode::{
    AutoModeClassifier, AutoModeState, SafetyLevel, auto_mode_permission_decision,
    global_auto_mode_state, is_auto_mode_active, is_auto_mode_circuit_broken,
    is_bash_command_auto_allowlisted, set_auto_mode_active, set_auto_mode_circuit_broken,
};
pub use bash_classifier::BashClassifier;
pub use bypass::{check_rule_based_permissions, should_bypass_permissions};
pub use config::{ConfigRuleEntry, PermissionConfig, RuleSource};
pub use dangerous_patterns::{
    ANT_DANGEROUS_BASH_PATTERNS, DANGEROUS_BASH_PATTERNS, DANGEROUS_POWERSHELL_PATTERNS,
    is_dangerous_bash_permission, is_dangerous_bash_permission_for_user_type,
    is_dangerous_permission, is_dangerous_permission_for_user_type,
    is_dangerous_power_shell_permission,
};
pub use decision::{PermissionDecision, PermissionEffect};
pub use denial_tracking::{
    DENIAL_LIMITS, DenialTrackingState, record_denial, record_success, should_fallback_to_prompting,
};
pub use engine::{PermissionEngine, PermissionEvaluation};
pub use error::PermissionError;
pub use explainer::{PermissionExplainer, PermissionExplanation, RiskLevel};
pub use filesystem::{
    AutoEditPathSafety, DANGEROUS_DIRECTORIES, DANGEROUS_FILES, EditableInternalPathContext,
    FilePermissionOperation, InternalPathPermission, PermissionPlatform,
    ReadableInternalPathContext, check_editable_internal_path,
    check_editable_internal_path_with_context, check_path_safety_for_auto_edit,
    check_readable_internal_path, generate_file_permission_suggestions, get_directory_for_path,
    get_paths_for_permission_check, has_suspicious_windows_path_pattern,
    is_dangerous_file_path_to_auto_edit, is_poem_config_file_path, normalize_case_for_comparison,
    normalize_logical_path, path_in_allowed_working_path, path_in_working_path, relative_path,
};
pub use glob_match::{
    ShellPermissionRule, match_command, match_command_with_case, match_wildcard_pattern,
    parse_permission_rule,
};
pub use logging::{PermissionLogEntry, PermissionLogger, PermissionSource};
pub use matcher::{
    evaluate_permission_rules, permission_rule_matches, permission_rule_matches_any,
    permission_rule_value_matches, request_candidates,
};
pub use mode::{
    PermissionMode, PermissionModeCycleOptions, PermissionModeState, cycle_permission_mode,
    get_next_permission_mode, get_permission_mode, global_permission_mode, set_permission_mode,
};
pub use path_guard::{GuardedPath, PathGuard};
pub use path_validation::{
    FileOperationType, PathPrecheck, contains_glob_pattern, contains_shell_expansion,
    contains_vulnerable_unc_path, expand_tilde, format_directory_list, glob_base_directory,
    is_dangerous_removal_path, precheck_path,
};
pub use policy::PermissionPolicy;
pub use rule::{
    PermissionOperation, PermissionRule, RuleTarget, matches_tool_content_rule, matches_tool_rule,
};
pub use rule_parser::{
    PermissionRuleValue, escape_rule_content, legacy_tool_names, normalize_legacy_tool_name,
    permission_rule_value_from_string, permission_rule_value_to_string, unescape_rule_content,
};
pub use security_transcript::{SecurityOperation, SecurityTranscript};
pub use shadowed_rules::{
    DetectUnreachableRulesOptions, ShadowType, UnreachableRule, detect_unreachable_rules,
    is_shared_setting_source,
};
pub use tool_risk::{ToolRisk, classify_tool};
pub use updates::{
    AdditionalWorkingDirectory, PermissionBehavior, PermissionRuleRecord, PermissionRuleSource,
    PermissionUpdate, PermissionUpdateDestination, ToolPermissionContext,
    ToolPermissionRulesBySource, apply_permission_rules_to_context, apply_permission_update,
    apply_permission_updates, create_read_rule_suggestion, extract_rules, get_allow_rules,
    get_ask_rules, get_deny_rules, get_rule_by_contents_for_tool_name, has_rules,
    is_permission_update_destination, remove_dangerous_permissions, restore_dangerous_permissions,
    strip_dangerous_permissions_for_auto_mode,
    strip_dangerous_permissions_for_auto_mode_with_user_type, supports_persistence,
    sync_permission_rules_from_disk, to_posix_path, transition_permission_mode,
};
