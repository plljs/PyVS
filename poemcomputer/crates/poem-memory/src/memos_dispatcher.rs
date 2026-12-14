//! Native bounded scheduler dispatch with grouped handlers and explicit task tracking.
use crate::{
    memos_local_queue::SchedulerLocalQueue,
    memos_scheduler::{RunningTaskItem, ScheduleMessageItem},
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub trait TaskTracker: Send + Sync {
    fn submitted(&self, message: &ScheduleMessageItem) -> Result<(), String>;
    fn started(&self, message: &ScheduleMessageItem) -> Result<(), String>;
    fn completed(&self, message: &ScheduleMessageItem) -> Result<(), String>;
    fn failed(&self, message: &ScheduleMessageItem, error: &str) -> Result<(), String>;
}
pub trait MessageHandler: Send + Sync {
    fn handle(&self, messages: &[ScheduleMessageItem]) -> Result<Value, String>;
    /// Authoritative terminal cancellations, independent of model/error text.
    fn cancelled_tasks(&self, _messages: &[ScheduleMessageItem]) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
}
impl<F> MessageHandler for F
where
    F: Fn(&[ScheduleMessageItem]) -> Result<Value, String> + Send + Sync,
{
    fn handle(&self, messages: &[ScheduleMessageItem]) -> Result<Value, String> {
        self(messages)
    }
}
pub struct SchedulerDispatcher {
    queue: Arc<SchedulerLocalQueue>,
    tracker: Arc<dyn TaskTracker>,
    handlers: BTreeMap<String, Arc<dyn MessageHandler>>,
    max_workers: usize,
    stopped: AtomicBool,
}
impl SchedulerDispatcher {
    pub fn new(
        queue: Arc<SchedulerLocalQueue>,
        tracker: Arc<dyn TaskTracker>,
        max_workers: usize,
    ) -> Result<Self, String> {
        if max_workers == 0 {
            return Err("dispatcher worker count must be positive".into());
        }
        Ok(Self {
            queue,
            tracker,
            handlers: BTreeMap::new(),
            max_workers,
            stopped: AtomicBool::new(false),
        })
    }
    pub fn register(
        &mut self,
        label: String,
        handler: Arc<dyn MessageHandler>,
    ) -> Result<(), String> {
        if label.is_empty() || self.handlers.contains_key(&label) {
            return Err("empty or duplicate handler label".into());
        }
        self.handlers.insert(label, handler);
        Ok(())
    }
    pub fn enqueue(&self, message: ScheduleMessageItem) -> Result<(), String> {
        if self.stopped.load(Ordering::Acquire) {
            return Err("dispatcher stopped".into());
        }
        message.validate()?;
        if !self.handlers.contains_key(&message.label) {
            return Err(format!("no handler registered for {}", message.label));
        }
        self.tracker.submitted(&message)?;
        if let Some(dropped) = self.queue.put(message).map_err(|error| error.to_string())? {
            self.tracker
                .failed(&dropped, "local queue capacity exceeded")?;
        }
        Ok(())
    }
    fn execute(&self, messages: Vec<ScheduleMessageItem>) -> Result<RunningTaskItem, String> {
        let first = &messages[0];
        let mut task:RunningTaskItem=serde_json::from_value(serde_json::json!({"user_id":first.user_id,"mem_cube_id":first.mem_cube_id,"task_info":first.content,"task_name":first.label,"messages":messages})).map_err(|error|error.to_string())?;
        task.validate()?;
        let result = (|| {
            if self.stopped.load(Ordering::Acquire) {
                return Err("dispatcher stopped before execution".into());
            }
            for message in &messages {
                self.tracker.started(message)?;
            }
            let handler = self
                .handlers
                .get(&first.label)
                .ok_or_else(|| "handler unavailable".to_string())?;
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler.handle(&messages)))
                .unwrap_or_else(|_| Err("scheduler handler panicked".into()))
        })();
        match result {
            Ok(result) => {
                for message in &messages {
                    self.tracker.completed(message)?;
                }
                task.mark_completed(Some(result), chrono::Utc::now());
            }
            Err(error) => {
                for message in &messages {
                    self.tracker.failed(message, &error)?;
                }
                task.mark_failed(error, chrono::Utc::now());
            }
        }
        Ok(task)
    }
    /// Batch groups never mix users, cubes or labels. Scoped workers join before returning.
    pub fn dispatch_once(&self, batch: usize) -> Result<Vec<RunningTaskItem>, String> {
        if self.stopped.load(Ordering::Acquire) {
            return Err("dispatcher stopped".into());
        }
        let messages = self
            .queue
            .get_messages(batch)
            .map_err(|error| error.to_string())?;
        let mut groups: BTreeMap<(String, String, String), Vec<ScheduleMessageItem>> =
            BTreeMap::new();
        for message in messages {
            groups
                .entry((
                    message.user_id.clone(),
                    message.mem_cube_id.clone(),
                    message.label.clone(),
                ))
                .or_default()
                .push(message);
        }
        let policy =
            crate::memos_scheduler_orchestrator::SchedulerOrchestrator::registered_defaults();
        let mut groups = groups.into_iter().collect::<Vec<_>>();
        groups.sort_by(
            |((left_user, left_cube, left_label), _),
             ((right_user, right_cube, right_label), _)| {
                policy
                    .get_task_priority(left_label)
                    .cmp(&policy.get_task_priority(right_label))
                    .then_with(|| {
                        (left_user, left_cube, left_label).cmp(&(
                            right_user,
                            right_cube,
                            right_label,
                        ))
                    })
            },
        );
        let mut groups = groups.into_iter().map(|(_, messages)| messages);
        let mut results = Vec::new();
        loop {
            let chunk: Vec<_> = groups.by_ref().take(self.max_workers).collect();
            if chunk.is_empty() {
                break;
            }
            let completed = std::thread::scope(|scope| {
                let workers: Vec<_> = chunk
                    .into_iter()
                    .map(|messages| scope.spawn(move || self.execute(messages)))
                    .collect();
                workers
                    .into_iter()
                    .map(|worker| {
                        worker
                            .join()
                            .unwrap_or_else(|_| Err("dispatcher worker panicked".into()))
                    })
                    .collect::<Vec<_>>()
            });
            for task in completed {
                results.push(task?);
            }
        }
        Ok(results)
    }
    /// Persistent in-process worker loop; callbacks see completed/failed task results.
    /// No polling thread or unbounded result accumulation. stop() wakes idle waits.
    pub fn run(
        &self,
        batch: usize,
        mut on_tasks: impl FnMut(&[RunningTaskItem]) -> Result<(), String>,
    ) -> Result<(), String> {
        if batch == 0 {
            return Err("dispatcher batch size must be positive".into());
        }
        while !self.stopped.load(Ordering::Acquire) {
            if !self
                .queue
                .wait_for_messages()
                .map_err(|error| error.to_string())?
            {
                break;
            }
            if self.stopped.load(Ordering::Acquire) {
                break;
            }
            match self.dispatch_once(batch) {
                Ok(tasks) => {
                    if !tasks.is_empty() {
                        on_tasks(&tasks)?;
                    }
                }
                Err(error)
                    if error == "dispatcher stopped" && self.stopped.load(Ordering::Acquire) =>
                {
                    break;
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
    /// Running handlers finish cooperatively; queued work remains readable for recovery.
    pub fn stop(&self) -> Result<(), String> {
        self.stopped.store(true, Ordering::Release);
        self.queue.close().map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    #[derive(Default)]
    struct Tracker(Mutex<BTreeMap<String, String>>);
    impl TaskTracker for Tracker {
        fn submitted(&self, m: &ScheduleMessageItem) -> Result<(), String> {
            self.0
                .lock()
                .unwrap()
                .insert(m.item_id.clone(), "waiting".into());
            Ok(())
        }
        fn started(&self, m: &ScheduleMessageItem) -> Result<(), String> {
            self.0
                .lock()
                .unwrap()
                .insert(m.item_id.clone(), "in_progress".into());
            Ok(())
        }
        fn completed(&self, m: &ScheduleMessageItem) -> Result<(), String> {
            self.0
                .lock()
                .unwrap()
                .insert(m.item_id.clone(), "completed".into());
            Ok(())
        }
        fn failed(&self, m: &ScheduleMessageItem, _: &str) -> Result<(), String> {
            self.0
                .lock()
                .unwrap()
                .insert(m.item_id.clone(), "failed".into());
            Ok(())
        }
    }
    fn message(user: &str, label: &str, content: &str) -> ScheduleMessageItem {
        serde_json::from_value(serde_json::json!({"user_id":user,"mem_cube_id":"cube","label":label,"content":content})).unwrap()
    }
    #[test]
    fn dispatch_groups_real_memory_writes_and_tracks_failure_and_shutdown() {
        let queue = Arc::new(SchedulerLocalQueue::new(2, Some("test".into())));
        let tracker = Arc::new(Tracker::default());
        let mut dispatcher = SchedulerDispatcher::new(queue, tracker.clone(), 2).unwrap();
        let memory = Arc::new(Mutex::new(crate::memos::NaiveTextMemory::default()));
        let writes = memory.clone();
        dispatcher
            .register(
                "store".into(),
                Arc::new(move |messages: &[ScheduleMessageItem]| {
                    assert!(messages.iter().all(|m| m.user_id == messages[0].user_id));
                    writes.lock().unwrap().add(
                        messages
                            .iter()
                            .map(|m| crate::memos::TextualMemoryItem::new(m.content.clone())),
                    )?;
                    Ok(serde_json::json!(messages.len()))
                }),
            )
            .unwrap();
        dispatcher
            .register(
                "fail".into(),
                Arc::new(|_: &[ScheduleMessageItem]| Err("intentional failure".into())),
            )
            .unwrap();
        let dropped = message("alice", "store", "old");
        let dropped_id = dropped.item_id.clone();
        dispatcher.enqueue(dropped).unwrap();
        for content in ["one", "two"] {
            dispatcher
                .enqueue(message("alice", "store", content))
                .unwrap();
        }
        dispatcher
            .enqueue(message("bob", "store", "three"))
            .unwrap();
        dispatcher
            .enqueue(message("alice", "fail", "failure"))
            .unwrap();
        assert!(
            dispatcher
                .enqueue(message("alice", "unknown", "bad"))
                .is_err()
        );
        let tasks = dispatcher.dispatch_once(10).unwrap();
        assert_eq!(tasks.len(), 3);
        assert_eq!(
            tasks.iter().filter(|task| task.status == "failed").count(),
            1
        );
        assert_eq!(memory.lock().unwrap().get_all().len(), 3);
        assert_eq!(tracker.0.lock().unwrap()[&dropped_id], "failed");
        dispatcher.stop().unwrap();
        assert!(
            dispatcher
                .enqueue(message("alice", "store", "late"))
                .is_err()
        );
        assert!(dispatcher.dispatch_once(10).is_err());
    }
    #[test]
    fn background_loop_wakes_handles_followups_and_stops_idle() {
        let queue = Arc::new(SchedulerLocalQueue::new(0, Some("background".into())));
        let tracker = Arc::new(Tracker::default());
        let mut dispatcher = SchedulerDispatcher::new(queue.clone(), tracker.clone(), 2).unwrap();
        let followups = queue.clone();
        dispatcher
            .register(
                "first".into(),
                Arc::new(move |_: &[ScheduleMessageItem]| {
                    followups
                        .put(message("alice", "second", "followup"))
                        .map_err(|error| error.to_string())?;
                    Ok(Value::Null)
                }),
            )
            .unwrap();
        dispatcher
            .register(
                "second".into(),
                Arc::new(|_: &[ScheduleMessageItem]| Ok(serde_json::json!("handled"))),
            )
            .unwrap();
        let dispatcher = Arc::new(dispatcher);
        let running = dispatcher.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            running.run(10, |tasks| {
                for task in tasks {
                    tx.send(task.task_name.clone())
                        .map_err(|error| error.to_string())?;
                }
                Ok(())
            })
        });
        dispatcher
            .enqueue(message("alice", "first", "start"))
            .unwrap();
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap(),
            "first"
        );
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap(),
            "second"
        );
        dispatcher.stop().unwrap();
        worker.join().unwrap().unwrap();
        assert!(queue.empty().unwrap());
        assert!(dispatcher.run(0, |_| Ok(())).is_err());
    }
    #[test]
    fn background_stop_finishes_running_handler_and_retains_waiting_work() {
        let queue = Arc::new(SchedulerLocalQueue::new(0, Some("shutdown".into())));
        let tracker = Arc::new(Tracker::default());
        let mut dispatcher = SchedulerDispatcher::new(queue.clone(), tracker.clone(), 1).unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        dispatcher
            .register(
                "slow".into(),
                Arc::new(move |_: &[ScheduleMessageItem]| {
                    entered_tx.send(()).unwrap();
                    release_rx.lock().unwrap().recv().unwrap();
                    Ok(Value::Null)
                }),
            )
            .unwrap();
        let dispatcher = Arc::new(dispatcher);
        let running = dispatcher.clone();
        let first = message("alice", "slow", "first");
        let first_id = first.item_id.clone();
        dispatcher.enqueue(first).unwrap();
        let worker = std::thread::spawn(move || running.run(1, |_| Ok(())));
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        let waiting = message("alice", "slow", "waiting");
        let waiting_id = waiting.item_id.clone();
        dispatcher.enqueue(waiting).unwrap();
        dispatcher.stop().unwrap();
        release_tx.send(()).unwrap();
        worker.join().unwrap().unwrap();
        assert_eq!(tracker.0.lock().unwrap()[&first_id], "completed");
        assert_eq!(tracker.0.lock().unwrap()[&waiting_id], "waiting");
        assert_eq!(queue.get_messages(10).unwrap()[0].item_id, waiting_id);
    }
}
