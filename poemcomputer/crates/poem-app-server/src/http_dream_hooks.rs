//! Native counterparts of DreamH persistence hooks and DreamResult write-back.
use crate::{MemoryApi, MemoryApiError, MemoryIdentity};
use poem_db::MemoryEntry;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

pub const DREAM_BEFORE_PERSIST: &str = "dream.before_persist";
pub const DREAM_AFTER_PERSIST: &str = "dream.after_persist";
/// Results use the upstream JSON DreamResult schema: cluster_id, actions and
/// diary_entry. Mutating actions in before_persist changes the committed plan.
/// After callbacks receive the same mutable results in registration order;
/// changes after the commit are observations for later callbacks, not new writes.
/// Native callbacks are registered by trusted application code, not HTTP input.
pub trait DreamPersistenceHook: Send + Sync {
    /// Stable callback identity including any configuration revision that changes
    /// delivery semantics. Override for multiple instances of the same type.
    /// Pending durable batches wait until this exact ordered configuration returns.
    fn delivery_key(&self) -> String {
        std::any::type_name::<Self>().to_owned()
    }
    fn before_persist(&self, _mem_cube_id: &str, _results: &mut Vec<Value>) -> Result<(), String> {
        Ok(())
    }
    fn after_persist(&self, _mem_cube_id: &str, _results: &mut Vec<Value>) -> Result<(), String> {
        Ok(())
    }
    /// Durable batches may be delivered more than once. Use task_id as an
    /// idempotency key for external effects. Defaults to the legacy callback.
    fn after_persist_delivery(
        &self,
        mem_cube_id: &str,
        _task_id: &str,
        results: &mut Vec<Value>,
    ) -> Result<(), String> {
        self.after_persist(mem_cube_id, results)
    }
}

const DELIVERY_ENVELOPE: &str = "_poem_dream_hook_delivery_v1";

pub(crate) fn hook_keys(hooks: &[Arc<dyn DreamPersistenceHook>]) -> Result<Vec<String>, String> {
    let keys = hooks
        .iter()
        .map(|hook| hook.delivery_key())
        .collect::<Vec<_>>();
    let mut seen = std::collections::BTreeSet::new();
    if keys
        .iter()
        .any(|key| key.trim().is_empty() || !seen.insert(key))
    {
        return Err("Dream hook delivery keys must be nonempty and unique".into());
    }
    Ok(keys)
}

pub(crate) fn delivery_payload(keys: &[String], results: &[Value]) -> Vec<Value> {
    vec![json!({(DELIVERY_ENVELOPE): {"hooks": keys, "results": results}})]
}

fn unpack_delivery(payload: &mut Vec<Value>, keys: &[String]) -> Result<(), String> {
    // Older durable batches contain raw DreamResult arrays, without a manifest.
    let Some(envelope) = payload
        .first()
        .and_then(|value| value.get(DELIVERY_ENVELOPE))
    else {
        return Ok(());
    };
    if payload.len() != 1 || envelope.get("hooks") != Some(&json!(keys)) {
        return Err("Dream hook configuration differs from the committed delivery manifest".into());
    }
    let results = envelope
        .get("results")
        .and_then(Value::as_array)
        .ok_or_else(|| "corrupt Dream hook delivery manifest".to_owned())?
        .clone();
    *payload = results;
    Ok(())
}

