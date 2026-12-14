//! Trusted Neo4j Dream binding used by the existing Dream pipeline.
//! Model algorithms stay in http_dream; graph snapshots never become SQLite memories.
use crate::MemoryIdentity;
use poem_api::memos_neo4j::{Neo4jHttp, TenantGraph};
use poem_db::MemoryEntry;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone)]
pub(crate) struct GraphDreamRuntime {
    graph: Arc<TenantGraph>,
    identity: MemoryIdentity,
    scope: Map<String, Value>,
    backend_identity: String,
    allow_write: bool,
}

pub(crate) struct GraphDreamSnapshot {
    pub entries: Vec<MemoryEntry>,
    runtime: GraphDreamRuntime,
    originals: BTreeMap<String, (MemoryEntry, Value)>,
}

fn lifecycle_timestamp(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| {
        value.as_str().and_then(|text| {
            text.parse().ok().or_else(|| {
                chrono::DateTime::parse_from_rfc3339(text)
                    .ok()
                    .map(|date| date.timestamp())
            })
        })
    })
}

fn restore_graph_metadata(metadata: &mut Value) {
    // Neo4j stores nested Dream structures as JSON property strings. Restore
    // the same objects consumed by the existing context/hook/diary algorithms;
    // the untouched raw graph properties remain separately captured for CAS.
    for key in ["info", "internal_info", "motive"] {
        if let Some(text) = metadata[key].as_str() {
            if let Ok(value @ Value::Object(_)) = serde_json::from_str::<Value>(text) {
                metadata[key] = value;
            }
        }
    }
    for key in ["dream_actions", "context_events", "actions_summary"] {
        if let Some(items) = metadata[key].as_array_mut() {
            for item in items {
                if let Some(text) = item.as_str() {
                    if let Ok(value @ Value::Object(_)) = serde_json::from_str::<Value>(text) {
                        *item = value;
                    }
                }
            }
        }
    }
}

/// Only trusted internal Cube configuration chooses a server or credentials.
/// The caller checks current registry authorization before and after blocking I/O.
pub(crate) fn bind(
    context: &poem_cli::CliContext,
    identity: &MemoryIdentity,
) -> Result<Option<GraphDreamRuntime>, String> {
    let Some(value) = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryCubes")
        .and_then(Value::as_object)
        .and_then(|cubes| cubes.get(&identity.cube_id))
    else {
        return Ok(None);
    };
    if identity.workspace_id != poem_cli::memory::memory_workspace_id(&context.workspace_root) {
        return Err("Dream graph workspace differs from configured workspace".into());
    }
    let user = identity
        .user_id
        .as_deref()
        .ok_or("Dream graph requires a user")?;
    let config = poem_config::memos_cube_config::GeneralMemCubeConfig::parse_with_directory(
        value,
        &std::env::vars().collect(),
        &context.workspace_root,
    )?;
    if config.settings.user_id != user || config.settings.cube_id != identity.cube_id {
        return Err("Dream graph Cube configuration ownership mismatch".into());
    }
    if !matches!(
        config.text_mem.backend.as_str(),
        "tree_text" | "simple_tree_text"
    ) {
        return Err("Dream remote write-back requires a graph tree Text slot".into());
    }
    let tree = config
        .text_mem
        .tree
        .as_ref()
        .ok_or("Dream graph tree configuration missing")?;
    let graph = tree
        .graph_db
        .neo4j_config()
        .ok_or("Dream remote write-back currently requires Neo4j")?;
    if graph.use_multi_db || graph.auto_create {
        return Err("Dream graph requires an explicit existing logical Neo4j tenant".into());
    }
    let poem_config::memos_graph_config::GraphUri::Single(endpoint) = &graph.uri else {
        return Err("Dream graph requires one Neo4j endpoint".into());
    };
    let tenant = graph
        .user_name
        .clone()
        .filter(|name| !name.is_empty())
        .ok_or("Dream graph tenant missing")?;
    let guard = poem_cli::runtime::model_api_network_guard(context);
    #[cfg(test)]
    let guard = guard.with_loopback_for_tests();
    let client = Neo4jHttp::new(
        endpoint,
        &graph.db_name,
        graph.user.clone(),
        graph.password.clone(),
        guard,
        context.timeout,
    )?;
    // Bind persisted plans to storage identity, while permitting credentials to
    // rotate for that same namespace. No secret or credential hash is persisted.
    let backend_identity = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&json!({
                "backend":"neo4j", "endpoint":endpoint,"database":graph.db_name,"tenant":tenant,
                "workspace":identity.workspace_id,"cube":identity.cube_id,"user":user,
            }))
            .map_err(|error| error.to_string())?
        )
    );
    Ok(Some(GraphDreamRuntime {
        graph: Arc::new(TenantGraph::new(client, tenant)?),
        identity: identity.clone(),
        scope: json!({"user_id":user,"mem_cube_id":identity.cube_id})
            .as_object()
            .unwrap()
            .clone(),
        backend_identity,
        allow_write: context.allow_write,
    }))
}

