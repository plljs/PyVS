//! PoemAI 数据库存储层。
//!
//! 本 crate 提供基于 SQLite 的线程、目标、记忆和会话事件存储，取代之前基于 JSONL 文件的存储。
//!
//! # 架构
//!
//! 存储层围绕三个主要 trait 组织：
//! - [`ThreadStore`]：线程（会话）元数据和事件
//! - [`GoalStore`]：目标跟踪与进度
//! - [`MemoryStore`]：代理记忆持久化
//!
//! # 功能
//!
//! - `sqlite-async`（默认）：使用 `sqlx` 的异步 SQLite
//! - `sqlite-async`：使用 `sqlx` 的异步 SQLite
//!
//! # 示例
//!
//! ```rust,ignore
//! use poem_db::{SqliteThreadStore, CreateThreadParams};
//!
//! let store = SqliteThreadStore::new("poemai.db")?;
//! let thread = store.create_thread(CreateThreadParams {
//!     working_dir: "/project",
//!     model: "claude-sonnet-4-6",
//! })?;
//! ```

pub mod error;
pub mod schema;
pub mod types;

#[cfg(feature = "sqlite-async")]
pub mod sqlite_async;

#[cfg(feature = "sqlite-async")]
pub mod memory_graph;

#[cfg(feature = "sqlite-async")]
pub mod memory_outbox;

pub mod memos_dream_hooks;
pub mod memos_dream_plan;
pub mod memos_dream_recovery;
pub mod memos_skill_publications;
#[cfg(feature = "sqlite-async")]
pub mod memos_task_status;

#[cfg(feature = "sqlite-async")]
pub mod memos_retention;

pub mod memos_cube_registration;
#[cfg(feature = "sqlite-async")]
pub mod memos_local_cubes;
#[cfg(feature = "sqlite-async")]
pub mod memos_users;

#[cfg(feature = "sqlite-async")]
pub mod memos_cube_store;

pub mod fallback;
pub mod migration;

// 重新导出主要类型
pub use error::{DatabaseError, DatabaseResult};
pub use types::*;

use async_trait::async_trait;
use poem_protocol::SessionId;
use std::path::PathBuf;

/// 线程（会话）存储 trait。
///
/// 提供线程元数据和事件存储的 CRUD 操作。
/// 替代之前基于 JSONL 的 `SessionStore`。
#[async_trait]
pub trait ThreadStore: Send + Sync {
    /// 创建新线程。
    async fn create_thread(&self, params: CreateThreadParams) -> DatabaseResult<ThreadMetadata>;

    /// 按 ID 读取线程元数据。
    async fn read_thread(&self, id: &SessionId) -> DatabaseResult<Option<ThreadMetadata>>;

    /// 更新线程元数据。
    async fn update_thread(&self, id: &SessionId, patch: ThreadMetadataPatch)
    -> DatabaseResult<()>;

    /// 分页列出线程。
    async fn list_threads(&self, params: ListThreadsParams) -> DatabaseResult<ThreadsPage>;

    /// 永久删除线程。
    async fn delete_thread(&self, id: &SessionId) -> DatabaseResult<()>;

    /// 归档线程（软删除）。
    async fn archive_thread(&self, id: &SessionId) -> DatabaseResult<()>;

    /// 向线程追加事件。
    async fn append_events(
        &self,
        thread_id: &SessionId,
        events: &[SessionEvent],
    ) -> DatabaseResult<()>;

    /// 分页读取线程事件。
    async fn read_events(
        &self,
        thread_id: &SessionId,
        params: ListEventsParams,
    ) -> DatabaseResult<Vec<SessionEvent>>;

    /// 统计线程中的事件数。
    async fn count_events(&self, thread_id: &SessionId) -> DatabaseResult<u64>;
}

/// 目标存储 trait。
///
/// 提供目标跟踪的 CRUD 操作。
/// 由 Goal 工具用于跟踪进度和子目标。
#[async_trait]
pub trait GoalStore: Send + Sync {
    /// 创建新目标。
    async fn create_goal(&self, params: CreateGoalParams) -> DatabaseResult<Goal>;

    /// 按 ID 读取目标。
    async fn read_goal(&self, id: &GoalId) -> DatabaseResult<Option<Goal>>;

    /// 更新目标进度或状态。
    async fn update_goal(&self, id: &GoalId, patch: GoalPatch) -> DatabaseResult<()>;

    /// 列出线程的目标。
    async fn list_goals(&self, thread_id: &SessionId) -> DatabaseResult<Vec<Goal>>;

    /// 删除目标。
    async fn delete_goal(&self, id: &GoalId) -> DatabaseResult<()>;

    /// 获取线程的活动目标。
    async fn get_active_goal(&self, thread_id: &SessionId) -> DatabaseResult<Option<Goal>>;
}

/// 记忆存储 trait。
///
/// 提供代理记忆的 CRUD 操作。记忆可按会话、项目或全局范围限定。
#[async_trait]
pub trait MemoryStore: Send + Sync {
    /// 保存记忆条目。
    async fn save_memory(&self, memory: MemoryEntry) -> DatabaseResult<()>;

    /// 按键读取记忆。
    async fn read_memory(
        &self,
        thread_id: &SessionId,
        key: &str,
    ) -> DatabaseResult<Option<MemoryEntry>>;

    /// 列出线程的所有记忆。
    async fn list_memories(&self, thread_id: &SessionId) -> DatabaseResult<Vec<MemoryEntry>>;

