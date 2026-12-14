//! Cross-process snapshot publication with per-task optimistic conflict checks.
use crate::{TaskError, TaskId, TaskManager, TaskManagerSnapshot};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Clone, Debug)]
struct Baseline {
    local: Arc<TaskManagerSnapshot>,
    durable: Arc<TaskManagerSnapshot>,
}

#[derive(Debug, Default)]
pub(crate) struct SnapshotPersistence(Mutex<BTreeMap<PathBuf, Baseline>>);

impl Clone for SnapshotPersistence {
    fn clone(&self) -> Self {
        // Independent clones are independent editors, not a shared mutable
        // baseline that could turn an old clone into an implicit deletion.
        Self(Mutex::new(
            self.0
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone(),
        ))
    }
}

fn failure(path: &Path, detail: impl std::fmt::Display) -> TaskError {
    TaskError::Storage {
        reason: format!("Task snapshot {}: {detail}", path.display()),
    }
}

fn canonical_path(path: &Path, create: bool) -> Result<PathBuf, TaskError> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if create {
        std::fs::create_dir_all(parent).map_err(|error| failure(path, error))?;
    }
    let parent = std::fs::canonicalize(parent).map_err(|error| failure(path, error))?;
    let name = path
        .file_name()
        .ok_or_else(|| failure(path, "expected a snapshot file name"))?;
    Ok(parent.join(name))
}

fn lock(path: &Path) -> Result<File, TaskError> {
    let mut name = path.as_os_str().to_os_string();
    name.push(".lock");
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(PathBuf::from(name))
        .map_err(|error| failure(path, error))?;
    // A separate, persistent lock inode remains stable across atomic renames.
    file.lock().map_err(|error| failure(path, error))?;
    Ok(file)
}

fn read(path: &Path) -> Result<Option<TaskManagerSnapshot>, TaskError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(failure(path, error)),
    };
    let snapshot = serde_json::from_slice(&bytes).map_err(|error| failure(path, error))?;
    // Preserve the established version/identity validation and duplicate-ID
    // normalization rather than treating corrupt JSON as an empty store.
    Ok(Some(TaskManager::from_snapshot(snapshot)?.snapshot()))
}

pub(crate) fn load(path: &Path) -> Result<TaskManager, TaskError> {
    let path = canonical_path(path, false)?;
    let _lock = lock(&path)?;
    let snapshot = read(&path)?.ok_or_else(|| failure(&path, "snapshot does not exist"))?;
    let manager = TaskManager::from_snapshot(snapshot.clone())?;
    manager.persistence.capture(path, snapshot)?;
    Ok(manager)
}

impl SnapshotPersistence {
    pub(crate) fn capture(
        &self,
        path: PathBuf,
        snapshot: TaskManagerSnapshot,
    ) -> Result<(), TaskError> {
        let snapshot = Arc::new(snapshot);
        self.0
            .lock()
            .map_err(|_| failure(&path, "baseline lock poisoned"))?
            .insert(
                path,
                Baseline {
                    local: snapshot.clone(),
                    durable: snapshot,
                },
            );
        Ok(())
    }

    pub(crate) fn save(&self, path: &Path, local: TaskManagerSnapshot) -> Result<(), TaskError> {
        let path = canonical_path(path, true)?;
        let mut histories = self
            .0
            .lock()
            .map_err(|_| failure(&path, "baseline lock poisoned"))?;
        let _lock = lock(&path)?;
        let disk = read(&path)?;
        let baseline = histories.get(&path);
        if disk.is_none() && baseline.is_some() {
            return Err(failure(
                &path,
                "snapshot was removed by another writer; reload before saving",
            ));
        }
        if disk.as_ref() == Some(&local) {
            let local = Arc::new(local);
            histories.insert(
                path,
                Baseline {
                    local: local.clone(),
                    durable: local,
                },
            );
            return Ok(());
        }
        let empty = TaskManager::default().snapshot();
        let previous_local = baseline.map(|state| state.local.as_ref()).unwrap_or(&empty);
        let previous_disk = baseline
            .map(|state| state.durable.as_ref())
            .unwrap_or(&empty);
        let disk = disk.unwrap_or_else(|| empty.clone());
        let merged = merge(&path, previous_local, &local, previous_disk, &disk)?;
        publish(&path, &merged)?;
        let local = Arc::new(local);
        let durable = if *local == merged {
            local.clone()
        } else {
            Arc::new(merged)
        };
        histories.insert(path, Baseline { local, durable });
        Ok(())
    }

