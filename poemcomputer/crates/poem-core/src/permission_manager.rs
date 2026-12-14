//! 完整权限系统。
//!
//! 本模块提供完整的权限检查和持久化功能，对齐 TS `permissions.ts`。

use poem_i18n::t;
use poem_protocol::ToolUse;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

/// 权限决策。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum PermissionDecision {
    /// 允许。
    Allow,
    /// 拒绝。
    Deny,
    /// 询问用户。
    Ask,
}

impl Default for PermissionDecision {
    fn default() -> Self {
        Self::Ask
    }
}

/// 工具权限规则。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolPermissionRule {
    /// 工具名称模式（支持通配符）。
    pub tool_pattern: String,
    /// 决策。
    pub decision: PermissionDecision,
    /// 是否永久保存。
    pub persistent: bool,
}

/// 权限存储。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PermissionStore {
    /// 工具权限规则。
    pub tool_rules: Vec<ToolPermissionRule>,
    /// Bash 命令权限规则。
    pub bash_rules: Vec<BashPermissionRule>,
    /// 文件路径权限规则。
    pub path_rules: Vec<PathPermissionRule>,
}

/// Bash 命令权限规则。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BashPermissionRule {
    /// 命令模式。
    pub command_pattern: String,
    /// 决策。
    pub decision: PermissionDecision,
    /// 是否永久保存。
    pub persistent: bool,
}

/// 文件路径权限规则。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PathPermissionRule {
    /// 路径模式。
    pub path_pattern: String,
    /// 操作类型。
    pub operation: PathOperation,
    /// 决策。
    pub decision: PermissionDecision,
    /// 是否永久保存。
    pub persistent: bool,
}

/// 文件操作类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum PathOperation {
    Read,
    Write,
    Delete,
}

/// 权限管理器。
#[derive(Debug, Clone)]
pub struct PermissionManager {
    /// 权限存储。
    store: PermissionStore,
    /// 权限文件路径。
    file_path: Option<PathBuf>,
    /// 本会话临时允许的工具。
    session_allowed_tools: HashSet<String>,
    /// 本会话临时允许的 Bash 命令。
    session_allowed_commands: HashSet<String>,
}

impl PermissionManager {
    /// 创建权限管理器。
    pub fn new() -> Self {
        Self {
            store: PermissionStore::default(),
            file_path: None,
            session_allowed_tools: HashSet::new(),
            session_allowed_commands: HashSet::new(),
        }
    }

    /// 从文件加载权限。
    pub fn load(file_path: impl Into<PathBuf>) -> Result<Self, PermissionError> {
        let file_path = file_path.into();
        let store = if file_path.exists() {
            let content = fs::read_to_string(&file_path).map_err(|error| PermissionError::Io {
                context: t("permission.readFileFailed"),
                source: error,
            })?;
            serde_json::from_str(&content).map_err(|source| PermissionError::Serde {
                context: t("permission.parsePermissionStoreFailed"),
                source,
            })?
        } else {
            PermissionStore::default()
        };

        Ok(Self {
            store,
            file_path: Some(file_path),
            session_allowed_tools: HashSet::new(),
            session_allowed_commands: HashSet::new(),
        })
    }

    /// 检查工具权限。
    pub fn check_tool(&self, tool_use: &ToolUse) -> PermissionDecision {
        // 先检查会话临时允许
        if self.session_allowed_tools.contains(&tool_use.name) {
            return PermissionDecision::Allow;
        }

        // 检查持久化规则
        for rule in &self.store.tool_rules {
            if pattern_matches(&rule.tool_pattern, &tool_use.name) {
                return rule.decision;
            }
        }

        PermissionDecision::Ask
    }

    /// 检查 Bash 命令权限。
    pub fn check_bash_command(&self, command: &str) -> PermissionDecision {
        // 先检查会话临时允许
        if self.session_allowed_commands.contains(command) {
            return PermissionDecision::Allow;
        }

        // 检查持久化规则
        for rule in &self.store.bash_rules {
            if pattern_matches(&rule.command_pattern, command) {
                return rule.decision;
            }
        }

        PermissionDecision::Ask
    }

