//! PoemAI 内存事件存储模块。
//!
//! 提供内存中的事件存储功能，用于持久化边界表达。
//!
//! 文件名称：storage.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::backend::CoreError;
use poem_i18n::t_with_params;
use poem_protocol::QueryEvent;

/// 内存事件存储结构体。
///
/// 第一阶段用该结构表达持久化边界，不写 transcript，也不修改旧用户数据。
#[derive(Debug, Clone, Default)]
pub struct InMemoryEventStore {
    /// 已记录事件列表。
    events: Vec<QueryEvent>,
    /// 存储容量上限。
    capacity: usize,
}

impl InMemoryEventStore {
    /// 创建内存事件存储。
    ///
    /// # 参数
    /// - `capacity`: 最多保存的事件数量
    ///
    /// # 返回值
    /// 成功返回Ok(InMemoryEventStore)，容量为零时返回Err(CoreError::Storage)
    ///
    /// # 功能说明
    /// 该函数不创建文件、不读取旧 session。
    pub fn new(capacity: usize) -> Result<Self, CoreError> {
        // 检查容量是否有效
        if capacity == 0 {
            return Err(CoreError::Storage {
                reason: t_with_params("storage.capacityMustBePositive", &[]),
            });
        }

        Ok(Self {
            events: Vec::new(),
            capacity,
        })
    }

    /// 记录查询事件。
    ///
    /// # 参数
    /// - `self`: 内存存储对象
    /// - `events`: 待记录的查询事件列表
    ///
    /// # 返回值
    /// 成功返回Ok(())，超过容量上限时返回Err(CoreError::Storage)
    ///
    /// # 功能说明
    /// 该函数只修改内存，不写磁盘。
    pub fn append(&mut self, events: &[QueryEvent]) -> Result<(), CoreError> {
        // 检查是否超过容量上限
        if self.events.len() + events.len() > self.capacity {
            return Err(CoreError::Storage {
                reason: t_with_params("storage.capacityInsufficient", &[]),
            });
        }

        // 添加事件到存储
        self.events.extend(events.iter().cloned());
        Ok(())
    }

    /// 返回已记录事件数量。
    ///
    /// # 返回值
    /// 返回已记录事件的数量
    ///
    /// # 功能说明
    /// 该函数不复制事件内容，也没有副作用。
    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// 判断内存存储是否为空。
    ///
    /// # 返回值
    /// 如果没有事件返回true，否则返回false
    ///
    /// # 功能说明
    /// 该函数没有副作用，也不会失败。
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::InMemoryEventStore;

    /// 校验零容量存储会被拒绝。
    ///
    /// 输入是零容量；返回值必须是存储错误。
    /// 测试不写磁盘。
    #[test]
    fn zero_capacity_is_rejected() {
        assert!(InMemoryEventStore::new(0).is_err());
    }
}
