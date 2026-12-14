//! PoemAI 文件事件存储模块。
//!
//! 本模块添加基于 JSONL 的文件事件存储，替代纯内存的 InMemoryEventStore。
//! 对齐 TS `eventStore.ts`。
//!
//! 文件名称：event_store.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::backend::CoreError;
use poem_i18n::t_with_params;
use poem_protocol::QueryEvent;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

/// 文件事件存储结构体。
///
/// 使用 JSONL 格式将查询事件持久化到磁盘。
#[derive(Debug)]
pub struct FileEventStore {
    /// 事件文件路径。
    file_path: PathBuf,
    /// 文件写入器。
    writer: File,
    /// 已写入事件计数。
    count: usize,
    /// 最大容量。
    capacity: usize,
}

impl FileEventStore {
    /// 创建文件事件存储。
    ///
    /// # 参数
    /// - `file_path`: JSONL 事件文件路径
    /// - `capacity`: 最大事件数
    ///
    /// # 返回值
    /// 成功返回Ok(FileEventStore)，失败返回Err(CoreError::Storage)
    ///
    /// # 功能说明
    /// 该函数创建父目录（如果不存在），并打开文件进行追加写入。
    pub fn create(file_path: impl Into<PathBuf>, capacity: usize) -> Result<Self, CoreError> {
        let file_path = file_path.into();

        // 检查容量是否有效
        if capacity == 0 {
            return Err(CoreError::Storage {
                reason: t_with_params("eventStore.capacityMustBePositive", &[]),
            });
        }

        // 创建父目录
        if let Some(parent) = file_path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| CoreError::Storage {
                reason: t_with_params(
                    "eventStore.createDirectoryFailed",
                    &[("error", &error.to_string())],
                ),
            })?;
        }

        // 打开文件进行追加写入
        let writer = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&file_path)
            .map_err(|error| CoreError::Storage {
                reason: t_with_params(
                    "eventStore.openFileFailed",
                    &[("error", &error.to_string())],
                ),
            })?;

        // 计算已有事件数
        let count = count_existing_lines(&file_path).unwrap_or(0);

        Ok(Self {
            file_path,
            writer,
            count,
            capacity,
        })
    }

    /// 记录查询事件。
    ///
    /// # 参数
    /// - `self`: 文件存储对象
    /// - `events`: 查询事件列表
    ///
    /// # 返回值
    /// 成功返回Ok(())，失败返回Err(CoreError::Storage)
    ///
    /// # 功能说明
    /// 事件以 JSONL 格式追加写入文件。由于 `QueryEvent` 不直接实现
    /// `Serialize`，事件以 Debug 文本形式写入，适合诊断和审计。
    pub fn append(&mut self, events: &[QueryEvent]) -> Result<(), CoreError> {
        // 检查是否超过容量上限
        if self.count + events.len() > self.capacity {
            return Err(CoreError::Storage {
                reason: t_with_params(
                    "eventStore.capacityExceeded",
                    &[
                        ("current", &self.count.to_string()),
                        ("new", &events.len().to_string()),
                        ("capacity", &self.capacity.to_string()),
                    ],
                ),
            });
        }

        for event in events {
            // 使用 Debug 格式写入事件（未来可升级为 JSON 序列化）
            writeln!(self.writer, "{:?}", event).map_err(|error| CoreError::Storage {
                reason: t_with_params(
                    "eventStore.writeFileFailed",
                    &[("error", &error.to_string())],
                ),
            })?;
        }

        self.count += events.len();
        Ok(())
    }

    /// 读取所有事件行。
    ///
    /// 该函数重新读入整个文件。由于事件以 Debug 格式存储，
    /// 返回原始文本行而非结构化事件。
    pub fn read_lines(&self) -> Result<Vec<String>, CoreError> {
        if !self.file_path.exists() {
            return Ok(Vec::new());
        }

        let file = std::fs::File::open(&self.file_path).map_err(|error| CoreError::Storage {
            reason: t_with_params(
                "eventStore.openFileFailed",
                &[("error", &error.to_string())],
            ),
        })?;
        let reader = BufReader::new(file);
        let mut lines = Vec::new();

        for line in reader.lines() {
            let line = line.map_err(|error| CoreError::Storage {
                reason: t_with_params(
                    "eventStore.readLineFailed",
                    &[("error", &error.to_string())],
                ),
            })?;
            if !line.trim().is_empty() {
                lines.push(line);
            }
        }

        Ok(lines)
    }

    /// 返回已记录事件数量。
    pub fn len(&self) -> usize {
        self.count
    }

    /// 判断存储是否为空。
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// 获取事件文件路径。
    pub fn file_path(&self) -> &Path {
        &self.file_path
    }
}

/// 计算 JSONL 文件中的有效行数。
fn count_existing_lines(file_path: &Path) -> Result<usize, CoreError> {
    if !file_path.exists() {
        return Ok(0);
    }

    let file = std::fs::File::open(file_path).map_err(|error| CoreError::Storage {
        reason: t_with_params(
            "eventStore.openFileFailed",
            &[("error", &error.to_string())],
        ),
    })?;
    let reader = BufReader::new(file);
    let count = reader
        .lines()
        .filter(|line| {
            line.as_ref()
                .map(|line| !line.trim().is_empty())
                .unwrap_or(true)
        })
        .count();

    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_protocol::QueryEvent;
    use tempfile::tempdir;

    fn make_event(text: &str) -> QueryEvent {
        QueryEvent::AssistantDelta {
            text: text.to_string(),
        }
    }

    #[test]
    fn file_event_store_creates_and_appends() {
        let temp = tempdir().unwrap();
        let file_path = temp.path().join("events.jsonl");

        let mut store = FileEventStore::create(&file_path, 100).unwrap();
        assert_eq!(store.len(), 0);
        assert!(store.is_empty());

        let events = vec![make_event("hello"), make_event("world")];
        store.append(&events).unwrap();

        assert_eq!(store.len(), 2);
        assert!(!store.is_empty());

        // 读取验证
        let lines = store.read_lines().unwrap();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("hello"));
        assert!(lines[1].contains("world"));
    }

    #[test]
    fn file_event_store_rejects_overflow() {
        let temp = tempdir().unwrap();
        let file_path = temp.path().join("events.jsonl");

        let mut store = FileEventStore::create(&file_path, 1).unwrap();
        let events = vec![make_event("a"), make_event("b")];

        assert!(store.append(&events).is_err());
    }

    #[test]
    fn file_event_store_reads_preexisting() {
        let temp = tempdir().unwrap();
        let file_path = temp.path().join("events.jsonl");

        // 预写事件
        let mut store = FileEventStore::create(&file_path, 100).unwrap();
        store.append(&[make_event("pre-existing")]).unwrap();
        drop(store);

        // 重新打开
        let store = FileEventStore::create(&file_path, 100).unwrap();
        assert_eq!(store.len(), 1);
    }
}
