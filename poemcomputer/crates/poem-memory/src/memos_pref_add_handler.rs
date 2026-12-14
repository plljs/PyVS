//! Native pref_add task handler, based on MemOS PrefAddMessageHandler.
use crate::{memos_dispatcher::MessageHandler, memos_scheduler::ScheduleMessageItem};
use serde_json::{Map, Value, json};
use std::sync::Arc;

pub trait PreferenceAddServices: Send + Sync {
    fn extract_and_add(
        &self,
        task: &ScheduleMessageItem,
        messages: &[Value],
        info: &Map<String, Value>,
    ) -> Result<Vec<String>, String>;
}
pub struct PreferenceAddHandler {
    services: Arc<dyn PreferenceAddServices>,
}
impl PreferenceAddHandler {
    pub fn new(services: Arc<dyn PreferenceAddServices>) -> Self {
        Self { services }
    }
}
impl MessageHandler for PreferenceAddHandler {
    fn handle(&self, tasks: &[ScheduleMessageItem]) -> Result<Value, String> {
        // Validate the entire batch before calling a model or storage backend.
        let mut inputs = Vec::with_capacity(tasks.len());
        for task in tasks {
            task.validate()?;
            if task.label != "pref_add" {
                return Err("preference handler received another task label".into());
            }
            let messages: Vec<Value> = serde_json::from_str(&task.content)
                .map_err(|error| format!("invalid preference task messages: {error}"))?;
            crate::memos_preference_messages::convert_messages_to_string(&messages)?;
            let mut info = task.info.clone().unwrap_or_default();
            info.insert("user_id".into(), json!(task.user_id));
            info.insert("session_id".into(), json!(task.session_id));
            info.insert("mem_cube_id".into(), json!(task.mem_cube_id));
            inputs.push((messages, info));
        }
        if tasks.is_empty() {
            return Ok(json!([]));
        }
        // Match upstream's bounded eight-worker batch. Join every operation before
        // returning an error: one failed task must not strand sibling work.
        let next = std::sync::atomic::AtomicUsize::new(0);
        let results = std::sync::Mutex::new(vec![None; tasks.len()]);
        std::thread::scope(|scope| {
            for _ in 0..tasks.len().min(8) {
                let next = &next;
                let results = &results;
                let inputs = &inputs;
                scope.spawn(move || {
                    loop {
                        let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if index >= tasks.len() {
                            break;
                        }
                        let (messages, info) = &inputs[index];
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            self.services.extract_and_add(&tasks[index], messages, info)
                        }))
                        .unwrap_or_else(|_| Err("preference task service panicked".into()));
                        results.lock().unwrap()[index] = Some(result);
                    }
                });
            }
        });
        let mut output = Vec::with_capacity(tasks.len());
        let mut failures = Vec::new();
        for (task, result) in tasks.iter().zip(
            results
                .into_inner()
                .map_err(|_| "preference results lock poisoned")?,
        ) {
            match result.ok_or("preference task result missing")? {
                Ok(ids) => output.push(json!({"item_id":task.item_id,"pref_ids":ids})),
                Err(error) => failures.push(format!("{}: {error}", task.item_id)),
            }
        }
        if !failures.is_empty() {
            return Err(format!(
                "preference batch failed ({} succeeded, {} failed): {}",
                output.len(),
                failures.len(),
                failures.join("; ")
            ));
        }
        Ok(json!(output))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Services(std::sync::Mutex<usize>);
    impl PreferenceAddServices for Services {
        fn extract_and_add(
            &self,
            task: &ScheduleMessageItem,
            messages: &[Value],
            info: &Map<String, Value>,
        ) -> Result<Vec<String>, String> {
            *self.0.lock().unwrap() += 1;
            assert_eq!(messages[0]["content"], "tea");
            assert_eq!(info["user_id"], "alice");
            assert_eq!(info["session_id"], "session");
            assert_eq!(info["custom"], true);
            assert_eq!(
                task.user_context.as_ref().unwrap().project_id.as_deref(),
                Some("project")
            );
            Ok(vec!["preference".into()])
        }
    }
    #[test]
    fn preference_task_preserves_context_and_validates_whole_batch() {
        let service = Arc::new(Services(std::sync::Mutex::new(0)));
        let handler = PreferenceAddHandler::new(service.clone());
        let task:ScheduleMessageItem=serde_json::from_value(json!({"user_id":"alice","mem_cube_id":"cube","session_id":"session","label":"pref_add","content":"[{\"role\":\"user\",\"content\":\"tea\"}]","info":{"custom":true,"user_id":"spoofed"},"user_context":{"project_id":"project"}})).unwrap();
        let mut invalid = task.clone();
        invalid.content = "{}".into();
        assert!(handler.handle(&[task.clone(), invalid]).is_err());
        assert_eq!(*service.0.lock().unwrap(), 0);
        let result = handler.handle(&[task]).unwrap();
        assert_eq!(result[0]["pref_ids"], json!(["preference"]));
        assert_eq!(*service.0.lock().unwrap(), 1);
    }
    struct ParallelServices {
        calls: std::sync::atomic::AtomicUsize,
        active: std::sync::atomic::AtomicUsize,
        peak: std::sync::atomic::AtomicUsize,
        first_wave: std::sync::Barrier,
        fail: bool,
    }
    impl PreferenceAddServices for ParallelServices {
        fn extract_and_add(
            &self,
            task: &ScheduleMessageItem,
            _: &[Value],
            _: &Map<String, Value>,
        ) -> Result<Vec<String>, String> {
            use std::sync::atomic::Ordering::SeqCst;
            let call = self.calls.fetch_add(1, SeqCst);
            let active = self.active.fetch_add(1, SeqCst) + 1;
            self.peak.fetch_max(active, SeqCst);
            if call < 8 {
                self.first_wave.wait();
            }
            self.active.fetch_sub(1, SeqCst);
            if self.fail && call == 0 {
                panic!("controlled service panic");
            }
            if self.fail && call == 1 {
                return Err("controlled service failure".into());
            }
            Ok(vec![task.item_id.clone()])
        }
    }
    fn parallel_tasks() -> Vec<ScheduleMessageItem> {
        (0..17).map(|index|serde_json::from_value(json!({"item_id":format!("task-{index}"),"user_id":"alice","mem_cube_id":"cube","session_id":"session","label":"pref_add","content":"[{\"role\":\"user\",\"content\":\"tea\"}]"})).unwrap()).collect()
    }
    #[test]
    fn preference_parallel_batch_bounds_workers_and_preserves_order() {
        let services = Arc::new(ParallelServices {
            calls: 0.into(),
            active: 0.into(),
            peak: 0.into(),
            first_wave: std::sync::Barrier::new(8),
            fail: false,
        });
        let handler = PreferenceAddHandler::new(services.clone());
        let tasks = parallel_tasks();
        let result = handler.handle(&tasks).unwrap();
        assert_eq!(services.calls.load(std::sync::atomic::Ordering::SeqCst), 17);
        assert_eq!(services.peak.load(std::sync::atomic::Ordering::SeqCst), 8);
        for (index, task) in tasks.iter().enumerate() {
            assert_eq!(result[index]["item_id"], task.item_id);
            assert_eq!(result[index]["pref_ids"], json!([task.item_id]));
        }
        assert_eq!(handler.handle(&[]).unwrap(), json!([]));
    }
    #[test]
    fn preference_parallel_failure_and_panic_join_all_siblings() {
        let services = Arc::new(ParallelServices {
            calls: 0.into(),
            active: 0.into(),
            peak: 0.into(),
            first_wave: std::sync::Barrier::new(8),
            fail: true,
        });
        let error = PreferenceAddHandler::new(services.clone())
            .handle(&parallel_tasks())
            .unwrap_err();
        assert!(error.contains("15 succeeded, 2 failed"));
        assert!(error.contains("service panicked"));
        assert!(error.contains("controlled service failure"));
        assert_eq!(services.calls.load(std::sync::atomic::Ordering::SeqCst), 17);
        assert_eq!(services.active.load(std::sync::atomic::Ordering::SeqCst), 0);
    }
}
