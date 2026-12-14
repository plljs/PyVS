//! Fallback storage that falls back to JSONL if SQLite is unavailable.

use crate::error::{DatabaseError, DatabaseResult};
use crate::types::*;
use crate::{
    CreateGoalParams, CreateThreadParams, GoalPatch, GoalStore, ListEventsParams,
    ListThreadsParams, MemoryStore, SessionEvent, ThreadMetadataPatch, ThreadStore, ThreadsPage,
};
use async_trait::async_trait;
use poem_protocol::SessionId;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};

const FALLBACK_SNAPSHOT_VERSION: u32 = 2;
const FALLBACK_MIN_SUPPORTED_SNAPSHOT_VERSION: u32 = 1;
const FALLBACK_SNAPSHOT_FILE: &str = "snapshot.jsonl";

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
enum SnapshotRecord {
    Header { version: u32 },
    Thread(ThreadMetadata),
    Event(SessionEvent),
    Memory(MemoryEntry),
}

/// Fallback thread store that uses in-memory storage when SQLite is unavailable.
pub struct FallbackThreadStore {
    /// In-memory threads storage.
    threads: Arc<RwLock<HashMap<String, ThreadMetadata>>>,
    /// In-memory events storage.
    events: Arc<RwLock<HashMap<String, Vec<SessionEvent>>>>,
    /// JSONL backup path.
    jsonl_path: PathBuf,
    /// Serialize load/save commits without coupling the thread and event locks.
    persistence_lock: Arc<Mutex<()>>,
    /// Shared goal table used by the aggregate fallback database for cascades.
    goals: Option<Arc<RwLock<HashMap<String, Goal>>>>,
    /// Shared memory table used by the aggregate fallback database for cascades.
    memories: Option<Arc<RwLock<HashMap<String, MemoryEntry>>>>,
}

impl FallbackThreadStore {
    /// Create a new fallback thread store.
    pub fn new(jsonl_path: PathBuf) -> Self {
        Self {
            threads: Arc::new(RwLock::new(HashMap::new())),
            events: Arc::new(RwLock::new(HashMap::new())),
            jsonl_path,
            persistence_lock: Arc::new(Mutex::new(())),
            goals: None,
            memories: None,
        }
    }

    fn with_related_stores(
        jsonl_path: PathBuf,
        goals: Arc<RwLock<HashMap<String, Goal>>>,
        memories: Arc<RwLock<HashMap<String, MemoryEntry>>>,
    ) -> Self {
        let mut store = Self::new(jsonl_path);
        store.goals = Some(goals);
        store.memories = Some(memories);
        store
    }

    /// Load existing data from JSONL files.
    pub async fn load_from_jsonl(&self) -> DatabaseResult<()> {
        let _persistence = self.persistence_lock.lock().await;
        let snapshot_path = self.jsonl_path.join(FALLBACK_SNAPSHOT_FILE);
        if !snapshot_path.exists() {
            return Ok(());
        }

        let file = File::open(&snapshot_path)?;
        let mut loaded_threads = HashMap::new();
        let mut loaded_events: HashMap<String, Vec<SessionEvent>> = HashMap::new();
        let mut loaded_memories: HashMap<String, MemoryEntry> = HashMap::new();
        let mut saw_header = false;

        for (index, line) in BufReader::new(file).lines().enumerate() {
            let line_number = index + 1;
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let record: SnapshotRecord = serde_json::from_str(&line).map_err(|error| {
                DatabaseError::InvalidInput(format!(
                    "invalid fallback snapshot {} at line {line_number}: {error}",
                    snapshot_path.display()
                ))
            })?;
            match record {
                SnapshotRecord::Header { version } => {
                    if saw_header
                        || !loaded_threads.is_empty()
                        || !loaded_events.is_empty()
                        || !loaded_memories.is_empty()
                    {
                        return Err(DatabaseError::InvalidInput(format!(
                            "fallback snapshot header must be the first record at {}:{line_number}",
                            snapshot_path.display()
                        )));
                    }
                    if !(FALLBACK_MIN_SUPPORTED_SNAPSHOT_VERSION..=FALLBACK_SNAPSHOT_VERSION)
                        .contains(&version)
                    {
                        return Err(DatabaseError::InvalidInput(format!(
                            "unsupported fallback snapshot version {version} at {}:{line_number}",
                            snapshot_path.display()
                        )));
                    }
                    saw_header = true;
                }
                SnapshotRecord::Thread(thread) => {
                    if !saw_header {
                        return Err(missing_snapshot_header(&snapshot_path, line_number));
                    }
                    let id = thread.id.as_str().to_string();
                    if loaded_threads.insert(id.clone(), thread).is_some() {
                        return Err(DatabaseError::InvalidInput(format!(
                            "duplicate thread {id} in fallback snapshot {}",
                            snapshot_path.display()
                        )));
                    }
                }
                SnapshotRecord::Event(event) => {
                    if !saw_header {
                        return Err(missing_snapshot_header(&snapshot_path, line_number));
                    }
                    loaded_events
                        .entry(event.thread_id.as_str().to_string())
                        .or_default()
                        .push(event);
                }
                SnapshotRecord::Memory(memory) => {
                    if !saw_header {
                        return Err(missing_snapshot_header(&snapshot_path, line_number));
                    }
                    memory.validate().map_err(|reason| {
                        DatabaseError::InvalidInput(format!(
                            "invalid fallback memory {} at {}:{line_number}: {reason}",
                            memory.id,
                            snapshot_path.display()
                        ))
                    })?;
                    let key = format!("{}:{}", memory.thread_id.as_str(), memory.key);
                    if loaded_memories.insert(key.clone(), memory).is_some() {
                        return Err(DatabaseError::InvalidInput(format!(
                            "duplicate memory {key} in fallback snapshot {}",
                            snapshot_path.display()
                        )));
                    }
                }
            }
        }

        if !saw_header {
            return Err(DatabaseError::InvalidInput(format!(
                "fallback snapshot {} is missing a version header",
                snapshot_path.display()
            )));
        }
        if let Some(orphan) = loaded_events
            .keys()
            .find(|thread_id| !loaded_threads.contains_key(*thread_id))
        {
            return Err(DatabaseError::InvalidInput(format!(
                "fallback snapshot {} contains events for unknown thread {orphan}",
                snapshot_path.display()
            )));
        }
        if let Some(orphan) = loaded_memories
            .values()
            .find(|memory| !loaded_threads.contains_key(memory.thread_id.as_str()))
        {
            return Err(DatabaseError::InvalidInput(format!(
                "fallback snapshot {} contains memory {} for unknown thread {}",
                snapshot_path.display(),
                orphan.id,
                orphan.thread_id.as_str()
            )));
        }
        if !loaded_memories.is_empty() && self.memories.is_none() {
            return Err(DatabaseError::InvalidInput(format!(
                "fallback snapshot {} contains memories but this standalone thread store has no memory backend",
                snapshot_path.display()
            )));
        }

        let mut threads = self.threads.write().await;
        let mut events = self.events.write().await;
        *threads = loaded_threads;
        *events = loaded_events;
        if let Some(memories) = &self.memories {
            *memories.write().await = loaded_memories;
        }
        Ok(())
    }

