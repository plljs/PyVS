//! 数据库类型定义。

use chrono::Utc;
use poem_protocol::SessionId;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// 目标 ID 类型。
pub type GoalId = String;

/// 线程元数据。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadMetadata {
    /// 线程（会话）ID。
    pub id: SessionId,
    /// 线程名称（可选）。
    pub name: Option<String>,
    /// 创建时间戳（Unix 秒）。
    pub created_at: i64,
    /// 最后更新时间戳（Unix 秒）。
    pub updated_at: i64,
    /// 工作目录。
    pub working_dir: PathBuf,
    /// 模型名称。
    pub model: Option<String>,
    /// 线程状态。
    pub status: ThreadStatus,
    /// 消息数量。
    pub message_count: u64,
    /// 关联的目标 ID。
    pub goal_id: Option<GoalId>,
    /// 父线程 ID（用于分叉关系）。
    pub parent_thread_id: Option<SessionId>,
    /// 附加元数据（JSON）。
    #[serde(default)]
    pub metadata: serde_json::Map<String, serde_json::Value>,
}

impl ThreadMetadata {
    /// 创建新的线程元数据。
    pub fn new(id: SessionId, working_dir: PathBuf) -> Self {
        let now = Utc::now().timestamp();
        Self {
            id,
            name: None,
            created_at: now,
            updated_at: now,
            working_dir,
            model: None,
            status: ThreadStatus::Active,
            message_count: 0,
            goal_id: None,
            parent_thread_id: None,
            metadata: serde_json::Map::new(),
        }
    }

    /// 设置线程名称。
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// 设置模型。
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }
}

/// 线程状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThreadStatus {
    /// 线程处于活动状态。
    #[default]
    Active,
    /// 线程已归档（软删除）。
    Archived,
    /// 线程已删除（等待清理）。
    Deleted,
}

impl ThreadStatus {
    /// 以字符串获取状态。
    pub fn as_str(&self) -> &'static str {
        match self {
            ThreadStatus::Active => "active",
            ThreadStatus::Archived => "archived",
            ThreadStatus::Deleted => "deleted",
        }
    }

    /// 从字符串解析状态。
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "active" => Some(ThreadStatus::Active),
            "archived" => Some(ThreadStatus::Archived),
            "deleted" => Some(ThreadStatus::Deleted),
            _ => None,
        }
    }
}

/// 目标定义。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Goal {
    /// 目标 ID。
    pub id: GoalId,
    /// 线程 ID。
    pub thread_id: SessionId,
    /// 目标描述。
    pub description: String,
    /// 目标状态。
    pub status: GoalStatus,
    /// 创建时间戳。
    pub created_at: i64,
    /// 最后更新时间戳。
    pub updated_at: i64,
    /// 进度（0.0 - 1.0）。
    pub progress: f64,
    /// 父目标 ID（用于子目标）。
    pub parent_goal_id: Option<GoalId>,
    /// 子目标 ID 列表。
    #[serde(default)]
    pub sub_goals: Vec<GoalId>,
}

impl Goal {
    /// 创建新目标。
    pub fn new(id: GoalId, thread_id: SessionId, description: String) -> Self {
        let now = Utc::now().timestamp();
        Self {
            id,
            thread_id,
            description,
            status: GoalStatus::Pending,
            created_at: now,
            updated_at: now,
            progress: 0.0,
            parent_goal_id: None,
            sub_goals: Vec::new(),
        }
    }

    /// 检查目标是否完成。
    pub fn is_complete(&self) -> bool {
        self.status == GoalStatus::Completed || self.progress >= 1.0
    }

    /// 检查目标是否失败。
    pub fn is_failed(&self) -> bool {
        self.status == GoalStatus::Failed
    }
}

/// 目标状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GoalStatus {
    /// 目标待处理。
    #[default]
    Pending,
    /// 目标进行中。
    InProgress,
    /// 目标已完成。
    Completed,
    /// 目标已失败。
    Failed,
}

impl GoalStatus {
    /// 以字符串获取状态。
    pub fn as_str(&self) -> &'static str {
        match self {
            GoalStatus::Pending => "pending",
            GoalStatus::InProgress => "in_progress",
            GoalStatus::Completed => "completed",
            GoalStatus::Failed => "failed",
        }
    }

    /// 从字符串解析状态。
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(GoalStatus::Pending),
            "in_progress" => Some(GoalStatus::InProgress),
            "completed" => Some(GoalStatus::Completed),
            "failed" => Some(GoalStatus::Failed),
            _ => None,
        }
    }
}

