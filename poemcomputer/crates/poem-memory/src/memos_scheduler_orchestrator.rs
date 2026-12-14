//! MemOS SchedulerOrchestrator task policy, independent of queue transport.
use std::collections::BTreeMap;

pub const DEFAULT_PENDING_CLAIM_MIN_IDLE_MS: u64 = 3_600_000;
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum TaskPriorityLevel {
    Level1 = 1,
    Level2 = 2,
    Level3 = 3,
}

pub struct SchedulerOrchestrator {
    tasks_priorities: BTreeMap<String, TaskPriorityLevel>,
    tasks_min_idle_ms: BTreeMap<String, u64>,
}
impl Default for SchedulerOrchestrator {
    fn default() -> Self {
        Self {
            tasks_priorities: BTreeMap::new(),
            tasks_min_idle_ms: BTreeMap::from([("pref_add".into(), 600_000)]),
        }
    }
}
impl SchedulerOrchestrator {
    /// Labels registered by MemOS's SchedulerHandlerRegistry. Keeping this
    /// list in the policy layer lets transports validate tasks before enqueue
    /// and avoids silently accepting a typo that can never be dispatched.
    pub const REGISTERED_TASK_LABELS: &'static [&'static str] = &[
        "query",
        "answer",
        "add",
        "mem_update",
        "mem_feedback",
        "mem_read",
        "mem_organize",
        "mem_dream",
        "pref_add",
    ];

    pub fn is_registered_label(label: &str) -> bool {
        Self::REGISTERED_TASK_LABELS.contains(&label)
    }

    pub fn set_task_config(
        &mut self,
        label: &str,
        priority: Option<TaskPriorityLevel>,
        min_idle_ms: Option<u64>,
    ) {
        if let Some(priority) = priority {
            self.tasks_priorities.insert(label.into(), priority);
        }
        if let Some(min_idle_ms) = min_idle_ms {
            self.tasks_min_idle_ms.insert(label.into(), min_idle_ms);
        }
    }
    pub fn remove_task_config(&mut self, label: &str) {
        self.tasks_priorities.remove(label);
        self.tasks_min_idle_ms.remove(label);
    }
    pub fn get_task_priority(&self, label: &str) -> TaskPriorityLevel {
        self.tasks_priorities
            .get(label)
            .copied()
            .unwrap_or(TaskPriorityLevel::Level3)
    }
    pub fn get_task_idle_min(&self, label: &str) -> u64 {
        self.tasks_min_idle_ms
            .get(label)
            .copied()
            .unwrap_or(DEFAULT_PENDING_CLAIM_MIN_IDLE_MS)
    }
    /// Upstream currently assigns the full requested quota to each stream.
    pub fn get_stream_quotas(
        &self,
        stream_keys: &[String],
        consume_batch_size: usize,
    ) -> BTreeMap<String, usize> {
        stream_keys
            .iter()
            .map(|key| (key.clone(), consume_batch_size))
            .collect()
    }
    /// Dispatch-map defaults from SchedulerHandlerRegistry. Queue leases remain
    /// transport-specific; Redis pending idle thresholds are not SQLite TTLs.
    pub fn registered_defaults() -> Self {
        let mut policy = Self::default();
        for label in ["query", "answer", "add"] {
            policy.set_task_config(label, Some(TaskPriorityLevel::Level1), None);
        }
        policy
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn task_policy_matches_upstream_defaults_and_partial_updates() {
        let mut policy = SchedulerOrchestrator::default();
        assert_eq!(policy.get_task_priority("query"), TaskPriorityLevel::Level3);
        assert_eq!(policy.get_task_idle_min("pref_add"), 600_000);
        assert_eq!(policy.get_task_idle_min("query"), 3_600_000);
        policy.set_task_config("query", Some(TaskPriorityLevel::Level2), Some(12));
        policy.set_task_config("query", None, Some(0));
        assert_eq!(policy.get_task_priority("query"), TaskPriorityLevel::Level2);
        assert_eq!(policy.get_task_idle_min("query"), 0);
        policy.set_task_config("query", Some(TaskPriorityLevel::Level1), None);
        assert_eq!(policy.get_task_idle_min("query"), 0);
        policy.remove_task_config("query");
        policy.remove_task_config("missing");
        assert_eq!(policy.get_task_priority("query"), TaskPriorityLevel::Level3);
        assert_eq!(policy.get_task_idle_min("query"), 3_600_000);
        policy.remove_task_config("pref_add");
        assert_eq!(policy.get_task_idle_min("pref_add"), 3_600_000);
    }
    #[test]
    fn quotas_are_per_stream_and_registry_priorities_are_explicit() {
        let policy = SchedulerOrchestrator::registered_defaults();
        for label in ["query", "answer", "add"] {
            assert_eq!(policy.get_task_priority(label), TaskPriorityLevel::Level1);
        }
        assert_eq!(
            policy.get_task_priority("pref_add"),
            TaskPriorityLevel::Level3
        );
        assert_eq!(
            policy.get_stream_quotas(&["one".into(), "two".into(), "one".into()], 7),
            BTreeMap::from([("one".into(), 7), ("two".into(), 7)])
        );
        assert!(policy.get_stream_quotas(&[], 7).is_empty());
        for label in SchedulerOrchestrator::REGISTERED_TASK_LABELS {
            assert!(SchedulerOrchestrator::is_registered_label(label));
        }
        assert!(!SchedulerOrchestrator::is_registered_label("mem_updtae"));
    }
}