    pub(crate) fn refresh(
        &self,
        path: &Path,
        local: TaskManagerSnapshot,
    ) -> Result<TaskManagerSnapshot, TaskError> {
        let path = canonical_path(path, true)?;
        let mut histories = self
            .0
            .lock()
            .map_err(|_| failure(&path, "baseline lock poisoned"))?;
        let _lock = lock(&path)?;
        let Some(disk) = read(&path)? else {
            return if histories.contains_key(&path) {
                Err(failure(&path, "snapshot was removed by another writer"))
            } else {
                Ok(local)
            };
        };
        let empty = TaskManager::default().snapshot();
        let baseline = histories.get(&path);
        let merged = merge(
            &path,
            baseline.map(|state| state.local.as_ref()).unwrap_or(&empty),
            &local,
            baseline
                .map(|state| state.durable.as_ref())
                .unwrap_or(&empty),
            &disk,
        )?;
        let disk = Arc::new(disk);
        // Only the actual disk version is the new baseline. Unpublished local
        // edits in `merged` remain a delta for the next save.
        histories.insert(
            path,
            Baseline {
                local: disk.clone(),
                durable: disk,
            },
        );
        Ok(merged)
    }
}

fn merge(
    path: &Path,
    before: &TaskManagerSnapshot,
    local: &TaskManagerSnapshot,
    known_disk: &TaskManagerSnapshot,
    disk: &TaskManagerSnapshot,
) -> Result<TaskManagerSnapshot, TaskError> {
    let map = |snapshot: &TaskManagerSnapshot| {
        snapshot
            .tasks
            .iter()
            .map(|task| (task.id.clone(), task.clone()))
            .collect::<BTreeMap<_, _>>()
    };
    let before_tasks = map(before);
    let local_tasks = map(local);
    let known_tasks = map(known_disk);
    let mut tasks = map(disk);
    let changed = before_tasks
        .keys()
        .chain(local_tasks.keys())
        .cloned()
        .collect::<BTreeSet<TaskId>>();
    for id in changed {
        if before_tasks.get(&id) == local_tasks.get(&id) {
            continue;
        }
        if tasks.get(&id) != known_tasks.get(&id) {
            return Err(failure(
                path,
                format!(
                    "task {} changed in another writer; reload before retrying",
                    id.as_str()
                ),
            ));
        }
        match local_tasks.get(&id) {
            Some(task) => {
                tasks.insert(id, task.clone());
            }
            None => {
                tasks.remove(&id);
            }
        }
    }
    for id in before_tasks
        .keys()
        .filter(|id| !local_tasks.contains_key(*id))
    {
        if tasks
            .values()
            .any(|task| task.depends_on.contains(id) || task.blocks.contains(id))
        {
            return Err(failure(
                path,
                format!(
                    "task {} has concurrently added references; reload before deleting",
                    id.as_str()
                ),
            ));
        }
    }
    let counter = |old: u64, new: u64, durable: u64| -> Result<u64, TaskError> {
        if new >= old {
            Ok(durable.saturating_add(new - old))
        } else {
            durable.checked_sub(old - new).ok_or_else(|| {
                failure(path, "counter rollback conflicts with the durable snapshot")
            })
        }
    };
    Ok(TaskManagerSnapshot {
        version: 1,
        tasks: tasks.into_values().collect(),
        total_created: counter(
            before.total_created,
            local.total_created,
            disk.total_created,
        )?,
        total_completed: counter(
            before.total_completed,
            local.total_completed,
            disk.total_completed,
        )?,
        total_failed: counter(before.total_failed, local.total_failed, disk.total_failed)?,
    })
}