    /// Save data to JSONL files.
    pub async fn save_to_jsonl(&self) -> DatabaseResult<()> {
        let _persistence = self.persistence_lock.lock().await;
        let threads_guard = self.threads.read().await;
        let events_guard = self.events.read().await;
        let threads = threads_guard.clone();
        let events = events_guard.clone();
        drop(events_guard);
        drop(threads_guard);
        let memories = if let Some(memories) = &self.memories {
            memories.read().await.clone()
        } else {
            HashMap::new()
        };
        fs::create_dir_all(&self.jsonl_path)?;

        let snapshot_path = self.jsonl_path.join(FALLBACK_SNAPSHOT_FILE);
        let temp_path = self.jsonl_path.join(format!(
            ".{FALLBACK_SNAPSHOT_FILE}.{}.tmp",
            uuid::Uuid::now_v7()
        ));
        let result = write_snapshot(&temp_path, &threads, &events, &memories)
            .and_then(|()| replace_snapshot(&temp_path, &snapshot_path));
        if result.is_err() {
            let _ = fs::remove_file(&temp_path);
        }
        result
    }
}

fn missing_snapshot_header(path: &Path, line_number: usize) -> DatabaseError {
    DatabaseError::InvalidInput(format!(
        "fallback snapshot header must be the first record at {}:{line_number}",
        path.display()
    ))
}

fn write_snapshot(
    path: &Path,
    threads: &HashMap<String, ThreadMetadata>,
    events: &HashMap<String, Vec<SessionEvent>>,
    memories: &HashMap<String, MemoryEntry>,
) -> DatabaseResult<()> {
    let file = File::create(path)?;
    let mut writer = BufWriter::new(file);
    write_snapshot_record(
        &mut writer,
        &SnapshotRecord::Header {
            version: FALLBACK_SNAPSHOT_VERSION,
        },
    )?;

    let mut thread_ids = threads.keys().collect::<Vec<_>>();
    thread_ids.sort();
    for thread_id in thread_ids {
        write_snapshot_record(
            &mut writer,
            &SnapshotRecord::Thread(threads[thread_id].clone()),
        )?;
        if let Some(thread_events) = events.get(thread_id) {
            for event in thread_events {
                write_snapshot_record(&mut writer, &SnapshotRecord::Event(event.clone()))?;
            }
        }
        let mut thread_memories = memories
            .values()
            .filter(|memory| memory.thread_id.as_str() == thread_id.as_str())
            .collect::<Vec<_>>();
        thread_memories.sort_by(|left, right| left.key.cmp(&right.key));
        for memory in thread_memories {
            write_snapshot_record(&mut writer, &SnapshotRecord::Memory(memory.clone()))?;
        }
    }
    writer.flush()?;
    writer.get_ref().sync_all()?;
    Ok(())
}

fn write_snapshot_record(
    writer: &mut BufWriter<File>,
    record: &SnapshotRecord,
) -> DatabaseResult<()> {
    serde_json::to_writer(&mut *writer, record)?;
    writer.write_all(b"\n")?;
    Ok(())
}

fn replace_snapshot(temp_path: &Path, snapshot_path: &Path) -> DatabaseResult<()> {
    if !snapshot_path.exists() {
        fs::rename(temp_path, snapshot_path)?;
        return Ok(());
    }

    let backup_path = snapshot_path.with_extension("jsonl.previous");
    let _ = fs::remove_file(&backup_path);
    fs::rename(snapshot_path, &backup_path)?;
    if let Err(error) = fs::rename(temp_path, snapshot_path) {
        let _ = fs::rename(&backup_path, snapshot_path);
        return Err(error.into());
    }
    let _ = fs::remove_file(backup_path);
    Ok(())
}

#[async_trait]
impl ThreadStore for FallbackThreadStore {
    async fn create_thread(&self, params: CreateThreadParams) -> DatabaseResult<ThreadMetadata> {
        let id = SessionId::new(uuid::Uuid::now_v7().to_string())
            .map_err(|e| DatabaseError::InvalidInput(e.to_string()))?;

        let mut thread = ThreadMetadata::new(id.clone(), params.working_dir)
            .with_name(params.name.unwrap_or_default())
            .with_model(params.model.unwrap_or_default());
        thread.parent_thread_id = params.parent_thread_id;

        let mut threads = self.threads.write().await;
        if let Some(parent_id) = &thread.parent_thread_id
            && !threads.contains_key(parent_id.as_str())
        {
            return Err(DatabaseError::ThreadNotFound(
                parent_id.as_str().to_string(),
            ));
        }
        threads.insert(id.as_str().to_string(), thread.clone());

        Ok(thread)
    }