/// 记忆条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryEntry {
    /// 记忆 ID。
    pub id: String,
    /// 线程 ID。
    pub thread_id: SessionId,
    /// 记忆范围。
    pub scope: MemoryScope,
    /// 记忆键。
    pub key: String,
    /// 记忆值。
    pub value: String,
    /// MemOS-compatible metadata, including provenance, embeddings and history.
    #[serde(default = "default_memory_metadata")]
    pub metadata: serde_json::Value,

    /// 创建时间戳。
    pub created_at: i64,
    /// 最后更新时间戳。
    #[serde(default = "current_unix_timestamp")]
    pub updated_at: i64,
    /// 最近一次成功授权读取的时间戳。
    #[serde(default)]
    pub accessed_at: Option<i64>,
    /// 过期时间戳（可选）。
    #[serde(default)]
    pub expires_at: Option<i64>,
    /// 稳定的来源标识，例如 `conversation`、`file` 或 `import`。
    #[serde(default = "default_memory_source")]
    pub source: String,
    /// 拥有此记录的工作区。仅旧数据允许为空。
    #[serde(default)]
    pub workspace_id: String,
    /// 可选的用户所有者。非空值必须与访问上下文匹配。
    #[serde(default)]
    pub owner_user_id: Option<String>,
    /// 可选的代理所有者。非空值必须与访问上下文匹配。
    #[serde(default)]
    pub owner_agent_id: Option<String>,
    /// 软删除时间戳。已删除记录永不参与召回。
    #[serde(default)]
    pub deleted_at: Option<i64>,
    /// 请求删除的主体。
    #[serde(default)]
    pub deleted_by: Option<String>,
    /// 可审计的删除原因。
    #[serde(default)]
    pub deletion_reason: Option<String>,
    /// 用于创建向量的嵌入模型标识。
    #[serde(default)]
    pub embedding_model: Option<String>,
    /// 模型或管线专用的嵌入版本。
    #[serde(default)]
    pub embedding_version: Option<String>,
    /// 用于拒绝不兼容嵌入的向量维度。
    #[serde(default)]
    pub embedding_dimension: Option<u32>,
    /// 存储的向量是否已进行 L2 归一化。
    #[serde(default)]
    pub embedding_normalized: bool,
}

fn default_memory_metadata() -> serde_json::Value {
    serde_json::json!({"status":"activated","version":1,"history":[]})
}

impl MemoryEntry {
    /// 创建新的记忆条目。
    pub fn new(thread_id: SessionId, scope: MemoryScope, key: String, value: String) -> Self {
        let id = uuid::Uuid::now_v7().to_string();
        let now = Utc::now().timestamp();
        Self {
            id,
            thread_id,
            scope,
            key,
            value,
            metadata: default_memory_metadata(),
            created_at: now,
            updated_at: now,
            accessed_at: None,
            expires_at: None,
            source: default_memory_source(),
            workspace_id: String::new(),
            owner_user_id: None,
            owner_agent_id: None,
            deleted_at: None,
            deleted_by: None,
            deletion_reason: None,
            embedding_model: None,
            embedding_version: None,
            embedding_dimension: None,
            embedding_normalized: false,
        }
    }

    /// 附加授权读取和导出所使用的所有权边界。
    pub fn with_ownership(
        mut self,
        workspace_id: impl Into<String>,
        user_id: Option<String>,
        agent_id: Option<String>,
    ) -> Self {
        self.workspace_id = workspace_id.into();
        self.owner_user_id = user_id;
        self.owner_agent_id = agent_id;
        self
    }

