//! MemReorganizeMessageHandler: resolve requested nodes, then remove/refresh.
use crate::{memos_dispatcher::MessageHandler, memos_scheduler::ScheduleMessageItem};
pub trait MemOrganizeServices: Send + Sync {
    fn existing(&self, task: &ScheduleMessageItem, id: &str) -> Result<bool, String>;
    fn remove_and_refresh(&self, task: &ScheduleMessageItem) -> Result<serde_json::Value, String>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    #[derive(Default)]
    struct Services {
        reads: AtomicUsize,
        refreshes: AtomicUsize,
    }
    impl MemOrganizeServices for Services {
        fn existing(&self, _: &ScheduleMessageItem, id: &str) -> Result<bool, String> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            if id == "fail" {
                return Err("storage unavailable".into());
            }
            Ok(id != "missing")
        }
        fn remove_and_refresh(&self, _: &ScheduleMessageItem) -> Result<serde_json::Value, String> {
            self.refreshes.fetch_add(1, Ordering::SeqCst);
            Ok(serde_json::json!({"counts_after":{"LongTermMemory":1}}))
        }
    }
    fn task(id: &str, content: &str) -> ScheduleMessageItem {
        serde_json::from_value(serde_json::json!({"item_id":id,"user_id":"root","mem_cube_id":"cube","session_id":"session","label":"mem_organize","content":content})).unwrap()
    }
    #[test]
    fn malformed_batch_fails_before_reads_and_missing_only_skips_refresh() {
        let services = Arc::new(Services::default());
        let handler = MemOrganizeHandler::new(services.clone());
        assert!(
            handler
                .handle(&[task("valid", "[\"found\"]"), task("malformed", "[1]")])
                .is_err()
        );
        assert_eq!(services.reads.load(Ordering::SeqCst), 0);
        let output = handler
            .handle(&[
                task("missing", "[\"missing\",\"missing\"]"),
                task("empty", "[]"),
            ])
            .unwrap();
        assert_eq!(services.reads.load(Ordering::SeqCst), 1);
        assert_eq!(services.refreshes.load(Ordering::SeqCst), 0);
        assert!(output[0]["refresh"].is_null());
    }
    #[test]
    fn failed_task_does_not_abandon_siblings_or_hide_failure() {
        let services = Arc::new(Services::default());
        let handler = MemOrganizeHandler::new(services.clone());
        let tasks = (0..17)
            .map(|index| {
                task(
                    &format!("task-{index}"),
                    if index == 8 {
                        "[\"fail\"]"
                    } else {
                        "[\"found\",\"found\"]"
                    },
                )
            })
            .collect::<Vec<_>>();
        let error = handler.handle(&tasks).unwrap_err();
        assert!(error.contains("task-8: storage unavailable"));
        assert_eq!(services.reads.load(Ordering::SeqCst), 17);
        assert_eq!(services.refreshes.load(Ordering::SeqCst), 16);
    }
}
pub struct MemOrganizeHandler {
    services: std::sync::Arc<dyn MemOrganizeServices>,
}
impl MemOrganizeHandler {
    pub fn new(services: std::sync::Arc<dyn MemOrganizeServices>) -> Self {
        Self { services }
    }
    fn ids(task: &ScheduleMessageItem) -> Result<Vec<String>, String> {
        task.validate()?;
        if task.label != "mem_organize" {
            return Err("organizer received another task label".into());
        }
        let ids: Vec<String> = serde_json::from_str(&task.content)
            .map_err(|error| format!("invalid organizer IDs: {error}"))?;
        if ids.iter().any(|id| id.trim().is_empty()) {
            return Err("organizer memory ID is empty".into());
        }
        Ok(ids)
    }
    fn process(
        &self,
        task: &ScheduleMessageItem,
        ids: &[String],
    ) -> Result<serde_json::Value, String> {
        let mut found = Vec::new();
        let mut missing = Vec::new();
        for id in ids.iter().collect::<std::collections::BTreeSet<_>>() {
            if self.services.existing(task, id)? {
                found.push(id);
            } else {
                missing.push(id);
            }
        }
        let refresh = if found.is_empty() {
            serde_json::Value::Null
        } else {
            self.services.remove_and_refresh(task)?
        };
        // A cleanup is not evidence of a merge. Merge events require actual
        // MERGED_TO edges and the eventual graph reorganizer implementation.
        Ok(
            serde_json::json!({"item_id":task.item_id,"existing_ids":found,"missing_ids":missing,"refresh":refresh}),
        )
    }
}
impl MessageHandler for MemOrganizeHandler {
    fn handle(&self, tasks: &[ScheduleMessageItem]) -> Result<serde_json::Value, String> {
        let inputs = tasks.iter().map(Self::ids).collect::<Result<Vec<_>, _>>()?;
        let mut output = Vec::new();
        let mut errors = Vec::new();
        for chunk in (0..tasks.len()).collect::<Vec<_>>().chunks(8) {
            let results = std::thread::scope(|scope| {
                let workers = chunk
                    .iter()
                    .map(|&index| {
                        let inputs = &inputs;
                        scope.spawn(move || {
                            (
                                index,
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    self.process(&tasks[index], &inputs[index])
                                }))
                                .unwrap_or_else(|_| Err("organizer service panicked".into())),
                            )
                        })
                    })
                    .collect::<Vec<_>>();
                workers
                    .into_iter()
                    .map(|worker| worker.join().expect("organizer catches service panics"))
                    .collect::<Vec<_>>()
            });
            for (index, result) in results {
                match result {
                    Ok(value) => output.push(value),
                    Err(error) => errors.push(format!("{}: {error}", tasks[index].item_id)),
                }
            }
        }
        if !errors.is_empty() {
            return Err(format!("organizer batch failed: {}", errors.join("; ")));
        }
        Ok(serde_json::json!(output))
    }
}