    async fn read_thread(&self, id: &SessionId) -> DatabaseResult<Option<ThreadMetadata>> {
        let threads = self.threads.read().await;
        Ok(threads.get(id.as_str()).cloned())
    }

    async fn update_thread(
        &self,
        id: &SessionId,
        patch: ThreadMetadataPatch,
    ) -> DatabaseResult<()> {
        let mut threads = self.threads.write().await;

        if let Some(thread) = threads.get_mut(id.as_str()) {
            if let Some(name) = patch.name {
                thread.name = Some(name);
            }
            if let Some(working_dir) = patch.working_dir {
                thread.working_dir = working_dir;
            }
            if let Some(model) = patch.model {
                thread.model = Some(model);
            }
            if let Some(status) = patch.status {
                thread.status = status;
            }
            if let Some(count) = patch.message_count {
                thread.message_count = count;
            }
            if let Some(increment) = patch.increment_message_count {
                thread.message_count = thread.message_count.saturating_add(increment);
            }
            if let Some(goal_id) = patch.goal_id {
                thread.goal_id = Some(goal_id);
            }
            thread.updated_at = chrono::Utc::now().timestamp();
        } else {
            return Err(DatabaseError::ThreadNotFound(id.as_str().to_string()));
        }

        Ok(())
    }

    async fn list_threads(&self, params: ListThreadsParams) -> DatabaseResult<ThreadsPage> {
        let threads = self.threads.read().await;
        let limit = params.limit.unwrap_or(100) as usize;
        let offset = params.offset.unwrap_or(0) as usize;

        let mut filtered: Vec<ThreadMetadata> = threads
            .values()
            .filter(|t| {
                params.status.is_none_or(|status| t.status == status)
                    && params
                        .working_dir
                        .as_ref()
                        .is_none_or(|working_dir| &t.working_dir == working_dir)
            })
            .cloned()
            .collect();
        match params.sort.unwrap_or_default() {
            crate::SortOrder::CreatedAsc => filtered.sort_by_key(|thread| thread.created_at),
            crate::SortOrder::CreatedDesc => {
                filtered.sort_by_key(|thread| std::cmp::Reverse(thread.created_at));
            }
            crate::SortOrder::UpdatedAsc => filtered.sort_by_key(|thread| thread.updated_at),
            crate::SortOrder::UpdatedDesc => {
                filtered.sort_by_key(|thread| std::cmp::Reverse(thread.updated_at));
            }
        }
        let total = filtered.len() as u64;
        let filtered = filtered.into_iter().skip(offset).take(limit).collect();

        Ok(ThreadsPage {
            threads: filtered,
            total,
            has_more: (offset + limit) < total as usize,
        })
    }

    async fn delete_thread(&self, id: &SessionId) -> DatabaseResult<()> {
        self.threads.write().await.remove(id.as_str());
        self.events.write().await.remove(id.as_str());
        if let Some(goals) = &self.goals {
            goals.write().await.retain(|_, goal| goal.thread_id != *id);
        }
        if let Some(memories) = &self.memories {
            memories
                .write()
                .await
                .retain(|_, memory| memory.thread_id != *id);
        }
        Ok(())
    }

    async fn archive_thread(&self, id: &SessionId) -> DatabaseResult<()> {
        let mut threads = self.threads.write().await;
        if let Some(thread) = threads.get_mut(id.as_str()) {
            thread.status = ThreadStatus::Archived;
            thread.updated_at = chrono::Utc::now().timestamp();
        }
        Ok(())
    }

    async fn append_events(
        &self,
        thread_id: &SessionId,
        events: &[SessionEvent],
    ) -> DatabaseResult<()> {
        let mut threads = self.threads.write().await;
        let thread = threads
            .get_mut(thread_id.as_str())
            .ok_or_else(|| DatabaseError::ThreadNotFound(thread_id.as_str().to_string()))?;
        if let Some(event) = events.iter().find(|event| event.thread_id != *thread_id) {
            return Err(DatabaseError::InvalidInput(format!(
                "event thread {} does not match target thread {}",
                event.thread_id.as_str(),
                thread_id.as_str()
            )));
        }
        thread.message_count = thread.message_count.saturating_add(events.len() as u64);
        thread.updated_at = chrono::Utc::now().timestamp();
        let mut all_events = self.events.write().await;
        let thread_events = all_events
            .entry(thread_id.as_str().to_string())
            .or_default();
        thread_events.extend(events.to_vec());

        Ok(())
    }

    async fn read_events(
        &self,
        thread_id: &SessionId,
        params: ListEventsParams,
    ) -> DatabaseResult<Vec<SessionEvent>> {
        let events = self.events.read().await;
        let limit = params.limit.unwrap_or(1000) as usize;
        let offset = params.offset.unwrap_or(0) as usize;

        let mut thread_events = events.get(thread_id.as_str()).cloned().unwrap_or_default();
        if let Some(kind) = params.kind {
            thread_events.retain(|event| event.kind == kind);
        }
        match params.sort.unwrap_or_default() {
            crate::SortOrder::CreatedAsc | crate::SortOrder::UpdatedAsc => {
                thread_events.sort_by_key(|event| event.timestamp);
            }
            crate::SortOrder::CreatedDesc | crate::SortOrder::UpdatedDesc => {
                thread_events.sort_by_key(|event| std::cmp::Reverse(event.timestamp));
            }
        }
        Ok(thread_events.into_iter().skip(offset).take(limit).collect())
    }

    async fn count_events(&self, thread_id: &SessionId) -> DatabaseResult<u64> {
        let events = self.events.read().await;
        Ok(events
            .get(thread_id.as_str())
            .map(|e| e.len() as u64)
            .unwrap_or(0))
    }
}