    /// 设置用于溯源和删除传播的来源标识。
    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = source.into();
        self
    }

    /// 附加带版本的嵌入描述。
    pub fn with_embedding(
        mut self,
        model: impl Into<String>,
        version: impl Into<String>,
        dimension: u32,
        normalized: bool,
    ) -> Self {
        self.embedding_model = Some(model.into());
        self.embedding_version = Some(version.into());
        self.embedding_dimension = Some(dimension);
        self.embedding_normalized = normalized;
        self
    }

    /// 在后端持久化或导入前验证记录不变量。
    pub fn validate(&self) -> Result<(), String> {
        if !self.metadata.is_object() {
            return Err("memory metadata must be an object".into());
        }

        if self.key.trim().is_empty() {
            return Err("memory key cannot be empty".to_string());
        }
        if self.value.trim().is_empty() {
            return Err("memory value cannot be empty".to_string());
        }
        if self.source.trim().is_empty() {
            return Err("memory source cannot be empty".to_string());
        }
        if self.updated_at < self.created_at {
            return Err("memory updated_at cannot precede created_at".to_string());
        }
        let embedding_fields = [
            self.embedding_model.is_some(),
            self.embedding_version.is_some(),
            self.embedding_dimension.is_some(),
        ];
        if embedding_fields.iter().any(|present| *present)
            && !embedding_fields.iter().all(|present| *present)
        {
            return Err(
                "memory embedding metadata must contain model, version and dimension together"
                    .to_string(),
            );
        }
        if self.embedding_dimension == Some(0) {
            return Err("memory embedding dimension must be greater than zero".to_string());
        }
        if self.deleted_at.is_some()
            != (self.deleted_by.is_some() && self.deletion_reason.is_some())
        {
            return Err(
                "memory tombstone requires deleted_at, deleted_by and deletion_reason together"
                    .to_string(),
            );
        }
        Ok(())
    }

    /// 是否必须为请求的管线重新生成嵌入。
    pub fn embedding_needs_rebuild(
        &self,
        model: &str,
        version: &str,
        dimension: u32,
        normalized: bool,
    ) -> bool {
        self.embedding_model.as_deref() != Some(model)
            || self.embedding_version.as_deref() != Some(version)
            || self.embedding_dimension != Some(dimension)
            || self.embedding_normalized != normalized
    }

    /// 设置过期时间。
    pub fn with_expiration(mut self, expires_at: i64) -> Self {
        self.expires_at = Some(expires_at);
        self
    }

    /// 检查记忆是否已过期。
    pub fn is_expired(&self) -> bool {
        if let Some(expires_at) = self.expires_at {
            Utc::now().timestamp() > expires_at
        } else {
            false
        }
    }

    /// 此记录是否必须从所有正常召回路径中排除。
    pub fn is_recallable(&self) -> bool {
        self.deleted_at.is_none()
            && !self.is_expired()
            && !matches!(
                self.metadata.get("status").and_then(|v| v.as_str()),
                Some("archived" | "deleted")
            )
    }

    /// 验证单个访问上下文的所有权、范围和生命周期边界。
    pub fn is_authorized_for(&self, access: &MemoryAccessContext) -> bool {
        if !self.is_recallable() {
            return false;
        }
        self.is_acl_authorized_for(access)
    }

    /// 在不应用生命周期过滤的情况下验证所有权和范围。
    /// 仅用于墓碑导出和删除传播。
    pub fn is_acl_authorized_for(&self, access: &MemoryAccessContext) -> bool {
        if access.system {
            return true;
        }
        if !self.workspace_id.is_empty()
            && self.workspace_id != access.workspace_id
            && !access.allow_cross_workspace
        {
            return false;
        }
        if self.scope == MemoryScope::Session
            && !access.allow_cross_session
            && access.session_id.as_deref() != Some(self.thread_id.as_str())
        {
            return false;
        }
        if self.scope == MemoryScope::User && self.owner_user_id.is_none() {
            return false;
        }
        if self.scope == MemoryScope::Agent && self.owner_agent_id.is_none() {
            return false;
        }
        if let Some(owner) = self.owner_user_id.as_deref()
            && access.user_id.as_deref() != Some(owner)
        {
            return false;
        }
        if let Some(owner) = self.owner_agent_id.as_deref()
            && access.agent_id.as_deref() != Some(owner)
        {
            return false;
        }
        true
    }
}

fn current_unix_timestamp() -> i64 {
    Utc::now().timestamp()
}

fn default_memory_source() -> String {
    "conversation".to_string()
}

/// 记忆操作的已认证主体和执行边界。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryAccessContext {
    pub user_id: Option<String>,
    pub agent_id: Option<String>,
    pub workspace_id: String,
    pub session_id: Option<String>,
    /// Allows session-scoped memories from other sessions in the same ACL domain.
    #[serde(default)]
    pub allow_cross_session: bool,
    #[serde(default)]
    pub allow_cross_workspace: bool,
    #[serde(default)]
    pub system: bool,
}

