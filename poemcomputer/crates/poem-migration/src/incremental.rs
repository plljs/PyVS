//! 增量迁移支持。
//!
//! 提供基于 delta 的迁移以实现高效数据更新：
//! - 跟踪版本间的变更
//! - 仅应用已变更的条目
//! - 合并冲突解决
//! - 进度跟踪

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

/// 迁移变更类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChangeType {
    /// 已添加。
    Added,
    /// 已修改。
    Modified,
    /// 已删除。
    Deleted,
    /// 已重命名/移动。
    Moved,
}

/// 单条变更记录。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangeRecord {
    /// 唯一变更 ID。
    pub id: String,
    /// 变更类型。
    pub change_type: ChangeType,
    /// 条目路径/标识符。
    pub item: String,
    /// 旧值（用于 Modified/Deleted）。
    pub old_value: Option<String>,
    /// 新值（用于 Added/Modified）。
    pub new_value: Option<String>,
    /// 源路径（用于 Moved）。
    pub source: Option<String>,
    /// 目标路径（用于 Moved）。
    pub destination: Option<String>,
    /// 变更时间戳。
    pub timestamp: String,
    /// 内容哈希（用于完整性校验）。
    pub content_hash: Option<String>,
}

impl ChangeRecord {
    pub fn added(
        item: impl Into<String>,
        new_value: impl Into<String>,
        timestamp: impl Into<String>,
    ) -> Self {
        Self {
            id: uuid_id(),
            change_type: ChangeType::Added,
            item: item.into(),
            old_value: None,
            new_value: Some(new_value.into()),
            source: None,
            destination: None,
            timestamp: timestamp.into(),
            content_hash: None,
        }
    }

    pub fn modified(
        item: impl Into<String>,
        old_value: impl Into<String>,
        new_value: impl Into<String>,
        timestamp: impl Into<String>,
    ) -> Self {
        Self {
            id: uuid_id(),
            change_type: ChangeType::Modified,
            item: item.into(),
            old_value: Some(old_value.into()),
            new_value: Some(new_value.into()),
            source: None,
            destination: None,
            timestamp: timestamp.into(),
            content_hash: None,
        }
    }

    pub fn deleted(
        item: impl Into<String>,
        old_value: impl Into<String>,
        timestamp: impl Into<String>,
    ) -> Self {
        Self {
            id: uuid_id(),
            change_type: ChangeType::Deleted,
            item: item.into(),
            old_value: Some(old_value.into()),
            new_value: None,
            source: None,
            destination: None,
            timestamp: timestamp.into(),
            content_hash: None,
        }
    }

    pub fn moved(
        source: impl Into<String>,
        destination: impl Into<String>,
        timestamp: impl Into<String>,
    ) -> Self {
        let dest_str = destination.into();
        Self {
            id: uuid_id(),
            change_type: ChangeType::Moved,
            item: dest_str.clone(),
            old_value: None,
            new_value: None,
            source: Some(source.into()),
            destination: Some(dest_str),
            timestamp: timestamp.into(),
            content_hash: None,
        }
    }

    pub fn with_hash(mut self, hash: impl Into<String>) -> Self {
        self.content_hash = Some(hash.into());
        self
    }

    pub fn is_conflicting_with(&self, other: &ChangeRecord) -> bool {
        self.item == other.item && self.change_type != other.change_type
    }
}

/// 增量变更集。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangeSet {
    /// 变更集 ID。
    pub id: String,
    /// 源版本。
    pub from_version: u32,
    /// 目标版本。
    pub to_version: u32,
    /// 所有变更。
    pub changes: Vec<ChangeRecord>,
    /// 创建时间戳。
    pub created_at: String,
    /// 依赖项（本变更集执行前需先应用的其他变更集）。
    pub dependencies: Vec<String>,
}

impl ChangeSet {
    pub fn new(from_version: u32, to_version: u32) -> Self {
        Self {
            id: uuid_id(),
            from_version,
            to_version,
            changes: Vec::new(),
            created_at: chrono_timestamp(),
            dependencies: Vec::new(),
        }
    }

    pub fn add_change(&mut self, change: ChangeRecord) {
        self.changes.push(change);
    }

    pub fn add_dependency(&mut self, change_set_id: impl Into<String>) {
        self.dependencies.push(change_set_id.into());
    }

