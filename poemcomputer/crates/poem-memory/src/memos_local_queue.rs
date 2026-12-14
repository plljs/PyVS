//! Thread-safe native SchedulerLocalQueue. Each user/cube/label stream is FIFO.
use crate::memos_scheduler::ScheduleMessageItem;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum QueueError {
    #[error("scheduler queue is closed")]
    Closed,
    #[error("scheduler queue wait timed out")]
    Empty,
    #[error("scheduler queue lock was poisoned")]
    Poisoned,
    #[error("invalid scheduler message: {0}")]
    Invalid(String),
}
#[derive(Default)]
struct State {
    streams: BTreeMap<String, VecDeque<ScheduleMessageItem>>,
    order: Vec<String>,
    closed: bool,
}
pub struct SchedulerLocalQueue {
    prefix: String,
    maxsize: usize,
    state: Mutex<State>,
    changed: Condvar,
}
impl SchedulerLocalQueue {
    pub fn new(maxsize: usize, prefix: Option<String>) -> Self {
        Self {
            prefix: prefix.unwrap_or_else(|| {
                std::env::var("MEMSCHEDULER_STREAM_KEY_PREFIX")
                    .unwrap_or_else(|_| "scheduler:messages:stream:v2.0".into())
            }),
            maxsize,
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
        }
    }
    pub fn stream_key(&self, user: &str, cube: &str, label: &str) -> String {
        format!("{}:{user}:{cube}:{label}", self.prefix)
    }
    /// Auto-drop oldest at capacity. The caller receives discarded work for status tracking.
    /// Blocking put arguments are unnecessary: automatic dropping always makes room.
    pub fn put(
        &self,
        mut message: ScheduleMessageItem,
    ) -> Result<Option<ScheduleMessageItem>, QueueError> {
        message.validate().map_err(QueueError::Invalid)?;
        let key = self.stream_key(&message.user_id, &message.mem_cube_id, &message.label);
        message.stream_key = key.clone();
        let mut state = self.state.lock().map_err(|_| QueueError::Poisoned)?;
        if state.closed {
            return Err(QueueError::Closed);
        }
        if !state.streams.contains_key(&key) {
            state.order.push(key.clone());
        }
        let queue = state.streams.entry(key).or_default();
        let dropped = if self.maxsize > 0 && queue.len() >= self.maxsize {
            queue.pop_front()
        } else {
            None
        };
        queue.push_back(message);
        drop(state);
        self.changed.notify_all();
        Ok(dropped)
    }
    /// A missing stream returns immediately. Blocking batch fetch waits per item like upstream.
    pub fn get(
        &self,
        key: &str,
        block: bool,
        timeout: Option<Duration>,
        batch_size: Option<usize>,
    ) -> Result<Vec<ScheduleMessageItem>, QueueError> {
        let count = batch_size.unwrap_or(1);
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut state = self.state.lock().map_err(|_| QueueError::Poisoned)?;
        if !state.streams.contains_key(key) {
            return Ok(Vec::new());
        }
        let mut result = Vec::new();
        for _ in 0..count {
            let start = Instant::now();
            loop {
                if let Some(item) = state.streams.get_mut(key).and_then(VecDeque::pop_front) {
                    result.push(item);
                    break;
                }
                if state.closed {
                    return if result.is_empty() {
                        Err(QueueError::Closed)
                    } else {
                        Ok(result)
                    };
                }
                if !block {
                    return Ok(result);
                }
                if let Some(timeout) = timeout {
                    let Some(remaining) = timeout
                        .checked_sub(start.elapsed())
                        .filter(|duration| !duration.is_zero())
                    else {
                        return if result.is_empty() {
                            Err(QueueError::Empty)
                        } else {
                            Ok(result)
                        };
                    };
                    let (next, _) = self
                        .changed
                        .wait_timeout(state, remaining)
                        .map_err(|_| QueueError::Poisoned)?;
                    state = next;
                } else {
                    state = self.changed.wait(state).map_err(|_| QueueError::Poisoned)?;
                }
            }
        }
        Ok(result)
    }
    pub fn get_nowait(
        &self,
        key: &str,
        batch: Option<usize>,
    ) -> Result<Vec<ScheduleMessageItem>, QueueError> {
        self.get(key, false, None, batch)
    }
    /// Preserve insertion order and upstream greedy cross-stream batching.
    pub fn get_messages(&self, batch: usize) -> Result<Vec<ScheduleMessageItem>, QueueError> {
        let mut state = self.state.lock().map_err(|_| QueueError::Poisoned)?;
        let keys = state.order.clone();
        let mut result = Vec::new();
        for key in keys {
            let queue = state.streams.get_mut(&key).unwrap();
            while result.len() < batch {
                let Some(item) = queue.pop_front() else {
                    break;
                };
                result.push(item);
            }
            if result.len() == batch {
                break;
            }
        }
        Ok(result)
    }
    /// Wait without consuming: the dispatcher keeps its grouped batching semantics.
    /// Returns false when closed; spurious wakeups re-check the queue predicate.
    pub fn wait_for_messages(&self) -> Result<bool, QueueError> {
        let mut state = self.state.lock().map_err(|_| QueueError::Poisoned)?;
        loop {
            if state.closed {
                return Ok(false);
            }
            if state.streams.values().any(|stream| !stream.is_empty()) {
                return Ok(true);
            }
            state = self.changed.wait(state).map_err(|_| QueueError::Poisoned)?;
        }
    }
    pub fn qsize(&self) -> Result<BTreeMap<String, usize>, QueueError> {
        let state = self.state.lock().map_err(|_| QueueError::Poisoned)?;
        let mut sizes: BTreeMap<_, _> = state
            .streams
            .iter()
            .map(|(key, queue)| (key.clone(), queue.len()))
            .collect();
        let total = sizes.values().sum();
        sizes.insert("total_size".into(), total);
        Ok(sizes)
    }
    pub fn size(&self) -> Result<usize, QueueError> {
        Ok(self.qsize()?["total_size"])
    }
    pub fn empty(&self) -> Result<bool, QueueError> {
        Ok(self.size()? == 0)
    }
    pub fn unfinished_tasks(&self) -> Result<usize, QueueError> {
        self.size()
    }
    pub fn full(&self) -> Result<bool, QueueError> {
        let state = self.state.lock().map_err(|_| QueueError::Poisoned)?;
        Ok(self.maxsize > 0 && state.streams.values().any(|q| q.len() >= self.maxsize))
    }
    pub fn stream_keys(&self, prefix: Option<&str>) -> Result<Vec<String>, QueueError> {
        let state = self.state.lock().map_err(|_| QueueError::Poisoned)?;
        Ok(state
            .order
            .iter()
            .filter(|key| key.starts_with(prefix.unwrap_or(&self.prefix)))
            .cloned()
            .collect())
    }
    /// Return a consistent snapshot of a stream without consuming its messages.
    /// This mirrors Python AutoDroppingQueue.get_queue_content_without_pop and is
    /// useful to inspect queued work without changing dispatcher state.
    pub fn queue_content_without_pop(
        &self,
        key: &str,
    ) -> Result<Vec<ScheduleMessageItem>, QueueError> {
        let state = self.state.lock().map_err(|_| QueueError::Poisoned)?;
        Ok(state
            .streams
            .get(key)
            .map(|queue| queue.iter().cloned().collect())
            .unwrap_or_default())
    }
    pub fn clear(&self, key: Option<&str>) -> Result<(), QueueError> {
        let mut state = self.state.lock().map_err(|_| QueueError::Poisoned)?;
        if let Some(key) = key {
            if let Some(queue) = state.streams.get_mut(key) {
                queue.clear();
            }
        } else {
            for queue in state.streams.values_mut() {
                queue.clear();
            }
        }
        Ok(())
    }
    /// Poem lifecycle extension: wake blocked consumers instead of hanging shutdown.
    pub fn close(&self) -> Result<(), QueueError> {
        let mut state = self.state.lock().map_err(|_| QueueError::Poisoned)?;
        state.closed = true;
        drop(state);
        self.changed.notify_all();
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn message(user: &str, content: &str) -> ScheduleMessageItem {
        serde_json::from_value(serde_json::json!({"user_id":user,"mem_cube_id":"cube","label":"add","content":content})).unwrap()
    }
    #[test]
    fn bounded_fifo_streams_batch_clear_and_counts() {
        let q = SchedulerLocalQueue::new(2, Some("test".into()));
        let key = q.stream_key("alice", "cube", "add");
        q.put(message("alice", "one")).unwrap();
        q.put(message("alice", "two")).unwrap();
        assert!(q.full().unwrap());
        assert_eq!(
            q.put(message("alice", "three")).unwrap().unwrap().content,
            "one"
        );
        let snapshot = q.queue_content_without_pop(&key).unwrap();
        assert_eq!(snapshot.len(), 2);
        assert_eq!(snapshot[0].content, "two");
        assert_eq!(snapshot[1].content, "three");
        assert_eq!(q.size().unwrap(), 2, "snapshot must not consume messages");
        q.put(message("bob", "four")).unwrap();
        assert_eq!(q.size().unwrap(), 3);
        let batch = q.get_messages(2).unwrap();
        assert_eq!(
            batch
                .iter()
                .map(|item| item.content.as_str())
                .collect::<Vec<_>>(),
            vec!["two", "three"]
        );
        assert_eq!(batch[0].stream_key, key);
        assert!(q.get_nowait(&key, None).unwrap().is_empty());
        assert_eq!(q.get_messages(3).unwrap()[0].content, "four");
        assert!(q.get("missing", true, None, None).unwrap().is_empty());
        assert_eq!(q.stream_keys(None).unwrap().len(), 2);
        q.put(message("alice", "five")).unwrap();
        q.clear(Some(&key)).unwrap();
        assert!(q.empty().unwrap());
        assert_eq!(q.unfinished_tasks().unwrap(), 0);
    }
    #[test]
    fn blocking_consumer_wakes_and_shutdown_cancels_wait() {
        let q = std::sync::Arc::new(SchedulerLocalQueue::new(0, Some("test".into())));
        let key = q.stream_key("alice", "cube", "add");
        q.put(message("alice", "initial")).unwrap();
        q.get_nowait(&key, None).unwrap();
        assert_eq!(
            q.get(&key, true, Some(Duration::ZERO), None).unwrap_err(),
            QueueError::Empty
        );
        let consumer = q.clone();
        let worker_key = key.clone();
        let worker = std::thread::spawn(move || {
            consumer.get(&worker_key, true, Some(Duration::from_secs(2)), Some(1))
        });
        q.put(message("alice", "next")).unwrap();
        assert_eq!(worker.join().unwrap().unwrap()[0].content, "next");
        let consumer = q.clone();
        let worker = std::thread::spawn(move || consumer.get(&key, true, None, None));
        q.close().unwrap();
        assert_eq!(worker.join().unwrap().unwrap_err(), QueueError::Closed);
        assert_eq!(
            q.put(message("alice", "late")).unwrap_err(),
            QueueError::Closed
        );
    }
}