impl MemoryAccessContext {
    pub fn for_session(
        workspace_id: impl Into<String>,
        session_id: &SessionId,
        user_id: Option<String>,
        agent_id: Option<String>,
    ) -> Self {
        Self {
            user_id,
            agent_id,
            workspace_id: workspace_id.into(),
            session_id: Some(session_id.as_str().to_string()),
            allow_cross_session: false,
            allow_cross_workspace: false,
            system: false,
        }
    }

    pub fn system() -> Self {
        Self {
            user_id: None,
            agent_id: None,
            workspace_id: String::new(),
            session_id: None,
            allow_cross_session: true,
            allow_cross_workspace: true,
            system: true,
        }
    }
}

/// 用于显式记忆导入/导出的带版本可移植表示。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemoryExportBundle {
    pub schema_version: u32,
    pub source_workspace_id: String,
    pub exported_at: i64,
    pub entries: Vec<MemoryEntry>,
}

impl MemoryExportBundle {
    pub const SCHEMA_VERSION: u32 = 1;
}

/// 跨工作区边界导入记录的显式策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryImportPolicy {
    SameWorkspaceOnly,
    RemapToCurrentWorkspace,
    PreserveSourceWorkspace,
}

/// 记忆范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MemoryScope {
    /// 会话范围的记忆（会话结束时清除）。
    Session,
    /// 用户范围的记忆，由 `owner_user_id` 保护。
    User,
    /// 代理范围的记忆，由 `owner_agent_id` 保护。
    Agent,
    /// 工作区范围的记忆，由 `workspace_id` 保护。
    Workspace,
    /// 项目范围的记忆。
    #[default]
    Project,
    /// 全局记忆（在所有会话间共享）。
    Global,
}

impl MemoryScope {
    /// 以字符串获取范围。
    pub fn as_str(&self) -> &'static str {
        match self {
            MemoryScope::Session => "session",
            MemoryScope::User => "user",
            MemoryScope::Agent => "agent",
            MemoryScope::Workspace => "workspace",
            MemoryScope::Project => "project",
            MemoryScope::Global => "global",
        }
    }

    /// 从字符串解析范围。
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "session" => Some(MemoryScope::Session),
            "user" => Some(MemoryScope::User),
            "agent" => Some(MemoryScope::Agent),
            "workspace" => Some(MemoryScope::Workspace),
            "project" => Some(MemoryScope::Project),
            "global" => Some(MemoryScope::Global),
            _ => None,
        }
    }
}

/// 会话事件。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionEvent {
    /// 事件 ID（自动递增）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    /// 线程 ID。
    pub thread_id: SessionId,
    /// 事件种类。
    pub kind: EventKind,
    /// 事件内容（JSON）。
    pub content: serde_json::Value,
    /// 事件时间戳。
    pub timestamp: i64,
}

impl SessionEvent {
    /// 创建新的会话事件。
    pub fn new(thread_id: SessionId, kind: EventKind, content: serde_json::Value) -> Self {
        Self {
            id: None,
            thread_id,
            kind,
            content,
            timestamp: Utc::now().timestamp(),
        }
    }

    /// 创建消息事件。
    pub fn message(thread_id: SessionId, message: &str) -> Self {
        Self::new(
            thread_id,
            EventKind::Message,
            serde_json::json!({ "text": message }),
        )
    }

    /// 创建使用量事件。
    pub fn usage(thread_id: SessionId, input_tokens: u64, output_tokens: u64) -> Self {
        Self::new(
            thread_id,
            EventKind::Usage,
            serde_json::json!({
                "input_tokens": input_tokens,
                "output_tokens": output_tokens,
            }),
        )
    }

    /// 创建工具调用事件。
    pub fn tool_call(thread_id: SessionId, tool_name: &str, params: &serde_json::Value) -> Self {
        Self::new(
            thread_id,
            EventKind::ToolCall,
            serde_json::json!({
                "tool": tool_name,
                "params": params,
            }),
        )
    }

    /// 创建错误事件。
    pub fn error(thread_id: SessionId, error: &str) -> Self {
        Self::new(
            thread_id,
            EventKind::Error,
            serde_json::json!({ "error": error }),
        )
    }
}