    pub fn change_count(&self) -> usize {
        self.changes.len()
    }

    pub fn changes_by_type(&self, type_: ChangeType) -> Vec<&ChangeRecord> {
        self.changes
            .iter()
            .filter(|c| c.change_type == type_)
            .collect()
    }

    pub fn affected_items(&self) -> HashSet<&str> {
        self.changes.iter().map(|c| c.item.as_str()).collect()
    }

    pub fn has_conflicts(&self) -> bool {
        for i in 0..self.changes.len() {
            for j in (i + 1)..self.changes.len() {
                if self.changes[i].is_conflicting_with(&self.changes[j]) {
                    return true;
                }
            }
        }
        false
    }

    pub fn summary(&self) -> String {
        let added = self.changes_by_type(ChangeType::Added).len();
        let modified = self.changes_by_type(ChangeType::Modified).len();
        let deleted = self.changes_by_type(ChangeType::Deleted).len();
        let moved = self.changes_by_type(ChangeType::Moved).len();

        format!(
            "ChangeSet v{}->v{}: {} changes (added={}, modified={}, deleted={}, moved={})",
            self.from_version,
            self.to_version,
            self.change_count(),
            added,
            modified,
            deleted,
            moved
        )
    }
}

/// 迁移冲突。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MigrationConflict {
    /// 冲突 ID。
    pub id: String,
    /// 第一个冲突变更。
    pub change_a: ChangeRecord,
    /// 第二个冲突变更。
    pub change_b: ChangeRecord,
    /// 冲突描述。
    pub description: String,
    /// 解决策略（如已解决）。
    pub resolution: Option<ConflictResolution>,
}

impl MigrationConflict {
    pub fn new(change_a: ChangeRecord, change_b: ChangeRecord) -> Self {
        Self {
            id: uuid_id(),
            change_a: change_a.clone(),
            change_b: change_b.clone(),
            description: format!("Conflict on item: {}", change_a.item),
            resolution: None,
        }
    }

    pub fn resolve(&mut self, resolution: ConflictResolution) {
        self.resolution = Some(resolution);
    }

    pub fn is_resolved(&self) -> bool {
        self.resolution.is_some()
    }
}

/// 冲突解决策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConflictResolution {
    /// 保留第一个变更。
    KeepFirst,
    /// 保留第二个变更。
    KeepSecond,
    /// 合并两个变更。
    Merge,
    /// 保留较旧的值。
    KeepOlder,
    /// 保留较新的值。
    KeepNewer,
    /// 自定义解决。
    Custom,
}

/// 增量迁移执行器。
pub struct IncrementalMigrationExecutor {
    /// 工作目录。
    work_dir: PathBuf,
    /// 待处理的变更集。
    pending_sets: Vec<ChangeSet>,
    /// 已应用的变更集。
    applied_sets: Vec<String>,
    /// 检测到的冲突。
    conflicts: Vec<MigrationConflict>,
    /// 进度跟踪。
    progress: MigrationProgress,
    /// 预演模式。
    dry_run: bool,
}

impl IncrementalMigrationExecutor {
    pub fn new(work_dir: impl Into<PathBuf>) -> Self {
        Self {
            work_dir: work_dir.into(),
            pending_sets: Vec::new(),
            applied_sets: Vec::new(),
            conflicts: Vec::new(),
            progress: MigrationProgress::new(),
            dry_run: false,
        }
    }

    pub fn with_dry_run(mut self, dry_run: bool) -> Self {
        self.dry_run = dry_run;
        self
    }

    /// 添加待执行的变更集。
    pub fn add_change_set(&mut self, change_set: ChangeSet) {
        self.pending_sets.push(change_set);
    }

    /// 检测所有待处理变更集中的冲突。
    pub fn detect_conflicts(&mut self) -> usize {
        let mut conflict_count = 0;
        let all_changes: Vec<&ChangeRecord> = self
            .pending_sets
            .iter()
            .flat_map(|cs| cs.changes.iter())
            .collect();

        for i in 0..all_changes.len() {
            for j in (i + 1)..all_changes.len() {
                if all_changes[i].is_conflicting_with(all_changes[j]) {
                    let conflict =
                        MigrationConflict::new(all_changes[i].clone(), all_changes[j].clone());
                    self.conflicts.push(conflict);
                    conflict_count += 1;
                }
            }
        }

        conflict_count
    }