/// Fallback goal store.
pub struct FallbackGoalStore {
    goals: Arc<RwLock<HashMap<String, Goal>>>,
    threads: Option<Arc<RwLock<HashMap<String, ThreadMetadata>>>>,
}

impl FallbackGoalStore {
    pub fn new() -> Self {
        Self {
            goals: Arc::new(RwLock::new(HashMap::new())),
            threads: None,
        }
    }

    fn with_shared_state(
        goals: Arc<RwLock<HashMap<String, Goal>>>,
        threads: Arc<RwLock<HashMap<String, ThreadMetadata>>>,
    ) -> Self {
        Self {
            goals,
            threads: Some(threads),
        }
    }
}

#[async_trait]
impl GoalStore for FallbackGoalStore {
    async fn create_goal(&self, params: CreateGoalParams) -> DatabaseResult<Goal> {
        let _thread_guard = if let Some(threads) = &self.threads {
            let guard = threads.read().await;
            if !guard.contains_key(params.thread_id.as_str()) {
                return Err(DatabaseError::ThreadNotFound(
                    params.thread_id.as_str().to_string(),
                ));
            }
            Some(guard)
        } else {
            None
        };
        let id = uuid::Uuid::now_v7().to_string();
        let mut goal = Goal::new(id.clone(), params.thread_id, params.description);
        goal.parent_goal_id = params.parent_goal_id.clone();

        let mut goals = self.goals.write().await;
        if let Some(parent_id) = &params.parent_goal_id {
            let parent = goals
                .get_mut(parent_id)
                .ok_or_else(|| DatabaseError::GoalNotFound(parent_id.clone()))?;
            if parent.thread_id != goal.thread_id {
                return Err(DatabaseError::InvalidInput(format!(
                    "parent goal {parent_id} belongs to a different thread"
                )));
            }
            parent.sub_goals.push(id.clone());
            parent.updated_at = chrono::Utc::now().timestamp();
        }
        goals.insert(id, goal.clone());

        Ok(goal)
    }

    async fn read_goal(&self, id: &GoalId) -> DatabaseResult<Option<Goal>> {
        let goals = self.goals.read().await;
        Ok(goals.get(id).cloned())
    }

    async fn update_goal(&self, id: &GoalId, patch: GoalPatch) -> DatabaseResult<()> {
        let mut goals = self.goals.write().await;
        if let Some(goal) = goals.get_mut(id) {
            if let Some(status) = patch.status {
                goal.status = status;
            }
            if let Some(progress) = patch.progress {
                goal.progress = progress.clamp(0.0, 1.0);
            }
            if let Some(increment) = patch.increment_progress {
                goal.progress = (goal.progress + increment).clamp(0.0, 1.0);
            }
            if let Some(description) = patch.description {
                goal.description = description;
            }
            goal.updated_at = chrono::Utc::now().timestamp();
        } else {
            return Err(DatabaseError::GoalNotFound(id.clone()));
        }
        Ok(())
    }

    async fn list_goals(&self, thread_id: &SessionId) -> DatabaseResult<Vec<Goal>> {
        let goals = self.goals.read().await;
        Ok(goals
            .values()
            .filter(|g| g.thread_id == *thread_id)
            .cloned()
            .collect())
    }

    async fn delete_goal(&self, id: &GoalId) -> DatabaseResult<()> {
        let mut goals = self.goals.write().await;
        let Some(goal) = goals.get(id).cloned() else {
            return Ok(());
        };
        if let Some(parent_id) = &goal.parent_goal_id
            && let Some(parent) = goals.get_mut(parent_id)
        {
            parent.sub_goals.retain(|child_id| child_id != id);
            parent.updated_at = chrono::Utc::now().timestamp();
        }
        let mut pending = vec![id.clone()];
        while let Some(goal_id) = pending.pop() {
            if let Some(removed) = goals.remove(&goal_id) {
                pending.extend(removed.sub_goals);
            }
        }
        Ok(())
    }

    async fn get_active_goal(&self, thread_id: &SessionId) -> DatabaseResult<Option<Goal>> {
        let goals = self.goals.read().await;
        Ok(goals
            .values()
            .filter(|g| g.thread_id == *thread_id)
            .filter(|g| g.status == GoalStatus::Pending || g.status == GoalStatus::InProgress)
            .min_by_key(|g| g.created_at)
            .cloned())
    }
}

/// Fallback memory store.
pub struct FallbackMemoryStore {
    memories: Arc<RwLock<HashMap<String, MemoryEntry>>>,
    threads: Option<Arc<RwLock<HashMap<String, ThreadMetadata>>>>,
}

impl FallbackMemoryStore {
    pub fn new() -> Self {
        Self {
            memories: Arc::new(RwLock::new(HashMap::new())),
            threads: None,
        }
    }

    fn with_shared_state(
        memories: Arc<RwLock<HashMap<String, MemoryEntry>>>,
        threads: Arc<RwLock<HashMap<String, ThreadMetadata>>>,
    ) -> Self {
        Self {
            memories,
            threads: Some(threads),
        }
    }
}

