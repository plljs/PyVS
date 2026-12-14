use crate::{
    Task, TaskError, TaskId, TaskKind, TaskManager, TaskManagerSnapshot, TaskOutput, TaskPriority,
    TaskProgress, TaskStatus, TaskTag,
};
use poem_i18n::t_with_params;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

const HIGH_WATER_MARK_FILE: &str = ".highwatermark";

static ATOMIC_WRITE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 原子写入字节内容：先写同目录临时文件并 `sync_all`，再 `rename` 覆盖目标。
///
/// 崩溃时目标文件要么是旧内容要么是新内容，不会被截断。失败时尽力删除临时文件。
/// Windows 上 `std::fs::rename` 会替换已存在的目标文件。
fn atomic_write_bytes(path: impl AsRef<Path>, content: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::Ordering;
    let path = path.as_ref();
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let counter = ATOMIC_WRITE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp_path = path.with_file_name(format!(
        ".{file_name}.{}.{nonce}.{counter}.tmp",
        std::process::id()
    ));
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        file.write_all(content)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp_path, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

/// 兼容 TS 的文件后端任务存储。
///
/// 旧版 TypeScript 实现在 `<config-home>/tasks/<taskListId>/<id>.json` 下
/// 每个任务存储一个 JSON 文件，外加一个 `.highwatermark` 文件防止删除或重置后
/// ID 重用。本存储镜像该持久化边界，使 Rust 工具可与现有任务列表互操作，
/// 而不仅依赖 Rust 专有的快照格式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileTaskStore {
    config_home: PathBuf,
}

/// 兼容 TS 的远程代理会话 sidecar 存储。
///
/// 旧版 TypeScript 在 `<project-dir>/<session-id>/remote-agents/remote-agent-<taskId>.meta.json`
/// 下每个远程代理存储一个 JSON 文件。sidecar 仅存储身份信息；
/// 活跃状态在会话恢复时从 CCR 获取。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteAgentMetadataStore {
    project_dir: PathBuf,
    session_id: String,
}

impl RemoteAgentMetadataStore {
    pub fn new(project_dir: impl Into<PathBuf>, session_id: impl Into<String>) -> Self {
        Self {
            project_dir: project_dir.into(),
            session_id: session_id.into(),
        }
    }

    pub fn remote_agents_dir(&self) -> PathBuf {
        self.project_dir
            .join(sanitize_path_component(&self.session_id))
            .join("remote-agents")
    }

    pub fn metadata_path(&self, task_id: &TaskId) -> PathBuf {
        self.remote_agents_dir().join(format!(
            "remote-agent-{}.meta.json",
            sanitize_path_component(task_id.as_str())
        ))
    }

