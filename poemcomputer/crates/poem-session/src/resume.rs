//! PoemAI 会话管理模块。
//!
//! 提供会话存储、状态持久化和会话生命周期管理。
//!
//! 文件名称：resume.rs
//! 作者：JensenLi
//! 时间：2026/6

use poem_protocol::SessionId;
use std::path::PathBuf;

/// 恢复指针。
///
/// 指针描述一个可恢复会话及其 transcript 路径。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumePointer {
    /// 会话 ID。
    pub session_id: SessionId,
    /// Transcript 文件路径。
    pub transcript_path: PathBuf,
}

/// 恢复索引。
///
/// 索引用内存列表保存最近会话，后续可由存储层持久化。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ResumeIndex {
    /// 可恢复会话。
    pub sessions: Vec<ResumePointer>,
}

impl ResumeIndex {
    /// 记录可恢复会话。
    ///
    /// `pointer` 是恢复指针；函数会替换同 ID 的旧记录。
    pub fn remember(&mut self, pointer: ResumePointer) {
        self.sessions
            .retain(|item| item.session_id != pointer.session_id);
        self.sessions.push(pointer);
    }

    /// 查找可恢复会话。
    ///
    /// `session_id` 是会话 ID；返回值是匹配指针。
    pub fn find(&self, session_id: &SessionId) -> Option<&ResumePointer> {
        self.sessions
            .iter()
            .find(|item| &item.session_id == session_id)
    }
}