#[async_trait]
impl MemoryStore for FallbackMemoryStore {
    async fn save_memory(&self, memory: MemoryEntry) -> DatabaseResult<()> {
        memory.validate().map_err(DatabaseError::InvalidInput)?;
        let _thread_guard = if let Some(threads) = &self.threads {
            let guard = threads.read().await;
            if !guard.contains_key(memory.thread_id.as_str()) {
                return Err(DatabaseError::ThreadNotFound(
                    memory.thread_id.as_str().to_string(),
                ));
            }
            Some(guard)
        } else {
            None
        };
        let key = format!("{}:{}", memory.thread_id.as_str(), memory.key);
        let mut memories = self.memories.write().await;
        let mut memory = memory;
        if let Some(old) = memories.get(&key) {
            memory.id = old.id.clone();
            memory.created_at = old.created_at;
            if old.value == memory.value {
                let mut metadata = old.metadata.clone();
                for (key, value) in memory.metadata.as_object().unwrap() {
                    if !matches!(key.as_str(), "version" | "history") {
                        metadata[key] = value.clone();
                    }
                }
                memory.metadata = metadata;
            } else {
                let mut merged = old.metadata.as_object().cloned().unwrap_or_default();
                for (key, value) in memory.metadata.as_object().unwrap() {
                    merged.insert(key.clone(), value.clone());
                }
                let version = old
                    .metadata
                    .get("version")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(1);
                let mut history = old
                    .metadata
                    .get("history")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                history.push(serde_json::json!({"version":version,"memory":old.value,"update_type":"unrelated","created_at":chrono::Utc::now().to_rfc3339()}));
                merged.insert("history".into(), serde_json::json!(history));
                merged.insert(
                    "version".into(),
                    serde_json::json!(version.saturating_add(1)),
                );
                memory.metadata = serde_json::Value::Object(merged);
            }
        }
        memories.insert(key, memory);
        Ok(())
    }

    async fn read_memory(
        &self,
        thread_id: &SessionId,
        key: &str,
    ) -> DatabaseResult<Option<MemoryEntry>> {
        let full_key = format!("{}:{}", thread_id.as_str(), key);
        let memories = self.memories.read().await;
        Ok(memories
            .get(&full_key)
            .filter(|entry| entry.is_recallable())
            .cloned())
    }

    async fn list_memories(&self, thread_id: &SessionId) -> DatabaseResult<Vec<MemoryEntry>> {
        let memories = self.memories.read().await;
        Ok(memories
            .values()
            .filter(|m| m.thread_id == *thread_id && m.is_recallable())
            .cloned()
            .collect())
    }

    async fn delete_memory(&self, thread_id: &SessionId, key: &str) -> DatabaseResult<()> {
        let full_key = format!("{}:{}", thread_id.as_str(), key);
        if let Some(memory) = self.memories.write().await.get_mut(&full_key) {
            let now = chrono::Utc::now().timestamp();
            memory.deleted_at = Some(now);
            memory.metadata["status"] = serde_json::json!("deleted");
            memory.deleted_by = Some("system".to_string());
            memory.deletion_reason = Some("delete_memory".to_string());
            memory.updated_at = now;
        }
        Ok(())
    }

    async fn list_memories_by_scope(&self, scope: MemoryScope) -> DatabaseResult<Vec<MemoryEntry>> {
        let memories = self.memories.read().await;
        Ok(memories
            .values()
            .filter(|m| m.scope == scope && m.is_recallable())
            .cloned()
            .collect())
    }

    async fn clear_expired(&self) -> DatabaseResult<u64> {
        let mut memories = self.memories.write().await;

        let expired_keys: Vec<String> = memories
            .iter()
            .filter(|(_, m)| m.is_expired())
            .map(|(k, _)| k.clone())
            .collect();

        let count = expired_keys.len() as u64;
        for key in expired_keys {
            memories.remove(&key);
        }

        Ok(count)
    }

    async fn read_memory_authorized(
        &self,
        access: &MemoryAccessContext,
        thread_id: &SessionId,
        key: &str,
    ) -> DatabaseResult<Option<MemoryEntry>> {
        let full_key = format!("{}:{}", thread_id.as_str(), key);
        let mut memories = self.memories.write().await;
        let Some(memory) = memories.get_mut(&full_key) else {
            return Ok(None);
        };
        if !memory.is_authorized_for(access) {
            return Ok(None);
        }
        let now = chrono::Utc::now().timestamp();
        memory.accessed_at = Some(now);
        Ok(Some(memory.clone()))
    }

    async fn list_memories_authorized(
        &self,
        access: &MemoryAccessContext,
    ) -> DatabaseResult<Vec<MemoryEntry>> {
        let memories = self.memories.read().await;
        let mut entries = memories
            .values()
            .filter(|memory| memory.is_authorized_for(access))
            .cloned()
            .collect::<Vec<_>>();
        entries.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(entries)
    }

    async fn tombstone_memory(
        &self,
        access: &MemoryAccessContext,
        thread_id: &SessionId,
        key: &str,
        reason: &str,
    ) -> DatabaseResult<bool> {
        if reason.trim().is_empty() {
            return Err(DatabaseError::InvalidInput(
                "memory deletion reason cannot be empty".to_string(),
            ));
        }
        let full_key = format!("{}:{}", thread_id.as_str(), key);
        let mut memories = self.memories.write().await;
        let Some(memory) = memories.get_mut(&full_key) else {
            return Ok(false);
        };
        if !memory.is_authorized_for(access) {
            return Ok(false);
        }
        let now = chrono::Utc::now().timestamp();
        memory.deleted_at = Some(now);
        memory.metadata["status"] = serde_json::json!("deleted");
        memory.deleted_by = Some(
            access
                .agent_id
                .as_deref()
                .or(access.user_id.as_deref())
                .unwrap_or("system")
                .to_string(),
        );
        memory.deletion_reason = Some(reason.to_string());
        memory.updated_at = now;
        Ok(true)
    }

    async fn export_memories(
        &self,
        access: &MemoryAccessContext,
    ) -> DatabaseResult<MemoryExportBundle> {
        let memories = self.memories.read().await;
        let mut entries = memories
            .values()
            .filter(|memory| !memory.is_expired() && memory.is_acl_authorized_for(access))
            .cloned()
            .collect::<Vec<_>>();
        entries.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(MemoryExportBundle {
            schema_version: MemoryExportBundle::SCHEMA_VERSION,
            source_workspace_id: access.workspace_id.clone(),
            exported_at: chrono::Utc::now().timestamp(),
            entries,
        })
    }