    pub fn write(&self, metadata: &RemoteAgentMetadata) -> Result<(), TaskError> {
        fs::create_dir_all(self.remote_agents_dir()).map_err(|error| TaskError::Storage {
            reason: t_with_params(
                "task.storage.createRemoteAgentMetadataDirFailed",
                &[("error", &error.to_string())],
            ),
        })?;
        let path = self.metadata_path(&metadata.task_id);
        let task_id_str = metadata.task_id.as_str();
        let json = serde_json::to_string(metadata).map_err(|error| TaskError::Storage {
            reason: t_with_params(
                "task.storage.serializeRemoteAgentMetadataFailed",
                &[("taskId", task_id_str), ("error", &error.to_string())],
            ),
        })?;
        atomic_write_bytes(&path, json.as_bytes()).map_err(|error| TaskError::Storage {
            reason: t_with_params(
                "task.storage.writeRemoteAgentMetadataFailed",
                &[
                    ("path", &path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            ),
        })
    }

    pub fn read(&self, task_id: &TaskId) -> Result<Option<RemoteAgentMetadata>, TaskError> {
        let path = self.metadata_path(task_id);
        let raw = match fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(TaskError::Storage {
                    reason: t_with_params(
                        "task.storage.readRemoteAgentMetadataFailed",
                        &[
                            ("path", &path.display().to_string()),
                            ("error", &error.to_string()),
                        ],
                    ),
                });
            }
        };
        serde_json::from_str(&raw)
            .map(Some)
            .map_err(|error| TaskError::Storage {
                reason: t_with_params(
                    "task.storage.parseRemoteAgentMetadataFailed",
                    &[
                        ("path", &path.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            })
    }

    pub fn delete(&self, task_id: &TaskId) -> Result<(), TaskError> {
        let path = self.metadata_path(task_id);
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(TaskError::Storage {
                reason: t_with_params(
                    "task.storage.deleteRemoteAgentMetadataFailed",
                    &[
                        ("path", &path.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            }),
        }
    }

    /// 列出所有可读的元数据文件，跳过损坏文件（如 TS 恢复时）。
    pub fn list(&self) -> Result<Vec<RemoteAgentMetadata>, TaskError> {
        let dir = self.remote_agents_dir();
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => {
                return Err(TaskError::Storage {
                    reason: t_with_params(
                        "task.storage.readRemoteAgentMetadataDirFailed",
                        &[
                            ("path", &dir.display().to_string()),
                            ("error", &error.to_string()),
                        ],
                    ),
                });
            }
        };
        let mut metadata = Vec::new();
        for entry in entries {
            let Ok(entry) = entry else {
                continue;
            };
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if !name.ends_with(".meta.json") {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            if let Ok(item) = serde_json::from_str::<RemoteAgentMetadata>(&raw) {
                metadata.push(item);
            }
        }
        Ok(metadata)
    }
}

/// 兼容 TS 的远程代理元数据 sidecar payload。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteAgentMetadata {
    #[serde(rename = "taskId")]
    pub task_id: TaskId,
    #[serde(rename = "remoteTaskType")]
    pub remote_task_type: String,
    #[serde(rename = "sessionId")]
    pub session_id: String,
    pub title: String,
    pub command: String,
    #[serde(rename = "spawnedAt")]
    pub spawned_at_ms: u64,
    #[serde(rename = "toolUseId", skip_serializing_if = "Option::is_none")]
    pub tool_use_id: Option<String>,
    #[serde(rename = "isLongRunning", skip_serializing_if = "Option::is_none")]
    pub is_long_running: Option<bool>,
    #[serde(rename = "isUltraplan", skip_serializing_if = "Option::is_none")]
    pub is_ultraplan: Option<bool>,
    #[serde(rename = "isRemoteReview", skip_serializing_if = "Option::is_none")]
    pub is_remote_review: Option<bool>,
    #[serde(rename = "remoteTaskMetadata", skip_serializing_if = "Option::is_none")]
    pub remote_task_metadata: Option<Value>,
}

/// 兼容 TS 的任务输出文件磁盘输出初始化器。
///
/// 调用方提供已解析的输出目录。旧版 TS 将其解析为
/// `getProjectTempDir()/sessionId/tasks`，并以排他创建语义创建 `<taskId>.output`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskOutputDiskStore {
    output_dir: PathBuf,
}

impl TaskOutputDiskStore {
    pub fn new(output_dir: impl Into<PathBuf>) -> Self {
        Self {
            output_dir: output_dir.into(),
        }
    }

    pub fn output_dir(&self) -> &Path {
        &self.output_dir
    }

    pub fn output_path(&self, task_id: &TaskId) -> PathBuf {
        self.output_dir.join(format!(
            "{}.output",
            sanitize_path_component(task_id.as_str())
        ))
    }

    pub fn init_task_output(&self, task_id: &TaskId) -> Result<PathBuf, TaskError> {
        fs::create_dir_all(&self.output_dir).map_err(|error| TaskError::Storage {
            reason: t_with_params(
                "task.storage.createTaskOutputDirFailed",
                &[
                    ("path", &self.output_dir.display().to_string()),
                    ("error", &error.to_string()),
                ],
            ),
        })?;
        let path = self.output_path(task_id);
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .and_then(|file| file.sync_all())
            .map_err(|error| TaskError::Storage {
                reason: t_with_params(
                    "task.storage.initTaskOutputFailed",
                    &[
                        ("path", &path.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            })?;
        Ok(path)
    }

    pub fn append_task_output(
        &self,
        task_id: &TaskId,
        content: &str,
    ) -> Result<PathBuf, TaskError> {
        fs::create_dir_all(&self.output_dir).map_err(|error| TaskError::Storage {
            reason: t_with_params(
                "task.storage.createTaskOutputDirFailed",
                &[
                    ("path", &self.output_dir.display().to_string()),
                    ("error", &error.to_string()),
                ],
            ),
        })?;
        let path = self.output_path(task_id);
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|error| TaskError::Storage {
                reason: t_with_params(
                    "task.storage.openTaskOutputFailed",
                    &[
                        ("path", &path.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            })?;
        use std::io::Write as _;
        file.write_all(content.as_bytes())
            .and_then(|_| file.flush())
            .map_err(|error| TaskError::Storage {
                reason: t_with_params(
                    "task.storage.appendTaskOutputFailed",
                    &[
                        ("path", &path.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            })?;
        Ok(path)
    }
}

impl FileTaskStore {
    pub fn new(config_home: impl Into<PathBuf>) -> Self {
        Self {
            config_home: config_home.into(),
        }
    }

    pub fn tasks_dir(&self, task_list_id: &str) -> PathBuf {
        self.config_home
            .join("tasks")
            .join(sanitize_path_component(task_list_id))
    }

    pub fn task_path(&self, task_list_id: &str, task_id: &TaskId) -> PathBuf {
        self.tasks_dir(task_list_id).join(format!(
            "{}.json",
            sanitize_path_component(task_id.as_str())
        ))
    }

    pub fn high_water_mark_path(&self, task_list_id: &str) -> PathBuf {
        self.tasks_dir(task_list_id).join(HIGH_WATER_MARK_FILE)
    }

    pub fn ensure_tasks_dir(&self, task_list_id: &str) -> Result<(), TaskError> {
        fs::create_dir_all(self.tasks_dir(task_list_id)).map_err(|error| TaskError::Storage {
            reason: t_with_params(
                "task.storage.createTaskDirFailed",
                &[("error", &error.to_string())],
            ),
        })
    }

    pub fn read_high_water_mark(&self, task_list_id: &str) -> u64 {
        let path = self.high_water_mark_path(task_list_id);
        fs::read_to_string(path)
            .ok()
            .and_then(|content| content.trim().parse::<u64>().ok())
            .unwrap_or(0)
    }

    pub fn write_high_water_mark(&self, task_list_id: &str, value: u64) -> Result<(), TaskError> {
        self.ensure_tasks_dir(task_list_id)?;
        atomic_write_bytes(
            self.high_water_mark_path(task_list_id),
            value.to_string().as_bytes(),
        )
        .map_err(|error| TaskError::Storage {
            reason: t_with_params(
                "task.storage.writeHighWaterMarkFailed",
                &[("error", &error.to_string())],
            ),
        })
    }

    pub fn next_task_id(&self, task_list_id: &str) -> Result<TaskId, TaskError> {
        let highest = self
            .find_highest_task_id_from_files(task_list_id)?
            .max(self.read_high_water_mark(task_list_id));
        TaskId::new((highest + 1).to_string())
    }

    pub fn create_task(
        &self,
        task_list_id: &str,
        mut record: TaskFileRecord,
    ) -> Result<TaskId, TaskError> {
        self.ensure_tasks_dir(task_list_id)?;
        let id = self.next_task_id(task_list_id)?;
        record.id = id.clone();
        self.write_task(task_list_id, &record)?;
        Ok(id)
    }

    pub fn write_task(&self, task_list_id: &str, record: &TaskFileRecord) -> Result<(), TaskError> {
        self.ensure_tasks_dir(task_list_id)?;
        let path = self.task_path(task_list_id, &record.id);
        let task_id_str = record.id.as_str();
        let json = serde_json::to_string_pretty(record).map_err(|error| TaskError::Storage {
            reason: t_with_params(
                "task.storage.serializeTaskFailed",
                &[("taskId", task_id_str), ("error", &error.to_string())],
            ),
        })?;
        atomic_write_bytes(&path, json.as_bytes()).map_err(|error| TaskError::Storage {
            reason: t_with_params(
                "task.storage.writeTaskFailed",
                &[
                    ("path", &path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            ),
        })
    }

    pub fn get_task(
        &self,
        task_list_id: &str,
        task_id: &TaskId,
        user_type: Option<&str>,
    ) -> Result<Option<TaskFileRecord>, TaskError> {
        let path = self.task_path(task_list_id, task_id);
        let content = match fs::read_to_string(&path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(TaskError::Storage {
                    reason: t_with_params(
                        "task.storage.readTaskFailed",
                        &[
                            ("path", &path.display().to_string()),
                            ("error", &error.to_string()),
                        ],
                    ),
                });
            }
        };
        let mut value =
            serde_json::from_str::<Value>(&content).map_err(|error| TaskError::Storage {
                reason: t_with_params(
                    "task.storage.parseTaskFailed",
                    &[
                        ("path", &path.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            })?;
        if user_type == Some("ant") {
            migrate_ant_status_value(&mut value);
        }
        serde_json::from_value::<TaskFileRecord>(value)
            .map(Some)
            .map_err(|error| TaskError::Storage {
                reason: t_with_params(
                    "task.storage.taskSchemaMismatch",
                    &[
                        ("path", &path.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            })
    }

    pub fn list_tasks(
        &self,
        task_list_id: &str,
        user_type: Option<&str>,
    ) -> Result<Vec<TaskFileRecord>, TaskError> {
        let dir = self.tasks_dir(task_list_id);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => {
                return Err(TaskError::Storage {
                    reason: t_with_params(
                        "task.storage.readTaskDirFailed",
                        &[
                            ("path", &dir.display().to_string()),
                            ("error", &error.to_string()),
                        ],
                    ),
                });
            }
        };

        let mut ids = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| TaskError::Storage {
                reason: t_with_params(
                    "task.storage.readTaskDirEntryFailed",
                    &[("error", &error.to_string())],
                ),
            })?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if !name.ends_with(".json") || name.starts_with('.') {
                continue;
            }
            let raw_id = &name[..name.len() - ".json".len()];
            if let Ok(id) = TaskId::new(raw_id) {
                ids.push(id);
            }
        }
        ids.sort();

        let mut tasks = Vec::new();
        for id in ids {
            if let Some(task) = self.get_task(task_list_id, &id, user_type)? {
                tasks.push(task);
            }
        }
        Ok(tasks)
    }

    pub fn update_task(
        &self,
        task_list_id: &str,
        task_id: &TaskId,
        updates: TaskFileUpdate,
    ) -> Result<Option<TaskFileRecord>, TaskError> {
        let Some(mut task) = self.get_task(task_list_id, task_id, None)? else {
            return Ok(None);
        };
        updates.apply(&mut task);
        self.write_task(task_list_id, &task)?;
        Ok(Some(task))
    }

    pub fn delete_task(&self, task_list_id: &str, task_id: &TaskId) -> Result<bool, TaskError> {
        let path = self.task_path(task_list_id, task_id);
        if let Ok(value) = task_id.as_str().parse::<u64>() {
            let current = self.read_high_water_mark(task_list_id);
            if value > current {
                self.write_high_water_mark(task_list_id, value)?;
            }
        }

        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => {
                return Err(TaskError::Storage {
                    reason: t_with_params(
                        "task.storage.deleteTaskFailed",
                        &[
                            ("path", &path.display().to_string()),
                            ("error", &error.to_string()),
                        ],
                    ),
                });
            }
        }

        let tasks = self.list_tasks(task_list_id, None)?;
        for mut task in tasks {
            let old_blocks = task.blocks.len();
            let old_blocked_by = task.blocked_by.len();
            task.blocks.retain(|id| id != task_id);
            task.blocked_by.retain(|id| id != task_id);
            if task.blocks.len() != old_blocks || task.blocked_by.len() != old_blocked_by {
                self.write_task(task_list_id, &task)?;
            }
        }
        Ok(true)
    }

    pub fn reset_task_list(&self, task_list_id: &str) -> Result<(), TaskError> {
        self.ensure_tasks_dir(task_list_id)?;
        let highest = self.find_highest_task_id_from_files(task_list_id)?;
        let existing = self.read_high_water_mark(task_list_id);
        if highest > existing {
            self.write_high_water_mark(task_list_id, highest)?;
        }

        for task in self.list_tasks(task_list_id, None)? {
            let path = self.task_path(task_list_id, &task.id);
            let _ = fs::remove_file(path);
        }
        Ok(())
    }

    pub fn block_task(
        &self,
        task_list_id: &str,
        from_task_id: &TaskId,
        to_task_id: &TaskId,
    ) -> Result<bool, TaskError> {
        let Some(mut from_task) = self.get_task(task_list_id, from_task_id, None)? else {
            return Ok(false);
        };
        let Some(mut to_task) = self.get_task(task_list_id, to_task_id, None)? else {
            return Ok(false);
        };

        let mut changed = false;
        if !from_task.blocks.contains(to_task_id) {
            from_task.blocks.push(to_task_id.clone());
            self.write_task(task_list_id, &from_task)?;
            changed = true;
        }
        if !to_task.blocked_by.contains(from_task_id) {
            to_task.blocked_by.push(from_task_id.clone());
            self.write_task(task_list_id, &to_task)?;
            changed = true;
        }
        Ok(changed)
    }

    pub fn claim_task(
        &self,
        task_list_id: &str,
        task_id: &TaskId,
        claimant_agent_id: &str,
        check_agent_busy: bool,
    ) -> Result<TaskClaimResult, TaskError> {
        let tasks = self.list_tasks(task_list_id, None)?;
        let Some(task) = tasks.iter().find(|task| &task.id == task_id).cloned() else {
            return Ok(TaskClaimResult::TaskNotFound);
        };

        if task
            .owner
            .as_deref()
            .is_some_and(|owner| owner != claimant_agent_id)
        {
            return Ok(TaskClaimResult::AlreadyClaimed { task });
        }
        if task.status == TaskFileStatus::Completed {
            return Ok(TaskClaimResult::AlreadyResolved { task });
        }

        let unresolved_ids = tasks
            .iter()
            .filter(|task| task.status != TaskFileStatus::Completed)
            .map(|task| task.id.clone())
            .collect::<Vec<_>>();
        let blocked_by_tasks = task
            .blocked_by
            .iter()
            .filter(|id| unresolved_ids.contains(id))
            .cloned()
            .collect::<Vec<_>>();
        if !blocked_by_tasks.is_empty() {
            return Ok(TaskClaimResult::Blocked {
                task,
                blocked_by_tasks,
            });
        }

        if check_agent_busy {
            let busy_with_tasks = tasks
                .iter()
                .filter(|other| {
                    other.status != TaskFileStatus::Completed
                        && other.id != task.id
                        && other.owner.as_deref() == Some(claimant_agent_id)
                })
                .map(|task| task.id.clone())
                .collect::<Vec<_>>();
            if !busy_with_tasks.is_empty() {
                return Ok(TaskClaimResult::AgentBusy {
                    task,
                    busy_with_tasks,
                });
            }
        }

        let mut claimed = task;
        claimed.owner = Some(claimant_agent_id.to_string());
        self.write_task(task_list_id, &claimed)?;
        Ok(TaskClaimResult::Claimed { task: claimed })
    }

    pub fn load_manager(&self, task_list_id: &str) -> Result<TaskManager, TaskError> {
        let tasks = self
            .list_tasks(task_list_id, None)?
            .into_iter()
            .map(Task::from)
            .collect::<Vec<_>>();
        TaskManager::from_snapshot(TaskManagerSnapshot {
            version: 1,
            total_created: tasks.len() as u64,
            total_completed: tasks
                .iter()
                .filter(|task| task.status == TaskStatus::Finished)
                .count() as u64,
            total_failed: tasks
                .iter()
                .filter(|task| task.status == TaskStatus::Failed)
                .count() as u64,
            tasks,
        })
    }

    fn find_highest_task_id_from_files(&self, task_list_id: &str) -> Result<u64, TaskError> {
        let dir = self.tasks_dir(task_list_id);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(error) => {
                return Err(TaskError::Storage {
                    reason: t_with_params(
                        "task.storage.readTaskDirFailed",
                        &[
                            ("path", &dir.display().to_string()),
                            ("error", &error.to_string()),
                        ],
                    ),
                });
            }
        };
        let mut highest = 0;
        for entry in entries {
            let entry = entry.map_err(|error| TaskError::Storage {
                reason: t_with_params(
                    "task.storage.readTaskDirEntryFailed",
                    &[("error", &error.to_string())],
                ),
            })?;
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if !name.ends_with(".json") {
                continue;
            }
            let id = &name[..name.len() - ".json".len()];
            if let Ok(value) = id.parse::<u64>() {
                highest = highest.max(value);
            }
        }
        Ok(highest)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskClaimResult {
    Claimed {
        task: TaskFileRecord,
    },
    TaskNotFound,
    AlreadyClaimed {
        task: TaskFileRecord,
    },
    AlreadyResolved {
        task: TaskFileRecord,
    },
    Blocked {
        task: TaskFileRecord,
        blocked_by_tasks: Vec<TaskId>,
    },
    AgentBusy {
        task: TaskFileRecord,
        busy_with_tasks: Vec<TaskId>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskFileRecord {
    pub id: TaskId,
    #[serde(rename = "subject")]
    pub title: String,
    pub description: String,
    #[serde(rename = "activeForm", skip_serializing_if = "Option::is_none")]
    pub active_form: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub status: TaskFileStatus,
    pub blocks: Vec<TaskId>,
    #[serde(rename = "blockedBy")]
    pub blocked_by: Vec<TaskId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<HashMap<String, Value>>,
}

impl TaskFileRecord {
    pub fn pending(subject: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            id: TaskId::pending_record_id(),
            title: subject.into(),
            description: description.into(),
            active_form: None,
            owner: None,
            status: TaskFileStatus::Pending,
            blocks: Vec::new(),
            blocked_by: Vec::new(),
            metadata: None,
        }
    }
}

impl From<TaskFileRecord> for Task {
    fn from(record: TaskFileRecord) -> Self {
        Task {
            id: record.id,
            title: record.title,
            description: record.description,
            active_form: record.active_form,
            owner: record.owner,
            kind: TaskKind::Workflow,
            status: TaskStatus::from(record.status),
            is_background: false,
            depends_on: record.blocked_by,
            blocks: record.blocks,
            output: TaskOutput::default(),
            log: Vec::new(),
            priority: TaskPriority::Normal,
            progress: None::<TaskProgress>,
            tags: Vec::<TaskTag>::new(),
            metadata: record.metadata.unwrap_or_default(),
            retry_count: 0,
            max_retries: 0,
            created_at_ms: 0,
            started_at_ms: None,
            finished_at_ms: None,
        }
    }
}

impl From<Task> for TaskFileRecord {
    fn from(task: Task) -> Self {
        Self {
            id: task.id,
            title: task.title,
            description: task.description,
            active_form: task.active_form,
            owner: task.owner,
            status: TaskFileStatus::from(task.status),
            blocks: task.blocks,
            blocked_by: task.depends_on,
            metadata: (!task.metadata.is_empty()).then_some(task.metadata),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TaskFileUpdate {
    pub title: Option<String>,
    pub description: Option<String>,
    pub active_form: Option<Option<String>>,
    pub owner: Option<Option<String>>,
    pub status: Option<TaskFileStatus>,
    pub blocks: Option<Vec<TaskId>>,
    pub blocked_by: Option<Vec<TaskId>>,
    pub metadata: Option<Option<HashMap<String, Value>>>,
}

impl TaskFileUpdate {
    pub fn apply(self, task: &mut TaskFileRecord) {
        if let Some(title) = self.title {
            task.title = title;
        }
        if let Some(description) = self.description {
            task.description = description;
        }
        if let Some(active_form) = self.active_form {
            task.active_form = active_form;
        }
        if let Some(owner) = self.owner {
            task.owner = owner;
        }
        if let Some(status) = self.status {
            task.status = status;
        }
        if let Some(blocks) = self.blocks {
            task.blocks = blocks;
        }
        if let Some(blocked_by) = self.blocked_by {
            task.blocked_by = blocked_by;
        }
        if let Some(metadata) = self.metadata {
            task.metadata = metadata;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskFileStatus {
    Pending,
    InProgress,
    Completed,
}

impl TaskFileStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
        }
    }
}

impl From<TaskFileStatus> for TaskStatus {
    fn from(status: TaskFileStatus) -> Self {
        match status {
            TaskFileStatus::Pending => TaskStatus::Pending,
            TaskFileStatus::InProgress => TaskStatus::Running,
            TaskFileStatus::Completed => TaskStatus::Finished,
        }
    }
}

impl From<TaskStatus> for TaskFileStatus {
    fn from(status: TaskStatus) -> Self {
        match status {
            TaskStatus::Finished => TaskFileStatus::Completed,
            TaskStatus::Pending | TaskStatus::Scheduled => TaskFileStatus::Pending,
            TaskStatus::Running | TaskStatus::Failed | TaskStatus::Stopped | TaskStatus::Paused => {
                TaskFileStatus::InProgress
            }
        }
    }
}

impl Serialize for TaskFileStatus {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for TaskFileStatus {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        match value.as_str() {
            "pending" => Ok(Self::Pending),
            "in_progress" => Ok(Self::InProgress),
            "completed" => Ok(Self::Completed),
            _ => Err(serde::de::Error::custom(t_with_params(
                "task.error.unknownLegacyStatus",
                &[("value", &value)],
            ))),
        }
    }
}

fn migrate_ant_status_value(value: &mut Value) {
    let Some(status) = value.get_mut("status") else {
        return;
    };
    let Some(raw) = status.as_str() else {
        return;
    };
    let migrated = match raw {
        "open" => "pending",
        "resolved" => "completed",
        "planning" | "implementing" | "reviewing" | "verifying" => "in_progress",
        _ => return,
    };
    *status = Value::String(migrated.to_string());
}

fn sanitize_path_component(input: &str) -> String {
    input
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '-'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_home(prefix: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("{prefix}-{nonce}"))
    }

    #[test]
    fn atomic_write_bytes_replaces_content_without_leftover_temp_files() {
        let root = temp_home("poem-task-atomic-write");
        fs::create_dir_all(&root).unwrap();
        let target = root.join("task.json");
        atomic_write_bytes(&target, b"first").unwrap();
        atomic_write_bytes(&target, b"second-longer-content").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"second-longer-content");
        let entries: Vec<String> = fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["task.json".to_string()]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn write_task_and_high_water_mark_leave_no_temp_files() {
        let root = temp_home("poem-task-atomic-store");
        let store = FileTaskStore::new(&root);
        let id = store
            .create_task("team/atomic", TaskFileRecord::pending("subject", "desc"))
            .unwrap();
        store.write_high_water_mark("team/atomic", 42).unwrap();
        assert_eq!(store.read_high_water_mark("team/atomic"), 42);
        let dir = store.tasks_dir("team/atomic");
        let names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");
        assert!(names.contains(&format!("{}.json", id.as_str())));
        assert!(names.contains(&HIGH_WATER_MARK_FILE.to_string()));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn task_file_store_uses_ts_paths_and_high_water_mark() {
        let root = temp_home("poem-task-file-store");
        let store = FileTaskStore::new(&root);

        let first = store
            .create_task("team/name", TaskFileRecord::pending("first", "one"))
            .unwrap();
        let second = store
            .create_task("team/name", TaskFileRecord::pending("second", "two"))
            .unwrap();
        assert_eq!(first.as_str(), "1");
        assert_eq!(second.as_str(), "2");
        assert!(store.task_path("team/name", &first).is_file());
        assert!(store.tasks_dir("team/name").ends_with("team-name"));

        assert!(store.delete_task("team/name", &second).unwrap());
        assert_eq!(store.read_high_water_mark("team/name"), 2);
        let third = store
            .create_task("team/name", TaskFileRecord::pending("third", "three"))
            .unwrap();
        assert_eq!(third.as_str(), "3");

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn task_file_record_matches_legacy_schema_names() {
        let record = TaskFileRecord {
            id: TaskId::new("7").unwrap(),
            title: "Build".to_string(),
            description: "Build project".to_string(),
            active_form: Some("Building".to_string()),
            owner: Some("agent-a".to_string()),
            status: TaskFileStatus::InProgress,
            blocks: vec![TaskId::new("8").unwrap()],
            blocked_by: vec![TaskId::new("6").unwrap()],
            metadata: Some(HashMap::from([("repo".to_string(), Value::from("poem"))])),
        };

        let json = serde_json::to_string(&record).unwrap();
        assert!(json.contains("\"subject\":\"Build\""));
        assert!(json.contains("\"activeForm\":\"Building\""));
        assert!(json.contains("\"blockedBy\":[\"6\"]"));
        assert!(json.contains("\"status\":\"in_progress\""));
        assert!(!json.contains("\"title\""));
        assert!(!json.contains("\"depends_on\""));
    }

    #[test]
    fn block_delete_and_claim_follow_ts_task_semantics() {
        let root = temp_home("poem-task-file-claim");
        let store = FileTaskStore::new(&root);
        let blocker = store
            .create_task("tasklist", TaskFileRecord::pending("blocker", ""))
            .unwrap();
        let blocked = store
            .create_task("tasklist", TaskFileRecord::pending("blocked", ""))
            .unwrap();

        assert!(store.block_task("tasklist", &blocker, &blocked).unwrap());
        let result = store
            .claim_task("tasklist", &blocked, "agent-a", false)
            .unwrap();
        assert!(matches!(result, TaskClaimResult::Blocked { .. }));

        store
            .update_task(
                "tasklist",
                &blocker,
                TaskFileUpdate {
                    status: Some(TaskFileStatus::Completed),
                    ..Default::default()
                },
            )
            .unwrap();
        let claimed = store
            .claim_task("tasklist", &blocked, "agent-a", false)
            .unwrap();
        assert!(matches!(claimed, TaskClaimResult::Claimed { .. }));

        let other = store
            .create_task("tasklist", TaskFileRecord::pending("other", ""))
            .unwrap();
        let busy = store
            .claim_task("tasklist", &other, "agent-a", true)
            .unwrap();
        assert!(matches!(busy, TaskClaimResult::AgentBusy { .. }));

        assert!(store.delete_task("tasklist", &blocker).unwrap());
        let blocked_after_delete = store.get_task("tasklist", &blocked, None).unwrap().unwrap();
        assert!(blocked_after_delete.blocked_by.is_empty());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn ant_status_migration_matches_ts_get_task() {
        let root = temp_home("poem-task-file-ant");
        let store = FileTaskStore::new(&root);
        store.ensure_tasks_dir("tasklist").unwrap();
        let id = TaskId::new("1").unwrap();
        fs::write(
            store.task_path("tasklist", &id),
            r#"{"id":"1","subject":"old","description":"","status":"planning","blocks":[],"blockedBy":[]}"#,
        )
        .unwrap();

        assert!(store.get_task("tasklist", &id, None).is_err());
        let migrated = store
            .get_task("tasklist", &id, Some("ant"))
            .unwrap()
            .unwrap();
        assert_eq!(migrated.status, TaskFileStatus::InProgress);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn remote_agent_metadata_store_matches_ts_session_sidecar_contract() {
        let root = temp_home("poem-remote-agent-metadata");
        let store = RemoteAgentMetadataStore::new(&root, "session/one");
        let task_id = TaskId::new("r01234567").unwrap();
        let metadata = RemoteAgentMetadata {
            task_id: task_id.clone(),
            remote_task_type: "ultrareview".to_string(),
            session_id: "cse_remote".to_string(),
            title: "Remote review".to_string(),
            command: "/ultrareview 42".to_string(),
            spawned_at_ms: 123456,
            tool_use_id: None,
            is_long_running: None,
            is_ultraplan: None,
            is_remote_review: Some(true),
            remote_task_metadata: Some(serde_json::json!({"owner":"poem","repo":"poem"})),
        };

        assert_eq!(store.read(&task_id).unwrap(), None);
        store.write(&metadata).unwrap();

        let path = store.metadata_path(&task_id);
        assert!(path.ends_with("session-one/remote-agents/remote-agent-r01234567.meta.json"));
        let raw = fs::read_to_string(&path).unwrap();
        assert!(!raw.contains('\n'));
        assert!(raw.contains(r#""taskId":"r01234567""#));
        assert!(raw.contains(r#""remoteTaskType":"ultrareview""#));
        assert!(raw.contains(r#""isRemoteReview":true"#));
        assert!(!raw.contains("toolUseId"));

        assert_eq!(store.read(&task_id).unwrap(), Some(metadata.clone()));

        fs::write(
            store.remote_agents_dir().join("remote-agent-bad.meta.json"),
            "{bad json",
        )
        .unwrap();
        let listed = store.list().unwrap();
        assert_eq!(listed, vec![metadata]);

        store.delete(&task_id).unwrap();
        assert_eq!(store.read(&task_id).unwrap(), None);
        store.delete(&task_id).unwrap();

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn task_output_disk_store_initializes_exclusive_output_file_like_ts() {
        let root = temp_home("poem-task-output-disk");
        let store = TaskOutputDiskStore::new(root.join("session-a").join("tasks"));
        let task_id = TaskId::new("r76543210").unwrap();

        let path = store.init_task_output(&task_id).unwrap();

        assert!(path.ends_with("session-a/tasks/r76543210.output"));
        assert!(path.is_file());
        assert_eq!(fs::read_to_string(&path).unwrap(), "");
        assert!(store.init_task_output(&task_id).is_err());

        let _ = fs::remove_dir_all(root);
    }
}