    /// 按键删除记忆。
    async fn delete_memory(&self, thread_id: &SessionId, key: &str) -> DatabaseResult<()>;

    /// 按范围列出记忆。
    async fn list_memories_by_scope(&self, scope: MemoryScope) -> DatabaseResult<Vec<MemoryEntry>>;

    /// 清除已过期的记忆。
    async fn clear_expired(&self) -> DatabaseResult<u64>;

    /// 在执行工作区/用户/代理/会话 ACL 后读取一条活动记录。
    async fn read_memory_authorized(
        &self,
        access: &MemoryAccessContext,
        thread_id: &SessionId,
        key: &str,
    ) -> DatabaseResult<Option<MemoryEntry>>;

    /// 列出指定主体可见的活动记录。
    async fn list_memories_authorized(
        &self,
        access: &MemoryAccessContext,
    ) -> DatabaseResult<Vec<MemoryEntry>>;

    /// 软删除一条记录，同时保留操作者、时间和原因元数据。
    async fn tombstone_memory(
        &self,
        access: &MemoryAccessContext,
        thread_id: &SessionId,
        key: &str,
        reason: &str,
    ) -> DatabaseResult<bool>;

    /// 导出已授权记录，包括删除传播所需的墓碑记录。
    async fn export_memories(
        &self,
        access: &MemoryAccessContext,
    ) -> DatabaseResult<MemoryExportBundle>;

    /// 根据显式跨工作区策略导入经过验证的包。
    async fn import_memories(
        &self,
        access: &MemoryAccessContext,
        bundle: MemoryExportBundle,
        policy: MemoryImportPolicy,
    ) -> DatabaseResult<u64>;
}

/// 创建新线程的参数。
#[derive(Debug, Clone)]
pub struct CreateThreadParams {
    /// 线程的工作目录。
    pub working_dir: PathBuf,
    /// 线程使用的模型。
    pub model: Option<String>,
    /// 线程名称（可选）。
    pub name: Option<String>,
    /// 父线程 ID（用于 fork 关系）。
    pub parent_thread_id: Option<SessionId>,
}

/// 更新线程元数据的补丁。
#[derive(Debug, Clone, Default)]
pub struct ThreadMetadataPatch {
    /// 更新线程名称。
    pub name: Option<String>,
    /// 更新工作目录。
    pub working_dir: Option<PathBuf>,
    /// 更新模型。
    pub model: Option<String>,
    /// 更新状态。
    pub status: Option<ThreadStatus>,
    /// 更新消息计数。
    pub message_count: Option<u64>,
    /// 更新目标 ID。
    pub goal_id: Option<GoalId>,
    /// 将消息计数增加此数量。
    pub increment_message_count: Option<u64>,
}

/// 列出线程的参数。
#[derive(Debug, Clone, Default)]
pub struct ListThreadsParams {
    /// 按状态筛选。
    pub status: Option<ThreadStatus>,
    /// 按工作目录筛选。
    pub working_dir: Option<PathBuf>,
    /// 最大结果数。
    pub limit: Option<u64>,
    /// 分页偏移量。
    pub offset: Option<u64>,
    /// 排序顺序。
    pub sort: Option<SortOrder>,
}

/// 列表的排序顺序。
#[derive(Debug, Clone, Copy, Default)]
pub enum SortOrder {
    /// 按创建时间升序排序（最旧在前）。
    #[default]
    CreatedAsc,
    /// 按创建时间降序排序（最新在前）。
    CreatedDesc,
    /// 按更新时间升序排序。
    UpdatedAsc,
    /// 按更新时间降序排序。
    UpdatedDesc,
}

/// 带分页信息的线程页面。
#[derive(Debug, Clone)]
pub struct ThreadsPage {
    /// 线程元数据条目。
    pub threads: Vec<ThreadMetadata>,
    /// 分页前的总数。
    pub total: u64,
    /// 是否还有更多结果。
    pub has_more: bool,
}

/// 创建新目标的参数。
#[derive(Debug, Clone)]
pub struct CreateGoalParams {
    /// 此目标所属的线程 ID。
    pub thread_id: SessionId,
    /// 目标描述。
    pub description: String,
    /// 父目标 ID（用于子目标）。
    pub parent_goal_id: Option<GoalId>,
}

/// 更新目标的补丁。
#[derive(Debug, Clone, Default)]
pub struct GoalPatch {
    /// 更新状态。
    pub status: Option<GoalStatus>,
    /// 更新进度（0.0 - 1.0）。
    pub progress: Option<f64>,
    /// 更新描述。
    pub description: Option<String>,
    /// 将进度增加此数量。
    pub increment_progress: Option<f64>,
}

/// 列出事件的参数。
#[derive(Debug, Clone, Default)]
pub struct ListEventsParams {
    /// 按事件类型筛选。
    pub kind: Option<EventKind>,
    /// 最大结果数。
    pub limit: Option<u64>,
    /// 分页偏移量。
    pub offset: Option<u64>,
    /// 排序顺序。
    pub sort: Option<SortOrder>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_thread_params() {
        let params = CreateThreadParams {
            working_dir: PathBuf::from("/test"),
            model: Some("claude-sonnet-4-6".to_string()),
            name: None,
            parent_thread_id: None,
        };
        assert_eq!(params.working_dir, PathBuf::from("/test"));
    }
}