pub(crate) async fn drain_after_hooks(
    api: &MemoryApi,
    identity: &MemoryIdentity,
    hooks: &[Arc<dyn DreamPersistenceHook>],
) -> Result<usize, MemoryApiError> {
    // Do not acknowledge work while its application callbacks are unavailable.
    if hooks.is_empty() {
        return Ok(0);
    }
    let keys = hook_keys(hooks).map_err(MemoryApiError::Validation)?;
    let mut completed = 0;
    for _ in 0..100 {
        let Some(mut delivery) = api
            .sqlite_store()
            .claim_dream_hooks(
                &identity.access(),
                &identity.cube_id,
                chrono::Utc::now().timestamp(),
            )
            .await?
        else {
            break;
        };
        let mut failure = unpack_delivery(&mut delivery.results, &keys).err();
        let configuration_matches = failure.is_none();
        for hook in hooks.iter().filter(|_| configuration_matches) {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                hook.after_persist_delivery(
                    &identity.cube_id,
                    &delivery.task_id,
                    &mut delivery.results,
                )
            }));
            let error = match result {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(error),
                Err(_) => Some("Dream after hook panicked".into()),
            };
            if let Some(error) = error {
                tracing::warn!(%error, task_id=%delivery.task_id, "Dream after hook delivery retained for retry");
                failure = Some(error);
            }
        }
        let acknowledged = api
            .sqlite_store()
            .finish_dream_hooks(
                &identity.access(),
                &identity.cube_id,
                &delivery.task_id,
                &delivery.token,
                failure.as_deref(),
                chrono::Utc::now().timestamp(),
            )
            .await?;
        if failure.is_none() && acknowledged {
            completed += 1;
        }
    }
    Ok(completed)
}
fn invalid(s: &str) -> MemoryApiError {
    MemoryApiError::Validation(format!("Dream persistence: {s}"))
}
fn strings(v: &Value) -> Result<Vec<String>, MemoryApiError> {
    v.as_array()
        .ok_or_else(|| invalid("source_memory_ids must be an array"))?
        .iter()
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| invalid("source memory ID must be text"))
        })
        .collect()
}
fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}
fn now() -> String {
    chrono::Utc::now()
        .naive_utc()
        .format("%Y-%m-%dT%H:%M:%S%.6f")
        .to_string()
}
fn id(prefix: &str) -> String {
    format!("{prefix}{}", uuid::Uuid::new_v4().simple())
}

