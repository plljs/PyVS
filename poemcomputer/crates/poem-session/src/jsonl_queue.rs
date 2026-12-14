//! PoemAI 会话管理模块。
//!
//! 提供会话存储、状态持久化和会话生命周期管理。
//!
//! 文件名称：jsonl_queue.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::SessionError;
use crate::atomic_write::append_jsonl_content;
use poem_i18n::t_with_params;
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

const DEFAULT_MAX_CHUNK_BYTES: usize = 100 * 1024 * 1024;

/// TS `sessionStorage.ts` 风格的按文件 JSONL 写入队列。
///
/// 条目在内存中排队，仅在调用 `flush` 时写入。
/// 队列保留文件插入顺序及每个文件内的条目顺序，
/// 与 TS `Map<string, Entry[]>` 清空时可观察到的顺序一致。
#[derive(Debug, Clone)]
pub struct JsonlWriteQueue {
    queues: HashMap<PathBuf, VecDeque<String>>,
    file_order: Vec<PathBuf>,
    max_chunk_bytes: usize,
}

impl Default for JsonlWriteQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl JsonlWriteQueue {
    /// 使用 TS 块大小限制创建空队列。
    pub fn new() -> Self {
        Self {
            queues: HashMap::new(),
            file_order: Vec::new(),
            max_chunk_bytes: DEFAULT_MAX_CHUNK_BYTES,
        }
    }

    /// 使用较小的块大小限制创建空队列，用于聚焦测试。
    #[cfg(test)]
    fn with_max_chunk_bytes(max_chunk_bytes: usize) -> Self {
        Self {
            max_chunk_bytes,
            ..Self::new()
        }
    }

    /// 将一行预序列化的 JSONL 内容加入队列（不含尾部换行符）。
    pub fn enqueue_line(
        &mut self,
        path: impl AsRef<Path>,
        line: impl Into<String>,
    ) -> Result<(), SessionError> {
        let path = path.as_ref();
        if path.parent().is_none() {
            return Err(SessionError::InvalidInput {
                reason: t_with_params("session.jsonlPathMissingParentDir", &[]),
            });
        }
        let path = path.to_path_buf();
        if !self.queues.contains_key(&path) {
            self.file_order.push(path.clone());
            self.queues.insert(path.clone(), VecDeque::new());
        }
        if let Some(queue) = self.queues.get_mut(&path) {
            queue.push_back(line.into());
        }
        Ok(())
    }

    /// 序列化一个 JSONL 值并加入队列。
    pub fn enqueue_value<T: Serialize>(
        &mut self,
        path: impl AsRef<Path>,
        value: &T,
    ) -> Result<(), SessionError> {
        let line = serde_json::to_string(value).map_err(|error| SessionError::InvalidInput {
            reason: t_with_params(
                "session.serializeJsonlLineFailed",
                &[("error", &error.to_string())],
            ),
        })?;
        self.enqueue_line(path, line)
    }

    /// 所有文件中已排队的条目总数。
    pub fn pending_len(&self) -> usize {
        self.queues.values().map(VecDeque::len).sum()
    }

    /// 是否没有已排队的条目。
    pub fn is_empty(&self) -> bool {
        self.pending_len() == 0
    }

    /// 使用追加式 JSONL 写入将所有已排队的条目刷新到磁盘。
    pub fn flush(&mut self) -> Result<(), SessionError> {
        let file_order = self.file_order.clone();
        for path in file_order {
            let Some(queue) = self.queues.get_mut(&path) else {
                continue;
            };
            while !queue.is_empty() {
                let mut content = String::new();
                let mut committed_entries = 0usize;
                for line in queue.iter() {
                    let line_len = line.len() + 1;
                    if !content.is_empty() && content.len() + line_len >= self.max_chunk_bytes {
                        break;
                    }
                    content.push_str(line);
                    content.push('\n');
                    committed_entries = committed_entries.saturating_add(1);
                    if content.len() >= self.max_chunk_bytes {
                        break;
                    }
                }
                if !content.is_empty() {
                    append_jsonl_content(&path, content.as_bytes(), false)?;
                    for _ in 0..committed_entries {
                        queue.pop_front();
                    }
                }
            }
        }
        self.queues.retain(|_, queue| !queue.is_empty());
        self.file_order
            .retain(|path| self.queues.contains_key(path));
        Ok(())
    }

    /// 取出某文件已排队的全部行（按序），由调用方负责写入。
    /// 写入失败时应调用 `restore_front` 把这些行放回队首。
    pub(crate) fn take_pending(&mut self, path: &Path) -> Vec<String> {
        let Some(queue) = self.queues.remove(path) else {
            return Vec::new();
        };
        self.file_order.retain(|p| p != path);
        queue.into_iter().collect()
    }

    /// 把 `take_pending` 取出的行按原顺序放回队首。
    pub(crate) fn restore_front(&mut self, path: &Path, lines: Vec<String>) {
        if lines.is_empty() {
            return;
        }
        if !self.queues.contains_key(path) {
            self.file_order.push(path.to_path_buf());
            self.queues.insert(path.to_path_buf(), VecDeque::new());
        }
        if let Some(queue) = self.queues.get_mut(path) {
            for line in lines.into_iter().rev() {
                queue.push_front(line);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_root(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("{name}-{nonce}"))
    }

    #[test]
    fn jsonl_write_queue_is_lazy_until_flush() {
        let root = test_root("poem-jsonl-queue-lazy");
        let path = root.join("session.jsonl");
        let mut queue = JsonlWriteQueue::new();

        queue
            .enqueue_value(&path, &serde_json::json!({"type":"user","text":"one"}))
            .unwrap();

        assert!(!path.exists());
        assert_eq!(queue.pending_len(), 1);
        queue.flush().unwrap();
        let content = fs::read_to_string(&path).unwrap();
        assert!(content.ends_with('\n'));
        assert_eq!(content.lines().count(), 1);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&content).unwrap(),
            serde_json::json!({"type": "user", "text": "one"})
        );
        assert!(queue.is_empty());
    }

    #[test]
    fn jsonl_write_queue_preserves_per_file_order() {
        let root = test_root("poem-jsonl-queue-order");
        let first = root.join("first.jsonl");
        let second = root.join("nested").join("second.jsonl");
        let mut queue = JsonlWriteQueue::new();

        queue.enqueue_line(&first, r#"{"n":1}"#).unwrap();
        queue.enqueue_line(&second, r#"{"n":"a"}"#).unwrap();
        queue.enqueue_line(&first, r#"{"n":2}"#).unwrap();
        queue.enqueue_line(&second, r#"{"n":"b"}"#).unwrap();
        queue.flush().unwrap();

        assert_eq!(
            fs::read_to_string(&first).unwrap(),
            "{\"n\":1}\n{\"n\":2}\n"
        );
        assert_eq!(
            fs::read_to_string(&second).unwrap(),
            "{\"n\":\"a\"}\n{\"n\":\"b\"}\n"
        );
    }

    #[test]
    fn jsonl_write_queue_flushes_chunks_and_keeps_entries() {
        let root = test_root("poem-jsonl-queue-chunk");
        let path = root.join("session.jsonl");
        let mut queue = JsonlWriteQueue::with_max_chunk_bytes(12);

        queue.enqueue_line(&path, r#"{"a":1}"#).unwrap();
        queue.enqueue_line(&path, r#"{"b":2}"#).unwrap();
        queue.enqueue_line(&path, r#"{"c":3}"#).unwrap();
        queue.flush().unwrap();

        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\"a\":1}\n{\"b\":2}\n{\"c\":3}\n"
        );
    }
}