    /// 通过 ID 解决冲突。
    pub fn resolve_conflict(&mut self, conflict_id: &str, resolution: ConflictResolution) -> bool {
        for conflict in &mut self.conflicts {
            if conflict.id == conflict_id && !conflict.is_resolved() {
                conflict.resolve(resolution);
                return true;
            }
        }
        false
    }

    /// 检查是否所有冲突均已解决。
    pub fn all_conflicts_resolved(&self) -> bool {
        self.conflicts.iter().all(|c| c.is_resolved())
    }

    /// 执行增量迁移。
    pub fn execute(&mut self) -> Result<MigrationResult, crate::MigrationError> {
        let start = Instant::now();

        // 检查未解决的冲突
        if !self.all_conflicts_resolved() {
            return Err(crate::MigrationError::StepFailed(
                "Unresolved conflicts exist".to_string(),
            ));
        }

        // 按依赖顺序排序变更集
        let sorted_sets = self.sort_by_dependencies()?;
        self.progress.start(
            sorted_sets
                .iter()
                .map(ChangeSet::change_count)
                .sum::<usize>(),
        );

        // 执行每个变更集
        for change_set in sorted_sets {
            if self.dry_run {
                self.progress.track_dry_run(&change_set);
            } else {
                self.apply_change_set(&change_set)?;
            }
            self.applied_sets.push(change_set.id.clone());
        }

        let result = MigrationResult {
            applied_sets: self.applied_sets.clone(),
            total_changes: self.pending_sets.iter().map(|cs| cs.change_count()).sum(),
            duration: start.elapsed(),
            conflicts_resolved: self.conflicts.iter().filter(|c| c.is_resolved()).count(),
        };

        Ok(result)
    }