fn publish(path: &Path, snapshot: &TaskManagerSnapshot) -> Result<(), TaskError> {
    static GENERATION: AtomicU64 = AtomicU64::new(0);
    let mut name = path.as_os_str().to_os_string();
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| failure(path, error))?
        .as_nanos();
    name.push(format!(
        ".tmp-{}-{timestamp}-{}",
        std::process::id(),
        GENERATION.fetch_add(1, Ordering::Relaxed)
    ));
    let temporary = PathBuf::from(name);
    let json = serde_json::to_vec_pretty(snapshot).map_err(|error| failure(path, error))?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|error| failure(path, error))?;
    let result = (|| -> io::Result<()> {
        file.write_all(&json)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, path)?;
        #[cfg(unix)]
        File::open(path.parent().unwrap_or(Path::new(".")))?.sync_all()?;
        Ok(())
    })();
    if let Err(error) = result {
        let _ = std::fs::remove_file(&temporary);
        return Err(failure(path, error));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TaskKind;

    struct Directory(PathBuf);
    impl Directory {
        fn new() -> Self {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "poem-task-concurrent-{}-{stamp}",
                std::process::id()
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn snapshot(&self) -> PathBuf {
            self.0.join("tasks.json")
        }
    }
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn add(manager: &mut TaskManager, id: &str) {
        manager
            .create(TaskId::new(id).unwrap(), id, TaskKind::Shell, false)
            .unwrap();
    }

    #[test]
    fn disjoint_writes_merge_repeatedly_and_preserve_counters() {
        let temp = Directory::new();
        let path = temp.snapshot();
        let mut first = TaskManager::default();
        add(&mut first, "first");
        first.save_snapshot(&path).unwrap();
        let mut second = TaskManager::load_snapshot(&path).unwrap();
        add(&mut first, "third");
        first.save_snapshot(&path).unwrap();
        add(&mut second, "second");
        second.save_snapshot(&path).unwrap();
        add(&mut first, "fourth");
        first.save_snapshot(&path).unwrap();
        let disk = TaskManager::load_snapshot(&path).unwrap().snapshot();
        assert_eq!(disk.tasks.len(), 4);
        assert_eq!(disk.total_created, 4);
        // A subsequent unchanged stale view must not delete foreign tasks or
        // add counters a second time.
        second.save_snapshot(&path).unwrap();
        assert_eq!(TaskManager::load_snapshot(&path).unwrap().snapshot(), disk);
        add(&mut second, "unsaved");
        second.refresh_snapshot(&path).unwrap();
        assert_eq!(second.list().len(), 5);
        assert_eq!(TaskManager::load_snapshot(&path).unwrap().snapshot(), disk);
        second.save_snapshot(&path).unwrap();
        let disk = TaskManager::load_snapshot(&path).unwrap().snapshot();
        assert_eq!(disk.total_created, 5);
        assert_eq!(disk.tasks.len(), 5);
    }

    #[test]
    fn same_task_conflicts_preserve_disk_and_cloned_editors_are_independent() {
        let temp = Directory::new();
        let path = temp.snapshot();
        let mut first = TaskManager::default();
        add(&mut first, "shared");
        first.save_snapshot(&path).unwrap();
        let mut second = first.clone();
        let id = TaskId::new("shared").unwrap();
        first.append_output(&id, "newer", "").unwrap();
        first.save_snapshot(&path).unwrap();
        second.append_output(&id, "stale", "").unwrap();
        let before = std::fs::read(&path).unwrap();
        let error = second.save_snapshot(&path).unwrap_err();
        assert!(
            matches!(&error, TaskError::Storage { reason } if reason.contains("changed in another writer")),
            "{error:?}"
        );
        assert!(error.to_string().contains("reload before retrying"));
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn compensating_rollback_preserves_foreign_tasks_and_deleted_store_is_not_resurrected() {
        let temp = Directory::new();
        let path = temp.snapshot();
        let mut first = TaskManager::default();
        add(&mut first, "old");
        first.save_snapshot(&path).unwrap();
        let previous = first.clone();
        add(&mut first, "rollback");
        first.save_snapshot(&path).unwrap();
        let mut second = TaskManager::load_snapshot(&path).unwrap();
        add(&mut second, "foreign");
        second.save_snapshot(&path).unwrap();
        first.restore_memory(previous);
        first.save_snapshot(&path).unwrap();
        let disk = TaskManager::load_snapshot(&path).unwrap().snapshot();
        assert_eq!(
            disk.tasks
                .iter()
                .map(|task| task.id.as_str())
                .collect::<Vec<_>>(),
            vec!["foreign", "old"]
        );
        assert_eq!(disk.total_created, 2);
        std::fs::remove_file(&path).unwrap();
        assert!(first.save_snapshot(&path).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn process_writers_preserve_each_others_new_tasks() {
        const PATH_ENV: &str = "POEM_SNAPSHOT_REGRESSION_PATH";
        if let Some(path) = std::env::var_os(PATH_ENV) {
            let id = std::env::var("POEM_SNAPSHOT_REGRESSION_ID").unwrap();
            let mut manager = TaskManager::default();
            add(&mut manager, &id);
            manager.save_snapshot(Path::new(&path)).unwrap();
            return;
        }
        let temp = Directory::new();
        let path = temp.snapshot();
        let spawn = |id| {
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "snapshot_persistence::tests::process_writers_preserve_each_others_new_tasks",
                ])
                .env(PATH_ENV, &path)
                .env("POEM_SNAPSHOT_REGRESSION_ID", id)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        };
        let first = spawn("first");
        let second = spawn("second");
        for child in [first, second] {
            let output = child.wait_with_output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let snapshot = TaskManager::load_snapshot(&path).unwrap().snapshot();
        assert_eq!(snapshot.tasks.len(), 2);
        assert_eq!(snapshot.total_created, 2);
    }
}
