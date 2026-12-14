//! Shared scheduled-input queue. Hosts own query leases, model selection, transport and permission handling.

use crate::query::QueryOrigin;
use poem_tools::additional_tools::{
    CronSchedulerCore, CronSchedulerLifecycle, CronSchedulerStartMode, CronToolContext,
    DEFAULT_CRON_JITTER_CONFIG, ScheduledCronFireSystemMessage,
    apply_cron_scheduler_start_gate_for_context, build_cron_lead_fire_application,
    build_missed_cron_task_notification, run_cron_scheduler_tick_for_context,
};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};

struct ActiveCron {
    session: String,
    root: PathBuf,
    lifecycle: CronSchedulerLifecycle,
}

impl Drop for ActiveCron {
    fn drop(&mut self) {
        if let Err(error) = self.lifecycle.stop() {
            eprintln!("could not release native cron scheduler lock: {error}");
        }
    }
}

#[derive(Clone)]
pub struct ScheduledInput {
    pub prompt: String,
    pub origin: QueryOrigin,
    pub system: Option<ScheduledCronFireSystemMessage>,
}

#[derive(Default)]
pub struct NativeCronQueue {
    active: Option<ActiveCron>,
    pending: VecDeque<(String, PathBuf, ScheduledInput)>,
    background: BTreeMap<(String, PathBuf), CronSchedulerCore>,
}

impl NativeCronQueue {
    pub fn requeue(&mut self, session: String, root: PathBuf, input: ScheduledInput) {
        self.pending.push_front((session, root, input));
    }
    // Inactive memory tasks have a real owning session. Durable jobs remain with the selected workspace owner.
    pub fn poll_initialized(
        &mut self,
        scopes: &[(String, PathBuf)],
        selected: Option<&str>,
        now: u128,
    ) -> Result<Option<(String, PathBuf, ScheduledInput)>, String> {
        for (session, root) in scopes
            .iter()
            .filter(|(session, _)| Some(session.as_str()) != selected)
        {
            if let Some(index) = self
                .pending
                .iter()
                .position(|(owner, directory, _)| owner == session && directory == root)
            {
                return Ok(self.pending.remove(index));
            }
            let context = CronToolContext::new()
                .with_workspace_root(root.clone())
                .with_session_id(session);
            let core = self
                .background
                .entry((session.clone(), root.clone()))
                .or_default();
            let tick = run_cron_scheduler_tick_for_context(
                &context,
                core,
                false,
                true,
                now,
                DEFAULT_CRON_JITTER_CONFIG,
                |task| task.agent_id.is_none(),
            )
            .map_err(|error| error.to_string())?;
            for fire in tick.fires {
                let application = build_cron_lead_fire_application(&fire.task, now);
                self.pending.push_back((
                    session.clone(),
                    root.clone(),
                    ScheduledInput {
                        prompt: application.pending_notification.value,
                        origin: QueryOrigin::Scheduled,
                        system: Some(application.system_message),
                    },
                ));
            }
            if let Some(index) = self
                .pending
                .iter()
                .position(|(owner, directory, _)| owner == session && directory == root)
            {
                return Ok(self.pending.remove(index));
            }
        }
        Ok(None)
    }

    pub fn shutdown(&mut self) {
        self.active = None;
    }

    pub fn poll(
        &mut self,
        session: &str,
        root: &Path,
        now: u128,
    ) -> Result<Option<ScheduledInput>, String> {
        self.background.remove(&(session.into(), root.into()));
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.session != session || active.root != root)
        {
            self.active = None;
        }
        if let Some(index) = self
            .pending
            .iter()
            .position(|(owner, directory, _)| owner == session && directory == root)
        {
            return Ok(self.pending.remove(index).map(|(_, _, input)| input));
        }
        if self.active.is_none() {
            let context = CronToolContext::new()
                .with_workspace_root(root.to_path_buf())
                .with_session_id(session);
            let gate = apply_cron_scheduler_start_gate_for_context(&context, false, false)
                .map_err(|error| error.to_string())?;
            if gate.mode == CronSchedulerStartMode::PollUntilEnabled {
                return Ok(None);
            }
            let mut active = ActiveCron {
                session: session.into(),
                root: root.into(),
                lifecycle: CronSchedulerLifecycle::new(session)
                    .with_tool_context(context)
                    .with_filter(|task| task.agent_id.is_none()),
            };
            let started = active
                .lifecycle
                .start(now)
                .map_err(|error| error.to_string())?;
            if !started.initial_missed.missed_tasks.is_empty() {
                self.pending.push_back((
                    session.into(),
                    root.into(),
                    ScheduledInput {
                        prompt: build_missed_cron_task_notification(
                            &started.initial_missed.missed_tasks,
                        ),
                        origin: QueryOrigin::MissedSchedule,
                        system: None,
                    },
                ));
            }
            self.active = Some(active);
        }
        let active = self.active.as_mut().expect("scheduler initialized");
        active
            .lifecycle
            .probe_lock()
            .map_err(|error| error.to_string())?;
        let tick = active
            .lifecycle
            .tick(now, false, false)
            .map_err(|error| error.to_string())?;
        for fire in tick.fires {
            let application = build_cron_lead_fire_application(&fire.task, now);
            self.pending.push_back((
                session.into(),
                root.into(),
                ScheduledInput {
                    prompt: application.pending_notification.value,
                    origin: QueryOrigin::Scheduled,
                    system: Some(application.system_message),
                },
            ));
        }
        let index = self
            .pending
            .iter()
            .position(|(owner, directory, _)| owner == session && directory == root);
        Ok(index
            .and_then(|index| self.pending.remove(index))
            .map(|(_, _, input)| input))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_tools::Tool;