    fn sort_by_dependencies(&self) -> Result<Vec<ChangeSet>, crate::MigrationError> {
        let known_ids = self
            .pending_sets
            .iter()
            .map(|set| set.id.as_str())
            .collect::<HashSet<_>>();
        for set in &self.pending_sets {
            if let Some(missing) = set
                .dependencies
                .iter()
                .find(|dependency| !known_ids.contains(dependency.as_str()))
            {
                return Err(crate::MigrationError::StepFailed(format!(
                    "change set {} depends on unknown change set {missing}",
                    set.id
                )));
            }
        }

        let mut sorted = Vec::new();
        let mut remaining: Vec<&ChangeSet> = self.pending_sets.iter().collect();
        let mut applied_ids: HashSet<String> = HashSet::new();

        while !remaining.is_empty() {
            let ready: Vec<&ChangeSet> = remaining
                .iter()
                .filter(|cs| cs.dependencies.iter().all(|dep| applied_ids.contains(dep)))
                .cloned()
                .collect();

            if ready.is_empty() {
                let ids = remaining
                    .iter()
                    .map(|set| set.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(crate::MigrationError::StepFailed(format!(
                    "circular change-set dependency detected: {ids}"
                )));
            }

            for cs in ready {
                sorted.push((*cs).clone());
                applied_ids.insert(cs.id.clone());
            }

            remaining = remaining
                .into_iter()
                .filter(|cs| !applied_ids.contains(&cs.id))
                .collect();
        }

        Ok(sorted)
    }

    fn apply_change_set(&mut self, change_set: &ChangeSet) -> Result<(), crate::MigrationError> {
        for change in &change_set.changes {
            self.apply_change(change)?;
            self.progress.track_change(change);
        }
        Ok(())
    }

    fn apply_change(&self, change: &ChangeRecord) -> Result<(), crate::MigrationError> {
        let item_path = self.resolve_path(&change.item)?;
        match change.change_type {
            ChangeType::Added => {
                let value = required_value(change.new_value.as_deref(), change, "new_value")?;
                if item_path.exists() {
                    return Err(step_error(change, "target already exists"));
                }
                verify_content_hash(change, value.as_bytes())?;
                write_new_file(&item_path, value.as_bytes(), change)
            }
            ChangeType::Modified => {
                let old = required_value(change.old_value.as_deref(), change, "old_value")?;
                let new = required_value(change.new_value.as_deref(), change, "new_value")?;
                let current = fs::read_to_string(&item_path)
                    .map_err(|error| step_error(change, format!("cannot read target: {error}")))?;
                if current != old {
                    return Err(step_error(
                        change,
                        "target content does not match old_value",
                    ));
                }
                verify_content_hash(change, new.as_bytes())?;
                atomic_replace_file(&item_path, new.as_bytes(), change)
            }
            ChangeType::Deleted => {
                let old = required_value(change.old_value.as_deref(), change, "old_value")?;
                let current = fs::read_to_string(&item_path)
                    .map_err(|error| step_error(change, format!("cannot read target: {error}")))?;
                if current != old {
                    return Err(step_error(
                        change,
                        "target content does not match old_value",
                    ));
                }
                fs::remove_file(&item_path)
                    .map_err(|error| step_error(change, format!("cannot delete target: {error}")))
            }
            ChangeType::Moved => {
                let source = change
                    .source
                    .as_deref()
                    .ok_or_else(|| step_error(change, "missing source"))?;
                let destination = change
                    .destination
                    .as_deref()
                    .ok_or_else(|| step_error(change, "missing destination"))?;
                let source_path = self.resolve_path(source)?;
                let destination_path = self.resolve_path(destination)?;
                if destination_path.exists() {
                    return Err(step_error(change, "destination already exists"));
                }
                if let Some(parent) = destination_path.parent() {
                    fs::create_dir_all(parent).map_err(|error| {
                        step_error(
                            change,
                            format!("cannot create destination directory: {error}"),
                        )
                    })?;
                }
                fs::rename(source_path, destination_path)
                    .map_err(|error| step_error(change, format!("cannot move target: {error}")))
            }
        }
    }

    fn resolve_path(&self, relative: &str) -> Result<PathBuf, crate::MigrationError> {
        let path = Path::new(relative);
        if path.as_os_str().is_empty()
            || path.is_absolute()
            || path.components().any(|component| {
                matches!(
                    component,
                    Component::ParentDir | Component::RootDir | Component::Prefix(_)
                )
            })
        {
            return Err(crate::MigrationError::StepFailed(format!(
                "migration path must stay inside the working directory: {relative}"
            )));
        }
        Ok(self.work_dir.join(path))
    }

    /// 获取当前进度。
    pub fn progress(&self) -> &MigrationProgress {
        &self.progress
    }

    /// 获取所有冲突。
    pub fn conflicts(&self) -> &[MigrationConflict] {
        &self.conflicts
    }
}

fn required_value<'a>(
    value: Option<&'a str>,
    change: &ChangeRecord,
    field: &str,
) -> Result<&'a str, crate::MigrationError> {
    value.ok_or_else(|| step_error(change, format!("missing {field}")))
}

fn verify_content_hash(change: &ChangeRecord, content: &[u8]) -> Result<(), crate::MigrationError> {
    let Some(expected) = change.content_hash.as_deref() else {
        return Ok(());
    };
    let actual = format!("{:x}", Sha256::digest(content));
    if actual.eq_ignore_ascii_case(expected) {
        Ok(())
    } else {
        Err(step_error(
            change,
            format!("content hash mismatch: expected {expected}, got {actual}"),
        ))
    }
}

fn write_new_file(
    path: &Path,
    content: &[u8],
    change: &ChangeRecord,
) -> Result<(), crate::MigrationError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| step_error(change, format!("cannot create directory: {error}")))?;
    }
    fs::write(path, content)
        .map_err(|error| step_error(change, format!("cannot write target: {error}")))
}

fn atomic_replace_file(
    path: &Path,
    content: &[u8],
    change: &ChangeRecord,
) -> Result<(), crate::MigrationError> {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("migration-item");
    let temp_path = path.with_file_name(format!(".{file_name}.{}.tmp", uuid_id()));
    fs::write(&temp_path, content)
        .map_err(|error| step_error(change, format!("cannot write temporary file: {error}")))?;
    if let Err(error) = fs::rename(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(step_error(
            change,
            format!("cannot replace target atomically: {error}"),
        ));
    }
    Ok(())
}

fn step_error(change: &ChangeRecord, reason: impl std::fmt::Display) -> crate::MigrationError {
    crate::MigrationError::StepFailed(format!(
        "change {} ({:?} {}): {reason}",
        change.id, change.change_type, change.item
    ))
}