    /// 检查文件路径权限。
    pub fn check_path(&self, path: &Path, operation: PathOperation) -> PermissionDecision {
        let path_str = path.to_string_lossy();

        for rule in &self.store.path_rules {
            if rule.operation == operation && pattern_matches(&rule.path_pattern, &path_str) {
                return rule.decision;
            }
        }

        PermissionDecision::Ask
    }

    /// 添加工具权限规则。
    pub fn add_tool_rule(
        &mut self,
        tool_pattern: impl Into<String>,
        decision: PermissionDecision,
        persistent: bool,
    ) -> Result<(), PermissionError> {
        let rule = ToolPermissionRule {
            tool_pattern: tool_pattern.into(),
            decision,
            persistent,
        };
        self.store.tool_rules.push(rule);
        if persistent {
            self.save()?;
        }
        Ok(())
    }

    /// 添加 Bash 命令权限规则。
    pub fn add_bash_rule(
        &mut self,
        command_pattern: impl Into<String>,
        decision: PermissionDecision,
        persistent: bool,
    ) -> Result<(), PermissionError> {
        let rule = BashPermissionRule {
            command_pattern: command_pattern.into(),
            decision,
            persistent,
        };
        self.store.bash_rules.push(rule);
        if persistent {
            self.save()?;
        }
        Ok(())
    }

    /// 添加路径权限规则。
    pub fn add_path_rule(
        &mut self,
        path_pattern: impl Into<String>,
        operation: PathOperation,
        decision: PermissionDecision,
        persistent: bool,
    ) -> Result<(), PermissionError> {
        let rule = PathPermissionRule {
            path_pattern: path_pattern.into(),
            operation,
            decision,
            persistent,
        };
        self.store.path_rules.push(rule);
        if persistent {
            self.save()?;
        }
        Ok(())
    }

    /// 临时允许工具（仅当前会话）。
    pub fn allow_tool_for_session(&mut self, tool_name: impl Into<String>) {
        self.session_allowed_tools.insert(tool_name.into());
    }

    /// 临时允许 Bash 命令（仅当前会话）。
    pub fn allow_command_for_session(&mut self, command: impl Into<String>) {
        self.session_allowed_commands.insert(command.into());
    }

    /// 保存权限到文件。
    pub fn save(&self) -> Result<(), PermissionError> {
        let Some(file_path) = &self.file_path else {
            return Ok(());
        };

        // 只保存持久化规则
        let persistent_store = PermissionStore {
            tool_rules: self
                .store
                .tool_rules
                .iter()
                .filter(|r| r.persistent)
                .cloned()
                .collect(),
            bash_rules: self
                .store
                .bash_rules
                .iter()
                .filter(|r| r.persistent)
                .cloned()
                .collect(),
            path_rules: self
                .store
                .path_rules
                .iter()
                .filter(|r| r.persistent)
                .cloned()
                .collect(),
        };

        if let Some(parent) = file_path.parent() {
            fs::create_dir_all(parent).map_err(|error| PermissionError::Io {
                context: t("permission.createPermissionDirFailed"),
                source: error,
            })?;
        }

        let content = serde_json::to_string_pretty(&persistent_store).map_err(|error| {
            PermissionError::Serde {
                context: t("permission.serializePermissionStoreFailed"),
                source: error,
            }
        })?;

        fs::write(file_path, content).map_err(|error| PermissionError::Io {
            context: t("permission.writePermissionFileFailed"),
            source: error,
        })?;

        Ok(())
    }

    /// 清除会话临时权限。
    pub fn clear_session_permissions(&mut self) {
        self.session_allowed_tools.clear();
        self.session_allowed_commands.clear();
    }
}

impl Default for PermissionManager {
    fn default() -> Self {
        Self::new()
    }
}

/// 权限错误。
///
/// 错误码占用 poem-core permission-manager 子范围 0xP0010001–0xP0010002。
/// 每个变体在 `Display` 展示串中内联错误码，并由 `error_code()` 返回同一稳定
/// 字符串。注意与 poem-permission 的 `PermissionError`（0xP0004 段）区分。
#[derive(Debug)]
pub enum PermissionError {
    /// IO 错误。
    Io {
        context: String,
        source: std::io::Error,
    },
    /// 序列化错误。
    Serde {
        context: String,
        source: serde_json::Error,
    },
}