/// 事件种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// 消息事件。
    Message,
    /// 使用量事件（令牌计数）。
    Usage,
    /// 工具调用事件。
    ToolCall,
    /// 错误事件。
    Error,
    /// 状态变更事件。
    StateChange,
    /// 压缩事件。
    Compact,
    /// 自定义事件。
    Custom,
}

impl EventKind {
    /// 以字符串获取种类。
    pub fn as_str(&self) -> &'static str {
        match self {
            EventKind::Message => "message",
            EventKind::Usage => "usage",
            EventKind::ToolCall => "tool_call",
            EventKind::Error => "error",
            EventKind::StateChange => "state_change",
            EventKind::Compact => "compact",
            EventKind::Custom => "custom",
        }
    }

    /// 从字符串解析种类。
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "message" => Some(EventKind::Message),
            "usage" => Some(EventKind::Usage),
            "tool_call" => Some(EventKind::ToolCall),
            "error" => Some(EventKind::Error),
            "state_change" => Some(EventKind::StateChange),
            "compact" => Some(EventKind::Compact),
            "custom" => Some(EventKind::Custom),
            _ => None,
        }
    }
}

/// 性能指标。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Metric {
    /// 指标 ID。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    /// 线程 ID。
    pub thread_id: Option<SessionId>,
    /// 指标类型。
    pub metric_type: String,
    /// 指标值。
    pub value: f64,
    /// 时间戳。
    pub timestamp: i64,
}

impl Metric {
    /// 创建新指标。
    pub fn new(metric_type: impl Into<String>, value: f64) -> Self {
        Self {
            id: None,
            thread_id: None,
            metric_type: metric_type.into(),
            value,
            timestamp: Utc::now().timestamp(),
        }
    }

    /// 与线程关联。
    pub fn with_thread(mut self, thread_id: SessionId) -> Self {
        self.thread_id = Some(thread_id);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_thread_metadata() {
        let id = SessionId::new("test-thread").unwrap();
        let meta = ThreadMetadata::new(id.clone(), PathBuf::from("/test"))
            .with_name("Test Thread")
            .with_model("claude-sonnet-4-6");

        assert_eq!(meta.id, id);
        assert_eq!(meta.name, Some("Test Thread".to_string()));
        assert_eq!(meta.model, Some("claude-sonnet-4-6".to_string()));
        assert_eq!(meta.status, ThreadStatus::Active);
    }

    #[test]
    fn test_goal() {
        let thread_id = SessionId::new("test-thread").unwrap();
        let goal = Goal::new("goal-1".to_string(), thread_id, "Test goal".to_string());

        assert_eq!(goal.status, GoalStatus::Pending);
        assert!(!goal.is_complete());
        assert!(!goal.is_failed());
    }

    #[test]
    fn test_memory_entry() {
        let thread_id = SessionId::new("test-thread").unwrap();
        let memory = MemoryEntry::new(
            thread_id.clone(),
            MemoryScope::Project,
            "key".to_string(),
            "value".to_string(),
        );

        assert_eq!(memory.key, "key");
        assert_eq!(memory.value, "value");
        assert!(!memory.is_expired());
    }

    #[test]
    fn memory_embedding_version_requires_a_rebuild_on_any_pipeline_change() {
        let thread_id = SessionId::new("embedding-thread").unwrap();
        let memory = MemoryEntry::new(
            thread_id,
            MemoryScope::Workspace,
            "key".to_string(),
            "value".to_string(),
        )
        .with_embedding("embed-v3", "2026-08", 1536, true);
        assert!(memory.validate().is_ok());
        assert!(!memory.embedding_needs_rebuild("embed-v3", "2026-08", 1536, true));
        assert!(memory.embedding_needs_rebuild("embed-v3", "2026-09", 1536, true));
        assert!(memory.embedding_needs_rebuild("embed-v3", "2026-08", 3072, true));

        let mut corrupt = memory;
        corrupt.embedding_dimension = None;
        assert!(corrupt.validate().is_err());
    }

    #[test]
    fn test_session_event() {
        let thread_id = SessionId::new("test-thread").unwrap();
        let event = SessionEvent::message(thread_id.clone(), "Hello");

        assert_eq!(event.kind, EventKind::Message);
        assert_eq!(event.thread_id, thread_id);
    }
}