/// 迁移进度跟踪器。
#[derive(Debug, Clone, Default)]
pub struct MigrationProgress {
    /// 待应用的总变更数。
    total_changes: usize,
    /// 已应用的变更数。
    applied_changes: usize,
    /// 按类型统计的变更数。
    changes_by_type: HashMap<ChangeType, usize>,
    /// 开始时间。
    start_time: Option<Instant>,
}

impl MigrationProgress {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn start(&mut self, total: usize) {
        self.total_changes = total;
        self.start_time = Some(Instant::now());
    }

    pub fn track_change(&mut self, change: &ChangeRecord) {
        self.applied_changes += 1;
        *self.changes_by_type.entry(change.change_type).or_insert(0) += 1;
    }

    pub fn track_dry_run(&mut self, change_set: &ChangeSet) {
        self.applied_changes += change_set.change_count();
    }

    pub fn percentage(&self) -> f64 {
        if self.total_changes == 0 {
            return 100.0;
        }
        (self.applied_changes as f64 / self.total_changes as f64) * 100.0
    }

    pub fn elapsed(&self) -> Duration {
        self.start_time
            .map(|t| t.elapsed())
            .unwrap_or(Duration::ZERO)
    }

    pub fn remaining_estimate(&self) -> Duration {
        if self.applied_changes == 0 {
            return Duration::ZERO;
        }
        let elapsed = self.elapsed();
        let rate = self.applied_changes as f64 / elapsed.as_secs_f64();
        let remaining = self.total_changes - self.applied_changes;
        Duration::from_secs_f64(remaining as f64 / rate)
    }

    pub fn summary(&self) -> String {
        format!(
            "Progress: {}/{:.0}% ({}/{}) in {:?}",
            self.applied_changes,
            self.percentage(),
            self.applied_changes,
            self.total_changes,
            self.elapsed()
        )
    }
}

/// 迁移结果。
#[derive(Debug, Clone)]
pub struct MigrationResult {
    /// 已应用的变更集 ID。
    pub applied_sets: Vec<String>,
    /// 已应用的总变更数。
    pub total_changes: usize,
    /// 总耗时。
    pub duration: Duration,
    /// 已解决的冲突数。
    pub conflicts_resolved: usize,
}

impl MigrationResult {
    pub fn success_rate(&self) -> f64 {
        1.0 // All changes were successfully applied
    }

    pub fn summary(&self) -> String {
        format!(
            "Migration complete: {} sets, {} changes, {} conflicts resolved, {:?} duration",
            self.applied_sets.len(),
            self.total_changes,
            self.conflicts_resolved,
            self.duration
        )
    }
}

/// 变更差异计算器。
pub struct ChangeDiffCalculator {
    /// 哈希算法。
    hash_algorithm: HashAlgorithm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HashAlgorithm {
    Sha256,
    Blake3,
    Md5,
}

impl Default for ChangeDiffCalculator {
    fn default() -> Self {
        Self {
            hash_algorithm: HashAlgorithm::Sha256,
        }
    }
}

impl ChangeDiffCalculator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_hash_algorithm(mut self, algorithm: HashAlgorithm) -> Self {
        self.hash_algorithm = algorithm;
        self
    }

    /// 计算两个数据快照之间的变更。
    pub fn calculate_diff(
        &self,
        old_data: &BTreeMap<String, String>,
        new_data: &BTreeMap<String, String>,
    ) -> ChangeSet {
        let mut change_set = ChangeSet::new(0, 1);

        // Find added items
        for (key, value) in new_data {
            if !old_data.contains_key(key) {
                change_set.add_change(ChangeRecord::added(key, value, chrono_timestamp()));
            }
        }

        // Find deleted items
        for (key, value) in old_data {
            if !new_data.contains_key(key) {
                change_set.add_change(ChangeRecord::deleted(key, value, chrono_timestamp()));
            }
        }

        // Find modified items
        for (key, new_value) in new_data {
            if let Some(old_value) = old_data.get(key) {
                if old_value != new_value {
                    change_set.add_change(ChangeRecord::modified(
                        key,
                        old_value,
                        new_value,
                        chrono_timestamp(),
                    ));
                }
            }
        }

        change_set
    }