    async fn import_memories(
        &self,
        access: &MemoryAccessContext,
        bundle: MemoryExportBundle,
        policy: MemoryImportPolicy,
    ) -> DatabaseResult<u64> {
        if bundle.schema_version != MemoryExportBundle::SCHEMA_VERSION {
            return Err(DatabaseError::InvalidInput(format!(
                "unsupported memory bundle version {}",
                bundle.schema_version
            )));
        }
        if policy == MemoryImportPolicy::SameWorkspaceOnly
            && bundle.source_workspace_id != access.workspace_id
        {
            return Err(DatabaseError::InvalidInput(
                "cross-workspace memory import requires an explicit remap or preserve policy"
                    .to_string(),
            ));
        }
        if policy == MemoryImportPolicy::PreserveSourceWorkspace
            && !access.allow_cross_workspace
            && !access.system
        {
            return Err(DatabaseError::InvalidInput(
                "preserving a foreign memory workspace requires cross-workspace permission"
                    .to_string(),
            ));
        }
        let source_workspace = bundle.source_workspace_id;
        let mut prepared = Vec::with_capacity(bundle.entries.len());
        for mut memory in bundle.entries {
            memory.validate().map_err(DatabaseError::InvalidInput)?;
            if memory.is_expired() {
                return Err(DatabaseError::InvalidInput(format!(
                    "memory bundle contains inactive record {}",
                    memory.id
                )));
            }
            if policy == MemoryImportPolicy::RemapToCurrentWorkspace {
                memory.workspace_id = access.workspace_id.clone();
                memory.source = format!("import:{source_workspace}");
                memory.owner_user_id = access.user_id.clone();
                memory.owner_agent_id = access.agent_id.clone();
                if let Some(session_id) = access.session_id.as_deref() {
                    memory.thread_id = SessionId::new(session_id.to_string()).map_err(|error| {
                        DatabaseError::InvalidInput(format!(
                            "invalid target memory session id `{session_id}`: {error}"
                        ))
                    })?;
                }
            }
            prepared.push(memory);
        }
        let count = prepared.len() as u64;
        let mut memories = self.memories.write().await;
        for memory in prepared {
            memories.insert(
                format!("{}:{}", memory.thread_id.as_str(), memory.key),
                memory,
            );
        }
        Ok(count)
    }
}

/// Aggregate fallback database with shared relational state.
///
/// 生产环境的回退操作应使用此构造函数。各个存储构造函数仍可用于隔离且无关联的场景。
pub struct FallbackDatabase {
    thread_store: Arc<FallbackThreadStore>,
    goal_store: Arc<FallbackGoalStore>,
    memory_store: Arc<FallbackMemoryStore>,
}

impl FallbackDatabase {
    /// Create all fallback stores over one shared thread registry.
    pub fn new(jsonl_path: PathBuf) -> Self {
        let threads = Arc::new(RwLock::new(HashMap::new()));
        let goals = Arc::new(RwLock::new(HashMap::new()));
        let memories = Arc::new(RwLock::new(HashMap::new()));
        let mut thread_store =
            FallbackThreadStore::with_related_stores(jsonl_path, goals.clone(), memories.clone());
        thread_store.threads = threads.clone();
        Self {
            thread_store: Arc::new(thread_store),
            goal_store: Arc::new(FallbackGoalStore::with_shared_state(goals, threads.clone())),
            memory_store: Arc::new(FallbackMemoryStore::with_shared_state(memories, threads)),
        }
    }

    /// Return the shared thread store.
    pub fn thread_store(&self) -> Arc<FallbackThreadStore> {
        self.thread_store.clone()
    }

    /// Return the shared goal store.
    pub fn goal_store(&self) -> Arc<FallbackGoalStore> {
        self.goal_store.clone()
    }

    /// Return the shared memory store.
    pub fn memory_store(&self) -> Arc<FallbackMemoryStore> {
        self.memory_store.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_fallback_thread_store() {
        let dir = tempfile::tempdir().unwrap();
        let store = FallbackThreadStore::new(dir.path().to_path_buf());

        let thread = store
            .create_thread(CreateThreadParams {
                working_dir: PathBuf::from("/test"),
                model: Some("claude-sonnet-4-6".to_string()),
                name: Some("Test".to_string()),
                parent_thread_id: None,
            })
            .await
            .unwrap();

        let read = store.read_thread(&thread.id).await.unwrap();
        assert!(read.is_some());
    }

    #[tokio::test]
    async fn fallback_thread_snapshot_roundtrips_complete_state() {
        let dir = tempfile::tempdir().unwrap();
        let store = FallbackThreadStore::new(dir.path().to_path_buf());
        let parent_id = store
            .create_thread(CreateThreadParams {
                working_dir: PathBuf::from("D:/parent"),
                model: None,
                name: Some("parent".to_string()),
                parent_thread_id: None,
            })
            .await
            .unwrap()
            .id;
        let thread = store
            .create_thread(CreateThreadParams {
                working_dir: PathBuf::from("D:/work"),
                model: Some("model-a".to_string()),
                name: Some("snapshot test".to_string()),
                parent_thread_id: Some(parent_id.clone()),
            })
            .await
            .unwrap();
        store
            .update_thread(
                &thread.id,
                ThreadMetadataPatch {
                    status: Some(ThreadStatus::Archived),
                    goal_id: Some("goal-a".to_string()),
                    increment_message_count: Some(2),
                    ..ThreadMetadataPatch::default()
                },
            )
            .await
            .unwrap();
        let mut event = SessionEvent::tool_call(
            thread.id.clone(),
            "Read",
            &serde_json::json!({"path": "src/lib.rs"}),
        );
        event.timestamp = 42;
        store.append_events(&thread.id, &[event]).await.unwrap();
        store.save_to_jsonl().await.unwrap();

        let restored = FallbackThreadStore::new(dir.path().to_path_buf());
        restored.load_from_jsonl().await.unwrap();
        let metadata = restored.read_thread(&thread.id).await.unwrap().unwrap();
        assert_eq!(metadata.name.as_deref(), Some("snapshot test"));
        assert_eq!(metadata.working_dir, PathBuf::from("D:/work"));
        assert_eq!(metadata.model.as_deref(), Some("model-a"));
        assert_eq!(metadata.status, ThreadStatus::Archived);
        assert_eq!(metadata.goal_id.as_deref(), Some("goal-a"));
        assert_eq!(metadata.parent_thread_id, Some(parent_id));
        assert_eq!(metadata.message_count, 3);
        let events = restored
            .read_events(&thread.id, ListEventsParams::default())
            .await
            .unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, EventKind::ToolCall);
        assert_eq!(events[0].timestamp, 42);
        assert_eq!(events[0].content["tool"], "Read");
    }

