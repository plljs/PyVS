//! Durable add-driven graph resolution. Clustering/periodic optimization is
//! separate; this handler reports only actual committed resolution rounds.
use crate::CliContext;
use poem_i18n::{t, t_with_params};
use poem_memory::{memos_dispatcher::MessageHandler, memos_scheduler::ScheduleMessageItem};
pub struct GraphAddHandler {
    context: CliContext,
}
impl GraphAddHandler {
    pub fn new(context: CliContext) -> Self {
        Self { context }
    }
}
impl MessageHandler for GraphAddHandler {
    fn handle(&self, tasks: &[ScheduleMessageItem]) -> Result<serde_json::Value, String> {
        if !self.context.allow_write {
            return Err(t("cli.memosGraphAdd.writesDisabled"));
        }
        if crate::memory::memory_mode(&self.context).map_err(|error| error.to_string())? != "memos"
        {
            return Err(t("cli.memosGraphAdd.requiresMemosMode"));
        }
        let mut inputs = Vec::new();
        // Reject malformed/foreign batches before any model call or write.
        for task in tasks {
            task.validate()?;
            if task.label != "graph_add" {
                return Err(t("cli.memosGraphAdd.labelMismatch"));
            }
            let session = poem_protocol::SessionId::new(task.session_id.clone())
                .map_err(|error| error.to_string())?;
            let access = crate::memory::memory_access_context(&self.context, &session);
            if access.user_id.as_deref() != Some(task.user_id.as_str())
                || access.workspace_id != task.mem_cube_id
            {
                return Err(t("cli.memosGraphAdd.ownershipMismatch"));
            }
            let ids: Vec<String> = serde_json::from_str(&task.content).map_err(|error| {
                t_with_params(
                    "cli.memosGraphAdd.invalidNodeIds",
                    &[("error", &error.to_string())],
                )
            })?;
            if ids.iter().any(|id| id.trim().is_empty()) {
                return Err(t("cli.memosGraphAdd.emptyNodeId"));
            }
            let trigger = match task
                .info
                .as_ref()
                .and_then(|info| info.get("trigger_source"))
            {
                None => "Messages",
                Some(serde_json::Value::String(value)) => value.as_str(),
                _ => return Err(t("cli.memosGraphAdd.triggerSourceNotText")),
            };
            let log_context = poem_db::sqlite_async::MutationLogContext {
                task_id: task.task_id.clone(),
                trigger_source: trigger.into(),
            };
            inputs.push((session, ids, log_context));
        }
        let mut output = Vec::new();
        let mut failures = Vec::new();
        for (task, (session, ids, log_context)) in tasks.iter().zip(inputs) {
            let started = std::time::Instant::now();
            let mut completed = Vec::new();
            let mut missing = Vec::new();
            let mut rounds = 0usize;
            let result = (|| -> Result<(), String> {
                let mut seen = std::collections::BTreeSet::new();
                for original in ids.into_iter().filter(|id| seen.insert(id.clone())) {
                    let mut current = original.clone();
                    loop {
                        if started.elapsed() >= self.context.timeout || rounds >= 1000 {
                            return Err(t("cli.memosGraphAdd.resolutionLimit"));
                        }
                        let Some(round) =
                            crate::memos_fusion_storage::resolve_graph_node_once_with_log_context(
                                &self.context,
                                &session,
                                &current,
                                Some(&log_context),
                            )
                            .map_err(|error| error.to_string())?
                        else {
                            missing.push(original);
                            break;
                        };
                        if !round.changed {
                            completed.push(round.current_id);
                            break;
                        }
                        rounds += 1;
                        current = round.current_id;
                        // Next round reloads canonical snapshots after each merge
                        // or deletion; never reuse the original archived input.
                    }
                }
                Ok(())
            })();
            let result = result.and_then(|()| {
                if completed.is_empty() {
                    return Ok(());
                }
                let access = crate::memory::memory_access_context(&self.context, &session);
                let cube = task.mem_cube_id.clone();
                let path = crate::memory::persistent_memory_database_path(&self.context);
                crate::memory::run_memory_async(
                    async move {
                        let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                        store.request_structure_optimization(&access, &cube).await
                    },
                    self.context.timeout,
                )
                .map_err(|error| error.to_string())
            });
            match result{Ok(())=>output.push(serde_json::json!({"item_id":task.item_id,"resolved_ids":completed,"missing_ids":missing,"committed_rounds":rounds})),Err(error)=>failures.push(format!("{}: {error}",task.item_id))}
        }
        if !failures.is_empty() {
            return Err(t_with_params(
                "cli.memosGraphAdd.batchFailed",
                &[("failures", &failures.join("; "))],
            ));
        }
        Ok(serde_json::json!(output))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_origin_or_foreign_batch_is_rejected_before_database_creation() {
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        let cube = crate::memory::memory_workspace_id(dir.path());
        let path = crate::memory::persistent_memory_database_path(&context);
        assert!(!path.exists());
        let valid:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":"root","mem_cube_id":cube,"session_id":"graph-validation","label":"graph_add","content":"[\"memory\"]"})).unwrap();
        let mut invalid = valid.clone();
        invalid.info = Some(
            serde_json::json!({"trigger_source":7})
                .as_object()
                .unwrap()
                .clone(),
        );
        let handler = GraphAddHandler::new(context.clone());
        assert!(
            handler
                .handle(&[valid.clone(), invalid])
                .unwrap_err()
                .contains("trigger source")
        );
        assert!(!path.exists());
        let mut foreign = valid.clone();
        foreign.user_id = "other-user".into();
        assert!(
            handler
                .handle(&[valid, foreign])
                .unwrap_err()
                .contains("ownership mismatch")
        );
        assert!(!path.exists());
    }
}