    /// 计算两个文件集合之间的变更。
    pub fn calculate_file_diff(
        &self,
        old_files: &HashSet<PathBuf>,
        new_files: &HashSet<PathBuf>,
    ) -> ChangeSet {
        let mut change_set = ChangeSet::new(0, 1);

        // Added files
        for path in new_files {
            if !old_files.contains(path) {
                change_set.add_change(ChangeRecord::added(
                    path.to_string_lossy(),
                    "",
                    chrono_timestamp(),
                ));
            }
        }

        // Deleted files
        for path in old_files {
            if !new_files.contains(path) {
                change_set.add_change(ChangeRecord::deleted(
                    path.to_string_lossy(),
                    "",
                    chrono_timestamp(),
                ));
            }
        }

        change_set
    }
}

// Helper functions
fn uuid_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn chrono_timestamp() -> String {
    chrono::Utc::now().to_rfc3339()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_change_record_creation() {
        let added = ChangeRecord::added("item1", "value1", "2026-01-01");
        assert_eq!(added.change_type, ChangeType::Added);
        assert_eq!(added.item, "item1");
        assert!(added.new_value.is_some());

        let modified = ChangeRecord::modified("item2", "old", "new", "2026-01-01");
        assert_eq!(modified.change_type, ChangeType::Modified);
        assert!(modified.old_value.is_some());

        let deleted = ChangeRecord::deleted("item3", "value3", "2026-01-01");
        assert_eq!(deleted.change_type, ChangeType::Deleted);
        assert!(deleted.old_value.is_some());

        let moved = ChangeRecord::moved("/old/path", "/new/path", "2026-01-01");
        assert_eq!(moved.change_type, ChangeType::Moved);
        assert!(moved.source.is_some());
    }

    #[test]
    fn test_change_set() {
        let mut cs = ChangeSet::new(1, 2);
        cs.add_change(ChangeRecord::added("a", "v1", "t1"));
        cs.add_change(ChangeRecord::modified("b", "old", "new", "t2"));

        assert_eq!(cs.change_count(), 2);
        assert_eq!(cs.changes_by_type(ChangeType::Added).len(), 1);
        assert_eq!(cs.changes_by_type(ChangeType::Modified).len(), 1);
    }

    #[test]
    fn test_change_diff_calculator() {
        let calc = ChangeDiffCalculator::new();

        let old_data: BTreeMap<String, String> = vec![
            ("a".to_string(), "1".to_string()),
            ("b".to_string(), "2".to_string()),
        ]
        .into_iter()
        .collect();

        let new_data: BTreeMap<String, String> = vec![
            ("a".to_string(), "1".to_string()),
            ("b".to_string(), "3".to_string()),
            ("c".to_string(), "4".to_string()),
        ]
        .into_iter()
        .collect();

        let diff = calc.calculate_diff(&old_data, &new_data);

        // Should have 2 changes: b modified, c added
        assert_eq!(diff.change_count(), 2);
        assert_eq!(diff.changes_by_type(ChangeType::Modified).len(), 1);
        assert_eq!(diff.changes_by_type(ChangeType::Added).len(), 1);
    }

    #[test]
    fn test_migration_progress() {
        let mut progress = MigrationProgress::new();
        progress.start(10);

        assert_eq!(progress.total_changes, 10);
        assert_eq!(progress.applied_changes, 0);

        progress.track_change(&ChangeRecord::added("test", "val", "t"));

        assert_eq!(progress.applied_changes, 1);
        assert_eq!(progress.percentage(), 10.0);
    }

    #[test]
    fn test_conflict_detection() {
        let mut executor = IncrementalMigrationExecutor::new("/tmp");

        let mut cs1 = ChangeSet::new(1, 2);
        cs1.add_change(ChangeRecord::modified("item1", "old", "new1", "t1"));

        let mut cs2 = ChangeSet::new(1, 2);
        cs2.add_change(ChangeRecord::deleted("item1", "old", "t2")); // Conflicts with modification

        executor.add_change_set(cs1);
        executor.add_change_set(cs2);

        let conflicts = executor.detect_conflicts();
        assert_eq!(conflicts, 1);
    }

    #[test]
    fn test_conflict_resolution() {
        let conflict = MigrationConflict::new(
            ChangeRecord::modified("item", "old", "new1", "t1"),
            ChangeRecord::modified("item", "old", "new2", "t2"),
        );

        assert!(!conflict.is_resolved());

        let mut resolved = conflict;
        resolved.resolve(ConflictResolution::KeepNewer);

        assert!(resolved.is_resolved());
    }

    #[test]
    fn test_migration_result() {
        let result = MigrationResult {
            applied_sets: vec!["cs1".to_string(), "cs2".to_string()],
            total_changes: 10,
            duration: Duration::from_secs(5),
            conflicts_resolved: 2,
        };

        assert_eq!(result.applied_sets.len(), 2);
        assert_eq!(result.total_changes, 10);
        assert!(result.summary().contains("2 sets"));
    }

    #[test]
    fn incremental_executor_applies_real_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("modify.txt"), "old").unwrap();
        fs::write(dir.path().join("delete.txt"), "remove me").unwrap();
        fs::write(dir.path().join("move.txt"), "move me").unwrap();
        let mut set = ChangeSet::new(1, 2);
        set.add_change(ChangeRecord::added("nested/new.txt", "created", "t"));
        set.add_change(ChangeRecord::modified("modify.txt", "old", "new", "t"));
        set.add_change(ChangeRecord::deleted("delete.txt", "remove me", "t"));
        set.add_change(ChangeRecord::moved("move.txt", "nested/moved.txt", "t"));
        let mut executor = IncrementalMigrationExecutor::new(dir.path());
        executor.add_change_set(set);

        let result = executor.execute().unwrap();

        assert_eq!(result.total_changes, 4);
        assert_eq!(
            fs::read_to_string(dir.path().join("nested/new.txt")).unwrap(),
            "created"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("modify.txt")).unwrap(),
            "new"
        );
        assert!(!dir.path().join("delete.txt").exists());
        assert!(!dir.path().join("move.txt").exists());
        assert_eq!(
            fs::read_to_string(dir.path().join("nested/moved.txt")).unwrap(),
            "move me"
        );
        assert_eq!(executor.progress().percentage(), 100.0);
    }

    #[test]
    fn incremental_executor_dry_run_never_mutates_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut set = ChangeSet::new(1, 2);
        set.add_change(ChangeRecord::added("new.txt", "created", "t"));
        let mut executor = IncrementalMigrationExecutor::new(dir.path()).with_dry_run(true);
        executor.add_change_set(set);

        executor.execute().unwrap();

        assert!(!dir.path().join("new.txt").exists());
        assert_eq!(executor.progress().percentage(), 100.0);
    }

    #[test]
    fn incremental_executor_rejects_path_escape_and_stale_content() {
        let dir = tempfile::tempdir().unwrap();
        let mut escaping = ChangeSet::new(1, 2);
        escaping.add_change(ChangeRecord::added("../escape.txt", "bad", "t"));
        let mut executor = IncrementalMigrationExecutor::new(dir.path());
        executor.add_change_set(escaping);
        assert!(
            executor
                .execute()
                .unwrap_err()
                .to_string()
                .contains("inside")
        );
        assert!(executor.applied_sets.is_empty());

        fs::write(dir.path().join("current.txt"), "actual").unwrap();
        let mut stale = ChangeSet::new(2, 3);
        stale.add_change(ChangeRecord::modified(
            "current.txt",
            "expected",
            "replacement",
            "t",
        ));
        let mut executor = IncrementalMigrationExecutor::new(dir.path());
        executor.add_change_set(stale);
        assert!(executor.execute().is_err());
        assert_eq!(
            fs::read_to_string(dir.path().join("current.txt")).unwrap(),
            "actual"
        );
    }

    #[test]
    fn incremental_executor_rejects_missing_and_circular_dependencies() {
        let dir = tempfile::tempdir().unwrap();
        let mut missing = ChangeSet::new(1, 2);
        missing.add_dependency("missing");
        let mut executor = IncrementalMigrationExecutor::new(dir.path());
        executor.add_change_set(missing);
        assert!(
            executor
                .execute()
                .unwrap_err()
                .to_string()
                .contains("unknown")
        );

        let mut first = ChangeSet::new(1, 2);
        let mut second = ChangeSet::new(2, 3);
        first.dependencies.push(second.id.clone());
        second.dependencies.push(first.id.clone());
        let mut executor = IncrementalMigrationExecutor::new(dir.path());
        executor.add_change_set(first);
        executor.add_change_set(second);
        assert!(
            executor
                .execute()
                .unwrap_err()
                .to_string()
                .contains("circular")
        );
    }
}
