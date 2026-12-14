use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DurableTaskStatus {
    Queued,
    Leased,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurableTask {
    pub id: String,
    pub kind: String,
    pub payload: serde_json::Value,
    pub status: DurableTaskStatus,
    pub attempts: u32,
    pub lease_token: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum DurableSchedulerError {
    #[error("invalid scheduler task: {0}")]
    Invalid(String),
    #[error("scheduler persistence failed: {0}")]
    Io(#[from] io::Error),
    #[error("scheduler serialization failed: {0}")]
    Json(#[from] serde_json::Error),
    #[error("remote scheduler backend unsupported: {0}")]
    UnsupportedRemote(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Snapshot {
    version: u8,
    paused: bool,
    tasks: Vec<DurableTask>,
}

#[derive(Clone)]
pub struct DurableScheduler {
    path: PathBuf,
    snapshot: Snapshot,
}

impl DurableScheduler {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, DurableSchedulerError> {
        let path = path.as_ref().to_path_buf();
        let snapshot = if path.is_file() {
            serde_json::from_slice(&fs::read(&path)?)?
        } else {
            Snapshot {
                version: 1,
                paused: false,
                tasks: Vec::new(),
            }
        };
        if snapshot.version != 1 {
            return Err(DurableSchedulerError::Invalid(
                "unsupported snapshot version".into(),
            ));
        }
        Ok(Self { path, snapshot })
    }
    pub fn enqueue(&mut self, task: DurableTask) -> Result<bool, DurableSchedulerError> {
        if task.id.trim().is_empty() || task.kind.trim().is_empty() {
            return Err(DurableSchedulerError::Invalid(
                "task id and kind are required".into(),
            ));
        }
        if self
            .snapshot
            .tasks
            .iter()
            .any(|item| item.id == task.id && item.status != DurableTaskStatus::Cancelled)
        {
            return Ok(false);
        }
        self.snapshot.tasks.push(DurableTask {
            status: DurableTaskStatus::Queued,
            attempts: task.attempts,
            lease_token: None,
            ..task
        });
        self.persist()?;
        Ok(true)
    }
    pub fn pause(&mut self) -> Result<(), DurableSchedulerError> {
        self.snapshot.paused = true;
        self.persist()
    }
    pub fn resume(&mut self) -> Result<(), DurableSchedulerError> {
        self.snapshot.paused = false;
        self.persist()
    }
    pub fn claim(
        &mut self,
        lease: impl Into<String>,
        limit: usize,
    ) -> Result<Vec<DurableTask>, DurableSchedulerError> {
        if self.snapshot.paused {
            return Ok(Vec::new());
        }
        let token = lease.into();
        let mut result = Vec::new();
        for task in &mut self.snapshot.tasks {
            if result.len() >= limit {
                break;
            }
            if task.status == DurableTaskStatus::Queued {
                task.status = DurableTaskStatus::Leased;
                task.attempts = task.attempts.saturating_add(1);
                task.lease_token = Some(token.clone());
                result.push(task.clone());
            }
        }
        if !result.is_empty() {
            self.persist()?;
        }
        Ok(result)
    }
    pub fn ack(&mut self, id: &str, lease: &str) -> Result<bool, DurableSchedulerError> {
        self.transition(id, lease, DurableTaskStatus::Succeeded, None)
    }
    pub fn fail(
        &mut self,
        id: &str,
        lease: &str,
        error: impl Into<String>,
        retry: bool,
    ) -> Result<bool, DurableSchedulerError> {
        self.transition(
            id,
            lease,
            if retry {
                DurableTaskStatus::Queued
            } else {
                DurableTaskStatus::Failed
            },
            Some(error.into()),
        )
    }
    pub fn cancel(&mut self, id: &str) -> Result<bool, DurableSchedulerError> {
        if let Some(task) = self.snapshot.tasks.iter_mut().find(|task| task.id == id) {
            task.status = DurableTaskStatus::Cancelled;
            task.lease_token = None;
            self.persist()?;
            return Ok(true);
        }
        Ok(false)
    }
    pub fn tasks(&self) -> &[DurableTask] {
        &self.snapshot.tasks
    }
    pub fn require_remote_backend(name: &str) -> Result<(), DurableSchedulerError> {
        Err(DurableSchedulerError::UnsupportedRemote(name.into()))
    }
    fn transition(
        &mut self,
        id: &str,
        lease: &str,
        status: DurableTaskStatus,
        error: Option<String>,
    ) -> Result<bool, DurableSchedulerError> {
        let Some(task) = self.snapshot.tasks.iter_mut().find(|task| task.id == id) else {
            return Ok(false);
        };
        if task.status != DurableTaskStatus::Leased || task.lease_token.as_deref() != Some(lease) {
            return Ok(false);
        }
        task.status = status;
        task.lease_token = None;
        task.last_error = error;
        self.persist()?;
        Ok(true)
    }
    fn persist(&self) -> Result<(), DurableSchedulerError> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(&self.snapshot)?)?;
        fs::rename(tmp, &self.path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    #[test]
    fn durable_lifecycle_survives_reload() {
        let d = tempdir().unwrap();
        let p = d.path().join("scheduler.json");
        let mut q = DurableScheduler::open(&p).unwrap();
        assert!(
            q.enqueue(DurableTask {
                id: "t1".into(),
                kind: "memory_extract".into(),
                payload: serde_json::json!({"x":1}),
                status: DurableTaskStatus::Queued,
                attempts: 0,
                lease_token: None,
                last_error: None
            })
            .unwrap()
        );
        assert!(
            !q.enqueue(DurableTask {
                id: "t1".into(),
                kind: "memory_extract".into(),
                payload: serde_json::json!({}),
                status: DurableTaskStatus::Queued,
                attempts: 0,
                lease_token: None,
                last_error: None
            })
            .unwrap()
        );
        let claimed = q.claim("lease", 1).unwrap();
        assert_eq!(claimed.len(), 1);
        assert!(q.ack("t1", "lease").unwrap());
        let r = DurableScheduler::open(&p).unwrap();
        assert_eq!(r.tasks()[0].status, DurableTaskStatus::Succeeded);
    }
    #[test]
    fn pause_retry_cancel_and_remote_errors_are_explicit() {
        let d = tempdir().unwrap();
        let p = d.path().join("scheduler.json");
        let mut q = DurableScheduler::open(&p).unwrap();
        q.pause().unwrap();
        assert!(q.claim("l", 1).unwrap().is_empty());
        q.resume().unwrap();
        q.enqueue(DurableTask {
            id: "t".into(),
            kind: "x".into(),
            payload: serde_json::Value::Null,
            status: DurableTaskStatus::Queued,
            attempts: 0,
            lease_token: None,
            last_error: None,
        })
        .unwrap();
        q.claim("l", 1).unwrap();
        assert!(q.fail("t", "l", "temporary", true).unwrap());
        assert_eq!(q.tasks()[0].status, DurableTaskStatus::Queued);
        assert!(q.cancel("t").unwrap());
        assert!(DurableScheduler::require_remote_backend("redis").is_err());
    }
}
