/// 远程缓存条目。
///
/// 条目保存会话键和可展示摘要，不保存原始 secret。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteCacheEntry {
    /// 缓存键。
    pub key: String,
    /// 缓存值。
    pub value: String,
}

/// 远程内存缓存。
///
/// 缓存用于会话快照和 bridge 输出对照，不写磁盘。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteCache {
    /// 最大条目数。
    pub limit: usize,
    /// 当前条目。
    pub entries: Vec<RemoteCacheEntry>,
}

impl RemoteCache {
    /// 创建远程缓存。
    ///
    /// `limit` 是最大条目数；零值会被提升为一。
    pub fn new(limit: usize) -> Self {
        Self {
            limit: limit.max(1),
            entries: Vec::new(),
        }
    }

    /// 写入缓存条目。
    ///
    /// `key` 是缓存键；`value` 是缓存值。超出容量时移除最旧条目。
    pub fn put(&mut self, key: impl Into<String>, value: impl Into<String>) {
        let key = key.into();
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.key == key) {
            entry.value = value.into();
            return;
        }
        if self.entries.len() == self.limit {
            self.entries.remove(0);
        }
        self.entries.push(RemoteCacheEntry {
            key,
            value: value.into(),
        });
    }

    /// 读取缓存条目。
    ///
    /// `key` 是缓存键；返回值是匹配值。
    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|entry| entry.key == key)
            .map(|entry| entry.value.as_str())
    }
}