    #[tokio::test]
    async fn fallback_load_rejects_corrupt_snapshot_without_replacing_memory() {
        let dir = tempfile::tempdir().unwrap();
        let store = FallbackThreadStore::new(dir.path().to_path_buf());
        let thread = store
            .create_thread(CreateThreadParams {
                working_dir: PathBuf::from("D:/kept"),
                model: None,
                name: Some("kept".to_string()),
                parent_thread_id: None,
            })
            .await
            .unwrap();
        fs::write(
            dir.path().join(FALLBACK_SNAPSHOT_FILE),
            "{\"type\":\"header\",\"data\":{\"version\":1}}\nnot-json\n",
        )
        .unwrap();

        let error = store.load_from_jsonl().await.unwrap_err();
        assert!(error.to_string().contains("line 2"));
        assert!(store.read_thread(&thread.id).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn fallback_load_rejects_orphan_events() {
        let dir = tempfile::tempdir().unwrap();
        let orphan_id = SessionId::new("orphan-thread").unwrap();
        let header = serde_json::to_string(&SnapshotRecord::Header {
            version: FALLBACK_SNAPSHOT_VERSION,
        })
        .unwrap();
        let event = serde_json::to_string(&SnapshotRecord::Event(SessionEvent::message(
            orphan_id, "orphan",
        )))
        .unwrap();
        fs::write(
            dir.path().join(FALLBACK_SNAPSHOT_FILE),
            format!("{header}\n{event}\n"),
        )
        .unwrap();

        let store = FallbackThreadStore::new(dir.path().to_path_buf());
        let error = store.load_from_jsonl().await.unwrap_err();
        assert!(error.to_string().contains("unknown thread orphan-thread"));
    }

    #[tokio::test]
    async fn fallback_append_events_rejects_unknown_and_mismatched_threads() {
        let dir = tempfile::tempdir().unwrap();
        let store = FallbackThreadStore::new(dir.path().to_path_buf());
        let known = store
            .create_thread(CreateThreadParams {
                working_dir: PathBuf::from("D:/known"),
                model: None,
                name: None,
                parent_thread_id: None,
            })
            .await
            .unwrap();
        let unknown = SessionId::new("unknown-thread").unwrap();
        assert!(matches!(
            store
                .append_events(&unknown, &[SessionEvent::message(unknown.clone(), "x")])
                .await,
            Err(DatabaseError::ThreadNotFound(_))
        ));
        assert!(matches!(
            store
                .append_events(&known.id, &[SessionEvent::message(unknown, "x")])
                .await,
            Err(DatabaseError::InvalidInput(_))
        ));
        assert_eq!(store.count_events(&known.id).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn test_fallback_goal_store() {
        let store = FallbackGoalStore::new();
        let thread_id = SessionId::new("test-thread").unwrap();

        let goal = store
            .create_goal(CreateGoalParams {
                thread_id: thread_id.clone(),
                description: "Test goal".to_string(),
                parent_goal_id: None,
            })
            .await
            .unwrap();

        let read = store.read_goal(&goal.id).await.unwrap();
        assert!(read.is_some());
    }

    #[tokio::test]
    async fn fallback_goal_store_preserves_parent_and_applies_increment() {
        let store = FallbackGoalStore::new();
        let thread_id = SessionId::new("test-thread").unwrap();
        let parent = store
            .create_goal(CreateGoalParams {
                thread_id: thread_id.clone(),
                description: "parent".to_string(),
                parent_goal_id: None,
            })
            .await
            .unwrap();
        let child = store
            .create_goal(CreateGoalParams {
                thread_id,
                description: "child".to_string(),
                parent_goal_id: Some(parent.id.clone()),
            })
            .await
            .unwrap();
        store
            .update_goal(
                &child.id,
                GoalPatch {
                    increment_progress: Some(0.25),
                    ..GoalPatch::default()
                },
            )
            .await
            .unwrap();

        let parent = store.read_goal(&parent.id).await.unwrap().unwrap();
        let child = store.read_goal(&child.id).await.unwrap().unwrap();
        assert_eq!(parent.sub_goals, vec![child.id.clone()]);
        assert_eq!(child.parent_goal_id, Some(parent.id));
        assert_eq!(child.progress, 0.25);
    }

    #[tokio::test]
    async fn test_fallback_memory_store() {
        let store = FallbackMemoryStore::new();
        let thread_id = SessionId::new("test-thread").unwrap();

        let memory = MemoryEntry::new(
            thread_id.clone(),
            MemoryScope::Project,
            "key".to_string(),
            "value".to_string(),
        );

        store.save_memory(memory).await.unwrap();

        let read = store.read_memory(&thread_id, "key").await.unwrap();
        assert!(read.is_some());
    }

    #[tokio::test]
    async fn fallback_database_snapshot_persists_memory_metadata_and_tombstones() {
        let dir = tempfile::tempdir().unwrap();
        let database = FallbackDatabase::new(dir.path().to_path_buf());
        let thread = database
            .thread_store()
            .create_thread(CreateThreadParams {
                working_dir: PathBuf::from("D:/memory-workspace"),
                model: None,
                name: Some("memory snapshot".to_string()),
                parent_thread_id: None,
            })
            .await
            .unwrap();
        let access = MemoryAccessContext::for_session(
            "workspace-a",
            &thread.id,
            Some("user-a".to_string()),
            None,
        );
        let memory = MemoryEntry::new(
            thread.id.clone(),
            MemoryScope::Workspace,
            "snapshot-key".to_string(),
            "snapshot-value".to_string(),
        )
        .with_ownership("workspace-a", Some("user-a".to_string()), None)
        .with_source("fallback-test")
        .with_embedding("embed-v3", "2026-08", 1536, true);
        database.memory_store().save_memory(memory).await.unwrap();
        assert!(
            database
                .memory_store()
                .tombstone_memory(&access, &thread.id, "snapshot-key", "superseded")
                .await
                .unwrap()
        );
        database.thread_store().save_to_jsonl().await.unwrap();

        let restored = FallbackDatabase::new(dir.path().to_path_buf());
        restored.thread_store().load_from_jsonl().await.unwrap();
        let bundle = restored
            .memory_store()
            .export_memories(&access)
            .await
            .unwrap();
        assert_eq!(bundle.entries.len(), 1);
        assert_eq!(bundle.entries[0].source, "fallback-test");
        assert_eq!(
            bundle.entries[0].embedding_version.as_deref(),
            Some("2026-08")
        );
        assert_eq!(
            bundle.entries[0].deletion_reason.as_deref(),
            Some("superseded")
        );
    }

    #[tokio::test]
    async fn fallback_database_enforces_thread_references_and_cascades_deletes() {
        let dir = tempfile::tempdir().unwrap();
        let database = FallbackDatabase::new(dir.path().to_path_buf());
        let threads = database.thread_store();
        let goals = database.goal_store();
        let memories = database.memory_store();
        let unknown = SessionId::new("unknown-thread").unwrap();

        assert!(matches!(
            goals
                .create_goal(CreateGoalParams {
                    thread_id: unknown.clone(),
                    description: "orphan".to_string(),
                    parent_goal_id: None,
                })
                .await,
            Err(DatabaseError::ThreadNotFound(_))
        ));
        assert!(matches!(
            memories
                .save_memory(MemoryEntry::new(
                    unknown.clone(),
                    MemoryScope::Session,
                    "orphan".to_string(),
                    "value".to_string(),
                ))
                .await,
            Err(DatabaseError::ThreadNotFound(_))
        ));
        assert!(matches!(
            threads
                .create_thread(CreateThreadParams {
                    working_dir: PathBuf::from("D:/orphan"),
                    model: None,
                    name: None,
                    parent_thread_id: Some(unknown),
                })
                .await,
            Err(DatabaseError::ThreadNotFound(_))
        ));

        let thread = threads
            .create_thread(CreateThreadParams {
                working_dir: PathBuf::from("D:/known"),
                model: None,
                name: None,
                parent_thread_id: None,
            })
            .await
            .unwrap();
        let goal = goals
            .create_goal(CreateGoalParams {
                thread_id: thread.id.clone(),
                description: "goal".to_string(),
                parent_goal_id: None,
            })
            .await
            .unwrap();
        memories
            .save_memory(MemoryEntry::new(
                thread.id.clone(),
                MemoryScope::Session,
                "key".to_string(),
                "value".to_string(),
            ))
            .await
            .unwrap();

        threads.delete_thread(&thread.id).await.unwrap();
        assert!(goals.read_goal(&goal.id).await.unwrap().is_none());
        assert!(
            memories
                .read_memory(&thread.id, "key")
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn fallback_database_maintains_goal_tree_integrity() {
        let dir = tempfile::tempdir().unwrap();
        let database = FallbackDatabase::new(dir.path().to_path_buf());
        let threads = database.thread_store();
        let goals = database.goal_store();
        let first_thread = threads
            .create_thread(CreateThreadParams {
                working_dir: PathBuf::from("D:/first"),
                model: None,
                name: None,
                parent_thread_id: None,
            })
            .await
            .unwrap();
        let second_thread = threads
            .create_thread(CreateThreadParams {
                working_dir: PathBuf::from("D:/second"),
                model: None,
                name: None,
                parent_thread_id: None,
            })
            .await
            .unwrap();
        let parent = goals
            .create_goal(CreateGoalParams {
                thread_id: first_thread.id.clone(),
                description: "parent".to_string(),
                parent_goal_id: None,
            })
            .await
            .unwrap();

        assert!(matches!(
            goals
                .create_goal(CreateGoalParams {
                    thread_id: second_thread.id,
                    description: "cross-thread child".to_string(),
                    parent_goal_id: Some(parent.id.clone()),
                })
                .await,
            Err(DatabaseError::InvalidInput(_))
        ));

        let first_child = goals
            .create_goal(CreateGoalParams {
                thread_id: first_thread.id.clone(),
                description: "first child".to_string(),
                parent_goal_id: Some(parent.id.clone()),
            })
            .await
            .unwrap();
        goals.delete_goal(&first_child.id).await.unwrap();
        assert!(
            goals
                .read_goal(&parent.id)
                .await
                .unwrap()
                .unwrap()
                .sub_goals
                .is_empty()
        );

        let second_child = goals
            .create_goal(CreateGoalParams {
                thread_id: first_thread.id,
                description: "second child".to_string(),
                parent_goal_id: Some(parent.id.clone()),
            })
            .await
            .unwrap();
        goals.delete_goal(&parent.id).await.unwrap();
        assert!(goals.read_goal(&parent.id).await.unwrap().is_none());
        assert!(goals.read_goal(&second_child.id).await.unwrap().is_none());
    }
}