pub(crate) fn results_from_writes(writes: &[MemoryEntry]) -> Vec<Value> {
    writes.iter().filter(|e|e.metadata["memory_type"]=="DreamDiary").map(|diary|{
        let m=&diary.metadata;let cluster=text(&m["info"],"cluster_id");
        let mut actions=writes.iter().filter(|e|e.metadata["memory_type"]!="DreamDiary"&&e.metadata["memory_type"]!="Context"&&text(&e.metadata["info"],"cluster_id")==cluster).map(|e|json!({"action_type":"create","target_memory_type":e.metadata["memory_type"],"target_memory_id":null,"source_memory_ids":e.metadata["source_memory_ids"],"new_content":e.value,"rationale":e.metadata["rationale"],"confidence":e.metadata["confidence"],"metadata":{}})).collect::<Vec<_>>();
        if let Some(raw) = m.get("dream_actions").and_then(Value::as_array) { actions = raw.clone(); }
        json!({"cluster_id":cluster,"actions":actions,"diary_entry":{"diary_id":diary.id,"provenance":m["provenance"],"title":m["title"],"summary":m["summary"],"dream_entry":m["dream_entry"],"motive":m["motive"],"context_events":m["context_events"],"themes":m["themes"],"created_at":m["created_at"],"status":m["status"]}})
    }).collect()
}
fn fresh(
    identity: &MemoryIdentity,
    session: &poem_protocol::SessionId,
    id: String,
    content: String,
    metadata: Value,
) -> MemoryEntry {
    let mut entry = MemoryEntry::new(
        session.clone(),
        poem_db::MemoryScope::Project,
        id.clone(),
        content,
    )
    .with_ownership(
        identity.workspace_id.clone(),
        identity.user_id.clone(),
        identity.agent_id.clone(),
    );
    entry.id = id;
    entry.metadata = metadata;
    entry.metadata["mem_cube_id"] = json!(identity.cube_id);
    entry.metadata["memory_mode"] = json!("memos");
    entry
}
fn guard<'a>(
    id: &str,
    by_id: &BTreeMap<&str, &'a MemoryEntry>,
    snapshots: &mut BTreeMap<String, MemoryEntry>,
) -> Result<&'a MemoryEntry, MemoryApiError> {
    let source = by_id
        .get(id)
        .copied()
        .ok_or_else(|| invalid("action source or target is outside the authorized active Cube"))?;
    snapshots
        .entry(source.id.clone())
        .or_insert_with(|| source.clone());
    Ok(source)
}
pub(crate) fn plan_results(
    identity: &MemoryIdentity,
    results: &[Value],
    existing: &[MemoryEntry],
    original_writes: &[MemoryEntry],
    pending: &[String],
    snapshots: &mut BTreeMap<String, MemoryEntry>,
) -> Result<Vec<MemoryEntry>, MemoryApiError> {
    let by_id = existing
        .iter()
        .map(|e| (e.id.as_str(), e))
        .collect::<BTreeMap<_, _>>();
    let session = identity
        .session_id
        .as_deref()
        .map(poem_protocol::SessionId::new)
        .transpose()
        .map_err(|_| invalid("invalid session"))?
        .or_else(|| original_writes.first().map(|e| e.thread_id.clone()))
        .ok_or_else(|| invalid("session unavailable"))?;
    let mut writes = original_writes
        .iter()
        .filter(|e| e.metadata["memory_type"] == "Context")
        .cloned()
        .map(|e| (e.id.clone(), e))
        .collect::<BTreeMap<_, _>>();
    for result in results {
        if !result.is_object() {
            return Err(invalid("result must be an object"));
        }
        let actions = result["actions"]
            .as_array()
            .ok_or_else(|| invalid("actions must be an array"))?;
        for action in actions {
            if !action.is_object() {
                return Err(invalid("action must be an object"));
            }
            let action_type = text(action, "action_type");
            let target = text(action, "target_memory_type");
            if !["create", "update", "merge", "archive"].contains(&action_type)
                || ![
                    "LongTermMemory",
                    "SkillMemory",
                    "ProfileMemory",
                    "PreferenceMemory",
                    "InsightMemory",
                    "DreamDiary",
                ]
                .contains(&target)
            {
                return Err(invalid("unknown action or memory type"));
            }
            let rationale = text(action, "rationale");
            let confidence = action["confidence"].as_f64().unwrap_or(0.);
            if rationale.is_empty() || confidence <= 0. || target == "DreamDiary" {
                continue;
            }
            let source_ids = strings(action.get("source_memory_ids").unwrap_or(&json!([])))?;
            for source in &source_ids {
                guard(source, &by_id, snapshots)?;
            }
            let mut metadata = json!({"source":"dream","dream_action_type":action_type,"target_memory_type":target,"rationale":rationale,"confidence":confidence,"source_memory_ids":source_ids});
            if action_type != "archive" {
                if let Some(extra) = action.get("metadata") {
                    if !extra.is_object() {
                        return Err(invalid("action metadata must be an object"));
                    }
                    metadata
                        .as_object_mut()
                        .unwrap()
                        .extend(extra.as_object().unwrap().clone());
                }
            }
            match action_type {
                "create" | "merge" => {
                    let mut base = json!({"type":target,"memory_type":target,"status":"activated","source":"dream","created_at":now()});
                    if action_type == "merge" {
                        base["merged_from"] = json!(source_ids);
                    }
                    base.as_object_mut()
                        .unwrap()
                        .extend(metadata.as_object().unwrap().clone());
                    let new_id = id(if action_type == "create" {
                        "dream_mem_"
                    } else {
                        "dream_merged_"
                    });
                    let new = fresh(
                        identity,
                        &session,
                        new_id.clone(),
                        text(action, "new_content").into(),
                        base,
                    );
                    writes.insert(new_id.clone(), new);
                    if action_type == "merge" {
                        for source_id in &source_ids {
                            let source = guard(source_id, &by_id, snapshots)?;
                            let mut updated = writes
                                .get(source_id)
                                .cloned()
                                .unwrap_or_else(|| source.clone());
                            updated.metadata["status"] = json!("merged");
                            updated.metadata["merged_into"] = json!(new_id);
                            writes.insert(source_id.clone(), updated);
                        }
                    }
                }
                "update" | "archive" => {
                    let target_id = text(action, "target_memory_id");
                    if target_id.is_empty() {
                        continue;
                    }
                    let source = guard(target_id, &by_id, snapshots)?;
                    let mut updated = writes
                        .get(target_id)
                        .cloned()
                        .unwrap_or_else(|| source.clone());
                    if action_type == "update" {
                        updated.value = text(action, "new_content").into();
                        updated.metadata["updated_at"] = json!(now());
                        updated.metadata["last_dream_update"] = json!(now());
                    } else {
                        updated.metadata["status"] = json!("archived");
                        updated.metadata["archived_at"] = json!(now());
                        updated.metadata["archive_reason"] = json!(rationale);
                    }
                    updated
                        .metadata
                        .as_object_mut()
                        .ok_or_else(|| invalid("target metadata is not an object"))?
                        .extend(metadata.as_object().unwrap().clone());
                    updated.metadata["mem_cube_id"] = json!(identity.cube_id);
                    writes.insert(target_id.into(), updated);
                }
                _ => unreachable!(),
            }
        }
        let diary = &result["diary_entry"];
        if diary.is_null() {
            continue;
        }
        if !diary.is_object() {
            return Err(invalid("diary_entry must be an object or null"));
        }
        let diary_id = text(diary, "diary_id");
        if diary_id.is_empty() {
            return Err(invalid("diary_id is required"));
        }
        if let Some(previous) = by_id.get(diary_id) {
            if previous.metadata["memory_type"] != "DreamDiary" {
                return Err(invalid("diary cannot replace another memory type"));
            }
            guard(diary_id, &by_id, snapshots)?;
        }
        let mut content = vec![
            text(diary, "title").to_owned(),
            text(diary, "summary").to_owned(),
        ];
        if !text(diary, "dream_entry").is_empty() {
            content.push(text(diary, "dream_entry").into());
        }
        let events = diary["context_events"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if !events.is_empty() {
            let lines = events
                .iter()
                .map(|e| {
                    format!(
                        "- {}: {}",
                        e["label"]
                            .as_str()
                            .or_else(|| e["key"].as_str())
                            .or_else(|| e["context_id"].as_str())
                            .unwrap_or("Context"),
                        text(e, "summary")
                    )
                    .trim()
                    .to_owned()
                })
                .collect::<Vec<_>>()
                .join("\n");
            content.push(format!("Context updates:\n{lines}"));
        }
        let mut metadata = json!({"type":"dream_diary","memory_type":"DreamDiary","status":diary.get("status").cloned().unwrap_or(json!("completed")),"source":"system","title":diary["title"],"summary":diary["summary"],"dream_entry":diary.get("dream_entry").cloned().unwrap_or(json!("")),"motive":diary["motive"],"context_events":events,"themes":diary.get("themes").cloned().unwrap_or(json!([])),"tags":["dream","diary"],"created_at":diary.get("created_at").cloned().unwrap_or(json!(now())),"updated_at":now(),"user_id":identity.user_id,"session_id":identity.session_id.clone().unwrap_or_default(),"actions_summary":actions.iter().map(|a|json!({"type":a["action_type"],"target":a["target_memory_type"],"rationale":a["rationale"]})).collect::<Vec<_>>(),"info":{"cluster_id":result["cluster_id"],"mem_cube_id":identity.cube_id,"pending_memory_ids":pending}});
        if matches!(diary["provenance"].as_str(), Some("model" | "fallback")) {
            metadata["provenance"] = diary["provenance"].clone();
        }
        let mut row = fresh(
            identity,
            &session,
            diary_id.into(),
            content.join("\n\n"),
            metadata,
        );
        if let Some(previous) = by_id.get(diary_id) {
            row.thread_id = previous.thread_id.clone();
        }
        writes.insert(diary_id.into(), row);
    }
    Ok(writes.into_values().collect())
}
pub(crate) async fn persist_with_run(
    api: &MemoryApi,
    identity: &MemoryIdentity,
    writes: Vec<MemoryEntry>,
    existing: &[MemoryEntry],
    pending: &[String],
    mut snapshots: BTreeMap<String, MemoryEntry>,
    hooks: &[Arc<dyn DreamPersistenceHook>],
    run: Option<(&str, i64)>,
) -> Result<(), MemoryApiError> {
    if writes.is_empty() {
        if let Some((task, through)) = run {
            api.sqlite_store()
                .commit_dream_outputs(
                    &identity.access(),
                    &identity.cube_id,
                    Vec::new(),
                    &[],
                    task,
                    through,
                )
                .await?;
        }
        return Ok(());
    }
    let mut results = results_from_writes(&writes);
    let keys = hook_keys(hooks).map_err(MemoryApiError::Validation)?;
    for hook in hooks {
        if let Err(error) = hook.before_persist(&identity.cube_id, &mut results) {
            tracing::warn!(%error,"Dream before_persist hook failed");
        }
    }
    let writes = plan_results(
        identity,
        &results,
        existing,
        &writes,
        pending,
        &mut snapshots,
    )?;
    for entry in &writes {
        api.sqlite_store()
            .ensure_session(&entry.thread_id, std::path::Path::new("."))
            .await?;
    }
    let sources = snapshots.into_values().collect::<Vec<_>>();
    if let Some((task, through)) = run {
        api.sqlite_store()
            .stage_dream_plan(
                &identity.access(),
                &identity.cube_id,
                task,
                &poem_db::memos_dream_plan::DreamCommitPlan {
                    through_sequence: through,
                    writes: writes.clone(),
                    sources: sources.clone(),
                    hook_results: (!hooks.is_empty()).then(|| delivery_payload(&keys, &results)),
                },
            )
            .await?;
        api.sqlite_store()
            .commit_dream_outputs(
                &identity.access(),
                &identity.cube_id,
                writes,
                &sources,
                task,
                through,
            )
            .await?;
    } else {
        api.sqlite_store()
            .save_memories_in_cube_from_sources(
                &identity.access(),
                &identity.cube_id,
                writes,
                &sources,
            )
            .await?;
    }
    if run.is_some() {
        if let Err(error) = drain_after_hooks(api, identity, hooks).await {
            tracing::warn!(%error, "Dream committed hook batch awaits retry");
        }
        return Ok(());
    }
    for hook in hooks {
        if let Err(error) = hook.after_persist(&identity.cube_id, &mut results) {
            tracing::warn!(%error,"Dream after_persist hook failed");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn durable_delivery_requires_original_ordered_callback_configuration() {
        let keys = vec!["audit:v1".into(), "index:v2".into()];
        let original = vec![json!({"cluster_id":"c", "actions":[]})];
        let payload = delivery_payload(&keys, &original);
        for changed in [
            vec!["audit:v1".into()],
            vec!["index:v2".into(), "audit:v1".into()],
            vec!["audit:v1".into(), "index:v3".into()],
        ] {
            let mut batch = payload.clone();
            assert!(unpack_delivery(&mut batch, &changed).is_err());
            assert_eq!(batch, payload);
        }
        let mut batch = payload;
        unpack_delivery(&mut batch, &keys).unwrap();
        assert_eq!(batch, original);
        let mut legacy = original.clone();
        unpack_delivery(&mut legacy, &keys).unwrap();
        assert_eq!(legacy, original);
        let mut corrupt = vec![json!({(DELIVERY_ENVELOPE): {"hooks": keys}})];
        assert!(unpack_delivery(&mut corrupt, &keys).is_err());
    }

    #[test]
    fn ambiguous_callback_keys_are_rejected_before_persistence() {
        struct Hook;
        impl DreamPersistenceHook for Hook {}
        let callbacks: Vec<Arc<dyn DreamPersistenceHook>> = vec![Arc::new(Hook), Arc::new(Hook)];
        assert!(hook_keys(&callbacks).is_err());
    }

    #[tokio::test]
    async fn changed_callback_configuration_retains_committed_batch_without_dispatch() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Replacement(AtomicUsize);
        impl DreamPersistenceHook for Replacement {
            fn after_persist(&self, _: &str, _: &mut Vec<Value>) -> Result<(), String> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("configuration.sqlite");
        let api = MemoryApi::open(&path).await.unwrap();
        let identity = identity();
        api.create_cube(crate::CreateCubeRequest {
            identity: identity.clone(),
            name: None,
            path: None,
        })
        .await
        .unwrap();
        api.sqlite_store()
            .claim_dream_run(&identity.access(), "u", "c", "configuration")
            .await
            .unwrap()
            .unwrap();
        let payload = delivery_payload(&["original:v1".into()], &[json!({"actions":[]})]);
        api.sqlite_store()
            .stage_dream_plan(
                &identity.access(),
                "c",
                "configuration",
                &poem_db::memos_dream_plan::DreamCommitPlan {
                    through_sequence: 0,
                    writes: vec![],
                    sources: vec![],
                    hook_results: Some(payload.clone()),
                },
            )
            .await
            .unwrap();
        api.sqlite_store()
            .commit_dream_outputs(&identity.access(), "c", vec![], &[], "configuration", 0)
            .await
            .unwrap();
        let hook = Arc::new(Replacement(AtomicUsize::new(0)));
        let hooks: Vec<Arc<dyn DreamPersistenceHook>> = vec![hook.clone()];
        assert_eq!(drain_after_hooks(&api, &identity, &hooks).await.unwrap(), 0);
        assert_eq!(hook.0.load(Ordering::SeqCst), 0);
        drop(api);
        let api = MemoryApi::open(&path).await.unwrap();
        let retry = api
            .sqlite_store()
            .claim_dream_hooks(&identity.access(), "c", chrono::Utc::now().timestamp() + 31)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(retry.results, payload);
    }

    fn identity() -> MemoryIdentity {
        MemoryIdentity {
            workspace_id: "w".into(),
            cube_id: "c".into(),
            user_id: Some("u".into()),
            agent_id: None,
            session_id: Some("s".into()),
        }
    }
    fn row(id: &str) -> MemoryEntry {
        fresh(
            &identity(),
            &poem_protocol::SessionId::new("s").unwrap(),
            id.into(),
            "old".into(),
            json!({"memory_type":"LongTermMemory","status":"activated"}),
        )
    }
    fn action(kind: &str, source: &str) -> Value {
        json!({"action_type":kind,"target_memory_type":"InsightMemory","target_memory_id":source,"source_memory_ids":[source],"new_content":"changed","rationale":"answers a question","confidence":0.8,"metadata":{}})
    }
    #[test]
    fn mutable_results_support_all_four_action_types_and_collect_exact_sources() {
        let existing = vec![row("a"), row("b"), row("c")];
        let original = vec![row("unused")];
        let results = vec![
            json!({"cluster_id":"cluster","actions":[action("create","a"),action("update","a"),action("merge","b"),action("archive","c")],"diary_entry":null}),
        ];
        let mut snapshots = BTreeMap::new();
        let planned = plan_results(
            &identity(),
            &results,
            &existing,
            &original,
            &[],
            &mut snapshots,
        )
        .unwrap();
        assert_eq!(snapshots.len(), 3);
        assert_eq!(planned.len(), 5);
        assert_eq!(
            planned.iter().find(|e| e.id == "a").unwrap().value,
            "changed"
        );
        assert_eq!(
            planned.iter().find(|e| e.id == "b").unwrap().metadata["status"],
            "merged"
        );
        assert_eq!(
            planned.iter().find(|e| e.id == "c").unwrap().metadata["status"],
            "archived"
        );
        assert!(planned.iter().all(|e| e.workspace_id == "w"));
        assert!(planned.iter().all(|e| e.metadata["mem_cube_id"] == "c"));
    }
    #[test]
    fn hooks_cannot_introduce_foreign_sources_or_targets() {
        for kind in ["create", "update", "merge", "archive"] {
            let results = vec![json!({"actions":[action(kind,"foreign")],"diary_entry":null})];
            assert!(
                plan_results(
                    &identity(),
                    &results,
                    &[row("a")],
                    &[row("unused")],
                    &[],
                    &mut BTreeMap::new()
                )
                .is_err(),
                "{kind}"
            );
        }
    }
    #[tokio::test]
    async fn durable_after_hooks_retain_original_batch_on_failure_and_preserve_callback_order() {
        use std::sync::{
            Mutex,
            atomic::{AtomicBool, Ordering},
        };
        struct DeliveryHook {
            fail: AtomicBool,
            seen: Mutex<Vec<String>>,
        }
        impl DreamPersistenceHook for DeliveryHook {
            fn after_persist_delivery(
                &self,
                _: &str,
                task: &str,
                results: &mut Vec<Value>,
            ) -> Result<(), String> {
                assert!(results[0].get("observed").is_none());
                results[0]["observed"] = json!(true);
                self.seen.lock().unwrap().push(task.into());
                if self.fail.swap(false, Ordering::SeqCst) {
                    Err("transient failure".into())
                } else {
                    Ok(())
                }
            }
        }
        struct Observer;
        impl DreamPersistenceHook for Observer {
            fn after_persist(&self, _: &str, results: &mut Vec<Value>) -> Result<(), String> {
                assert_eq!(results[0]["observed"], true);
                Ok(())
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let api = MemoryApi::open(dir.path().join("hooks.sqlite"))
            .await
            .unwrap();
        let identity = identity();
        api.create_cube(crate::CreateCubeRequest {
            identity: identity.clone(),
            name: None,
            path: None,
        })
        .await
        .unwrap();
        let hook = Arc::new(DeliveryHook {
            fail: AtomicBool::new(true),
            seen: Default::default(),
        });
        let hooks: Vec<Arc<dyn DreamPersistenceHook>> = vec![hook.clone(), Arc::new(Observer)];
        for task in ["first", "second"] {
            api.sqlite_store()
                .claim_dream_run(&identity.access(), "u", "c", task)
                .await
                .unwrap()
                .unwrap();
            let plan = poem_db::memos_dream_plan::DreamCommitPlan {
                through_sequence: 0,
                writes: vec![],
                sources: vec![],
                hook_results: Some(vec![json!({"cluster_id":"original"})]),
            };
            api.sqlite_store()
                .stage_dream_plan(&identity.access(), "c", task, &plan)
                .await
                .unwrap();
            api.sqlite_store()
                .commit_dream_outputs(&identity.access(), "c", vec![], &[], task, 0)
                .await
                .unwrap();
            assert_eq!(drain_after_hooks(&api, &identity, &[]).await.unwrap(), 0);
            let done = drain_after_hooks(&api, &identity, &hooks).await.unwrap();
            if task == "first" {
                assert_eq!(done, 0);
                let now = chrono::Utc::now().timestamp() + 31;
                let retry = api
                    .sqlite_store()
                    .claim_dream_hooks(&identity.access(), "c", now)
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(retry.results, plan.hook_results.unwrap());
                assert!(
                    api.sqlite_store()
                        .finish_dream_hooks(&identity.access(), "c", task, &retry.token, None, now)
                        .await
                        .unwrap()
                );
            } else {
                assert_eq!(done, 1);
            }
        }
        assert_eq!(*hook.seen.lock().unwrap(), vec!["first", "second"]);
    }

    #[tokio::test]
    async fn before_mutation_controls_commit_and_after_runs_after_commit() {
        use std::sync::Mutex;
        struct Hook(Mutex<Vec<Value>>);
        impl DreamPersistenceHook for Hook {
            fn before_persist(&self, cube: &str, results: &mut Vec<Value>) -> Result<(), String> {
                assert_eq!(cube, "c");
                results[0]["actions"] = json!([action("update", "a")]);
                Ok(())
            }
            fn after_persist(&self, _: &str, results: &mut Vec<Value>) -> Result<(), String> {
                results[0]["after_seen"] = json!(true);
                self.0.lock().unwrap().extend_from_slice(results);
                Ok(())
            }
        }
        struct Observer;
        impl DreamPersistenceHook for Observer {
            fn after_persist(&self, _: &str, results: &mut Vec<Value>) -> Result<(), String> {
                assert_eq!(results[0]["after_seen"], true);
                Ok(())
            }
        }
        let temp = tempfile::tempdir().unwrap();
        let api = MemoryApi::open(temp.path().join("db.sqlite"))
            .await
            .unwrap();
        let identity = identity();
        api.create_cube(crate::CreateCubeRequest {
            identity: identity.clone(),
            name: None,
            path: None,
        })
        .await
        .unwrap();
        let source = row("a");
        api.sqlite_store()
            .ensure_session(&source.thread_id, std::path::Path::new("."))
            .await
            .unwrap();
        api.sqlite_store()
            .save_memories_in_cube(&identity.access(), "c", vec![source.clone()])
            .await
            .unwrap();
        let diary = fresh(
            &identity,
            &source.thread_id,
            "diary".into(),
            "diary".into(),
            json!({"memory_type":"DreamDiary","title":"title","summary":"summary","info":{"cluster_id":"cluster"}}),
        );
        let hook = Arc::new(Hook(Mutex::new(vec![])));
        api.sqlite_store()
            .claim_dream_run(&identity.access(), "u", "c", "hook-commit")
            .await
            .unwrap()
            .unwrap();
        persist_with_run(
            &api,
            &identity,
            vec![diary],
            &[source],
            &[],
            BTreeMap::new(),
            &[hook.clone(), Arc::new(Observer)],
            Some(("hook-commit", 0)),
        )
        .await
        .unwrap();
        assert_eq!(
            hook.0.lock().unwrap()[0]["actions"][0]["action_type"],
            "update"
        );
        let entries = api.list_cube_memories(&identity).await.unwrap();
        assert_eq!(
            entries.iter().find(|e| e.id == "a").unwrap().value,
            "changed"
        );
    }
}