    #[test]
    fn native_cron_queue_keeps_pending_inputs_with_their_session_and_releases_owner_lock() {
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("a");
        let b = temp.path().join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let scope = CronToolContext::new()
            .with_workspace_root(a.clone())
            .with_session_id("gui-a");
        poem_tools::additional_tools::CronCreateTool::with_context(scope.clone())
            .execute(
                &poem_protocol::ToolUse::new(
                    poem_protocol::ToolUseId::new("gui-cron-create").unwrap(),
                    "CronCreate",
                    r#"{"cron":"* * * * *","prompt":"inspect logs","recurring":false}"#,
                )
                .unwrap(),
            )
            .unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
            + 120_000;
        let mut driver = NativeCronQueue::default();
        driver.pending.push_back((
            "gui-b".into(),
            b.clone(),
            ScheduledInput {
                prompt: "other session".into(),
                origin: QueryOrigin::Scheduled,
                system: None,
            },
        ));
        let input = driver.poll("gui-a", &a, now).unwrap().unwrap();
        assert_eq!(input.prompt, "inspect logs");
        assert_eq!(input.origin, QueryOrigin::Scheduled);
        assert!(
            input
                .system
                .unwrap()
                .content
                .contains("Running scheduled task")
        );
        assert!(driver.poll("gui-a", &a, now + 1000).unwrap().is_none());
        assert_eq!(driver.pending.len(), 1);
        assert_eq!(
            driver.poll("gui-b", &b, now).unwrap().unwrap().prompt,
            "other session"
        );
        let mut next_owner = CronSchedulerLifecycle::new("next-owner").with_tool_context(scope);
        assert!(next_owner.start(now).unwrap().is_owner);
        next_owner.stop().unwrap();
        for (durable, prompt) in [(false, "background memory"), (true, "project durable")] {
            poem_tools::additional_tools::CronCreateTool::with_context(
                CronToolContext::new()
                    .with_workspace_root(a.clone())
                    .with_session_id("gui-a"),
            )
            .execute(
                &poem_protocol::ToolUse::new(
                    poem_protocol::ToolUseId::new("gui-background-cron-create").unwrap(),
                    "CronCreate",
                    serde_json::json!({"cron":"* * * * *","prompt":prompt,"durable":durable})
                        .to_string(),
                )
                .unwrap(),
            )
            .unwrap();
        }
        let scopes = vec![("gui-a".into(), a.clone()), ("gui-b".into(), b)];
        let input = driver
            .poll_initialized(&scopes, Some("selected-other-session"), now)
            .unwrap()
            .unwrap();
        assert_eq!(input.0, "gui-a");
        assert_eq!(input.1, a);
        assert_eq!(input.2.prompt, "background memory");
        assert!(
            driver
                .poll_initialized(&scopes, Some("selected-other-session"), now)
                .unwrap()
                .is_none()
        );
        driver.background.clear();
        assert!(
            driver
                .poll_initialized(&scopes, Some("selected-other-session"), now)
                .unwrap()
                .is_none(),
            "a replacement scheduler must resume the actual recurring firing timestamp"
        );
        let durable: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(a.join(".poem/scheduled_tasks.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(durable["tasks"].as_array().unwrap().len(), 1);
        assert!(
            durable["tasks"][0]
                .get("lastFiredAt")
                .is_none_or(serde_json::Value::is_null),
            "background memory delivery must not mark a workspace durable job fired"
        );
        assert_eq!(
            driver.poll("gui-a", &a, now).unwrap().unwrap().prompt,
            "project durable"
        );
        assert!(!driver.background.contains_key(&("gui-a".into(), a)));
        driver.shutdown();
    }
}