impl GraphDreamRuntime {
    pub(crate) fn snapshot(self) -> Result<GraphDreamSnapshot, String> {
        let rows = self.graph.dream_snapshot(&self.scope)?;
        let session = poem_protocol::SessionId::new(
            self.identity
                .session_id
                .as_deref()
                .unwrap_or("memos-dream-graph"),
        )
        .map_err(|error| error.to_string())?;
        let mut entries = Vec::new();
        let mut originals = BTreeMap::new();
        for row in rows {
            let id = row["id"]
                .as_str()
                .ok_or("Dream graph snapshot ID missing")?
                .to_owned();
            let raw = row["_source_snapshot"]
                .as_object()
                .ok_or("Dream raw source properties missing")?;
            let mut entry = MemoryEntry::new(
                session.clone(),
                poem_db::MemoryScope::Project,
                id.clone(),
                row["memory"]
                    .as_str()
                    .ok_or("Dream graph memory missing")?
                    .to_owned(),
            )
            .with_ownership(
                self.identity.workspace_id.clone(),
                self.identity.user_id.clone(),
                self.identity.agent_id.clone(),
            );
            entry.id = id.clone();
            entry.metadata = row["metadata"].clone();
            restore_graph_metadata(&mut entry.metadata);
            entry.metadata["mem_cube_id"] = self.identity.cube_id.clone().into();
            entry.metadata["memory_mode"] = "memos".into();
            if entry
                .metadata
                .get("deleted_at")
                .is_some_and(|value| !value.is_null() && value != "")
            {
                entry.deleted_at =
                    Some(lifecycle_timestamp(&entry.metadata["deleted_at"]).unwrap_or(0));
            }
            if entry
                .metadata
                .get("expires_at")
                .is_some_and(|value| !value.is_null() && value != "")
            {
                entry.expires_at = Some(
                    lifecycle_timestamp(&entry.metadata["expires_at"])
                        .ok_or("invalid Dream graph expiration timestamp")?,
                );
            }
            entry.validate()?;
            if originals
                .insert(id, (entry.clone(), Value::Object(raw.clone())))
                .is_some()
            {
                return Err("duplicate Dream graph snapshot ID".into());
            }
            if entry.is_recallable() {
                entries.push(entry);
            }
        }
        Ok(GraphDreamSnapshot {
            entries,
            runtime: self,
            originals,
        })
    }

    /// Reopen/replay exactly the graph task selected before the remote write.
    /// Local recovery may change its lease task ID; remote.task_id stays stable.
    pub(crate) fn replay(&self, remote: &Value) -> Result<Value, String> {
        if !self.allow_write {
            return Err("Dream graph write-back is disabled".into());
        }
        if remote["backend_identity"] != self.backend_identity {
            return Err(
                "Dream graph plan belongs to a different configured storage namespace".into(),
            );
        }
        let task = remote["task_id"]
            .as_str()
            .ok_or("Dream remote task ID missing")?;
        self.graph
            .apply_dream_plan(task, &self.scope, &remote["plan"])
    }
}

impl GraphDreamSnapshot {
    /// Validate all planner source entries against private captured backend
    /// snapshots. HTTP metadata can never inject raw source properties.
    pub(crate) fn reserve(
        &self,
        graph_task: &str,
        writes: &[MemoryEntry],
        sources: &[MemoryEntry],
        hook_results: Option<Vec<Value>>,
    ) -> Result<Value, String> {
        if !self.runtime.allow_write {
            return Err("Dream graph write-back is disabled".into());
        }
        let mut raw = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for source in sources {
            let Some((original, snapshot)) = self.originals.get(&source.id) else {
                return Err("Dream source was not captured from this graph".into());
            };
            if original != source || !seen.insert(source.id.clone()) {
                return Err("Dream graph source snapshot was changed or duplicated".into());
            }
            raw.push(snapshot.clone());
        }
        let mut nodes = Vec::new();
        for entry in writes {
            // Planned archive/merge writes deliberately change lifecycle status.
            // Authorize immutable ACL separately from candidate recallability.
            if !entry.is_acl_authorized_for(&self.runtime.identity.access())
                || entry.metadata["mem_cube_id"] != self.runtime.identity.cube_id
            {
                return Err("Dream graph write outside authorized Cube".into());
            }
            if self.originals.contains_key(&entry.id) && !seen.contains(&entry.id) {
                return Err("Dream graph update lacks original source snapshot".into());
            }
            nodes.push(json!({"id":entry.id,"memory":entry.value,"metadata":entry.metadata}));
        }
        let proposed = json!({"sources":raw,"nodes":nodes,"hook_results":hook_results});
        let selected =
            self.runtime
                .graph
                .reserve_dream_plan(graph_task, &self.runtime.scope, &proposed)?;
        Ok(
            json!({"backend_identity":self.runtime.backend_identity,"task_id":graph_task,"plan":selected}),
        )
    }
}