impl PermissionError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    pub fn error_code(&self) -> &'static str {
        match self {
            PermissionError::Io { .. } => "0xP0010001",
            PermissionError::Serde { .. } => "0xP0010002",
        }
    }
}

impl std::fmt::Display for PermissionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PermissionError::Io { context, source } => {
                write!(f, "[0xP0010001] {}: {}", context, source)
            }
            PermissionError::Serde { context, source } => {
                write!(f, "[0xP0010002] {}: {}", context, source)
            }
        }
    }
}

impl std::error::Error for PermissionError {}

/// 检查模式是否匹配字符串。
///
/// 支持通配符 `*` 匹配任意字符。
fn pattern_matches(pattern: &str, value: &str) -> bool {
    if pattern == "*" {
        return true;
    }

    if !pattern.contains('*') {
        return pattern == value;
    }

    // 简单的通配符匹配
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 2 {
        let prefix = parts[0];
        let suffix = parts[1];
        return value.starts_with(prefix) && value.ends_with(suffix);
    }

    // 更复杂的模式使用 glob 匹配
    if let Ok(glob) = glob::Pattern::new(pattern) {
        return glob.matches(value);
    }

    pattern == value
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_protocol::{ToolUse, ToolUseId};
    use tempfile::tempdir;

    fn make_tool_use(name: &str) -> ToolUse {
        ToolUse::new(ToolUseId::new("test".to_string()).unwrap(), name, "{}").unwrap()
    }

    #[test]
    fn permission_manager_default_asks() {
        let mgr = PermissionManager::new();
        let tool_use = make_tool_use("Bash");
        assert_eq!(mgr.check_tool(&tool_use), PermissionDecision::Ask);
    }

    #[test]
    fn add_tool_rule_persists() {
        let temp = tempdir().unwrap();
        let file_path = temp.path().join("permissions.json");

        let mut mgr = PermissionManager::load(&file_path).unwrap();
        mgr.add_tool_rule("Bash", PermissionDecision::Allow, true)
            .unwrap();

        // 重新加载
        let mgr2 = PermissionManager::load(&file_path).unwrap();
        let tool_use = make_tool_use("Bash");
        assert_eq!(mgr2.check_tool(&tool_use), PermissionDecision::Allow);
    }

    #[test]
    fn malformed_permission_store_fails_closed_instead_of_resetting_rules() {
        let temp = tempdir().unwrap();
        let file_path = temp.path().join("permissions.json");
        std::fs::write(&file_path, "{\"toolRules\": [").unwrap();

        let error = PermissionManager::load(&file_path).unwrap_err();
        assert!(matches!(error, PermissionError::Serde { .. }));
    }

    #[test]
    fn session_allow_overrides_rules() {
        let mut mgr = PermissionManager::new();
        mgr.allow_tool_for_session("Bash");

        let tool_use = make_tool_use("Bash");
        assert_eq!(mgr.check_tool(&tool_use), PermissionDecision::Allow);
    }

    #[test]
    fn pattern_matches_wildcard() {
        assert!(pattern_matches("*", "anything"));
        assert!(pattern_matches("Bash*", "Bash(ls)"));
        assert!(pattern_matches("*ls*", "run ls -la"));
        assert!(!pattern_matches("Read", "Write"));
    }

    #[test]
    fn check_bash_command() {
        let mut mgr = PermissionManager::new();
        mgr.add_bash_rule("git*", PermissionDecision::Allow, false)
            .unwrap();

        assert_eq!(
            mgr.check_bash_command("git status"),
            PermissionDecision::Allow
        );
        assert_eq!(
            mgr.check_bash_command("npm install"),
            PermissionDecision::Ask
        );
    }

    #[test]
    fn check_path_permission() {
        let mut mgr = PermissionManager::new();
        mgr.add_path_rule(
            "/tmp/*",
            PathOperation::Write,
            PermissionDecision::Allow,
            false,
        )
        .unwrap();

        assert_eq!(
            mgr.check_path(Path::new("/tmp/test.txt"), PathOperation::Write),
            PermissionDecision::Allow
        );
        assert_eq!(
            mgr.check_path(Path::new("/etc/passwd"), PathOperation::Write),
            PermissionDecision::Ask
        );
    }
}
