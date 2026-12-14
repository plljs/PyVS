//! Atomic Cube-scoped feedback plans and durable task receipts.
use super::*;
impl TenantGraph {
    /// Feedback's dedicated lock label needs uniqueness even for an empty Cube.
    /// A missing schema privilege is surfaced; writes never fall back to MERGE
    /// without the constraint needed for concurrent first-time initialization.
    fn feedback_schema(&self) -> Result<(), String> {
        self.client.query("CREATE CONSTRAINT memos_feedback_cube_lock IF NOT EXISTS FOR (g:MemOSFeedbackCube) REQUIRE (g.user_name,g.user_id,g.mem_cube_id) IS UNIQUE", &Map::new(), false)?;
        self.client.query("CREATE CONSTRAINT memos_feedback_memory_identity IF NOT EXISTS FOR (m:Memory) REQUIRE (m.user_name,m.id) IS UNIQUE", &Map::new(), false)?;
        Ok(())
    }

    pub fn apply_feedback_plan_scoped(
        &self,
        task: &str,
        updates: &[Value],
        additions: &[Value],
        scope: &Map<String, Value>,
    ) -> Result<Value, String> {
        validate_id(task)?;
        if updates.len() + additions.len() > 1000
            || ["user_id", "mem_cube_id"].iter().any(|key| {
                !scope
                    .get(*key)
                    .and_then(Value::as_str)
                    .is_some_and(|value| !value.is_empty())
            })
        {
            return Err("feedback plan exceeds limit or lacks immutable Cube scope".into());
        }
        let mut seen = HashSet::new();
        let mut prepared = Vec::new();
        let mut results = Vec::new();
        for update in updates {
            let expected = update["expected"]
                .as_object()
                .ok_or("feedback snapshot missing")?;
            let id = expected
                .get("id")
                .and_then(Value::as_str)
                .ok_or("feedback snapshot ID missing")?;
            validate_id(id)?;
            if !seen.insert(id.to_owned())
                || expected.get("user_name").and_then(Value::as_str) != Some(self.tenant.as_str())
                || scope
                    .iter()
                    .any(|(key, value)| expected.get(key) != Some(value))
            {
                return Err("feedback snapshot scope mismatch or duplicate target".into());
            }
            let fields = update["fields"]
                .as_object()
                .ok_or("feedback fields missing")?;
            if fields.keys().any(|key| {
                !matches!(
                    key.as_str(),
                    "memory"
                        | "key"
                        | "tags"
                        | "embedding"
                        | "background"
                        | "status"
                        | "embedding_model"
                        | "embedding_endpoint"
                        | "embedding_used_backup"
                )
            }) || !fields
                .get("memory")
                .and_then(Value::as_str)
                .is_some_and(|text| !text.trim().is_empty())
            {
                return Err("feedback fields are invalid or change immutable metadata".into());
            }
            if fields.get("embedding").is_some_and(|vector| {
                !vector.as_array().is_some_and(|items| {
                    !items.is_empty()
                        && items
                            .iter()
                            .all(|item| item.as_f64().is_some_and(f64::is_finite))
                })
            }) {
                return Err("feedback embedding must be finite and nonempty".into());
            }
            if fields.get("tags").is_some_and(|tags| {
                !tags
                    .as_array()
                    .is_some_and(|tags| tags.iter().all(Value::is_string))
            }) {
                return Err("feedback tags must be strings".into());
            }
            if update["archive_only"] != true {
                results.push(json!({"id":id,"text":fields["memory"],"origin_memory":expected["memory"],"archived_id":id}));
            }
            prepared.push(json!({"id":id,"expected":expected,"fields":fields,"archive_only":update["archive_only"],"allow_edges":update["allow_edges"]}));
        }
        let now = chrono::Utc::now().to_rfc3339();
        let mut nodes = Vec::new();
        let mut added = Vec::new();
        for addition in additions {
            let id = addition["id"]
                .as_str()
                .ok_or("feedback addition ID missing")?;
            let text = addition["memory"]
                .as_str()
                .filter(|text| !text.trim().is_empty())
                .ok_or("feedback addition content missing")?;
            let metadata = addition["metadata"]
                .as_object()
                .ok_or("feedback addition metadata missing")?;
            if !seen.insert(id.to_owned())
                || scope
                    .iter()
                    .any(|(key, value)| metadata.get(key) != Some(value))
            {
                return Err("feedback addition scope mismatch or duplicate ID".into());
            }
            if !metadata
                .get("embedding")
                .and_then(Value::as_array)
                .is_some_and(|items| {
                    !items.is_empty()
                        && items
                            .iter()
                            .all(|item| item.as_f64().is_some_and(f64::is_finite))
                })
            {
                return Err("feedback addition embedding must be finite and nonempty".into());
            }
            nodes.push(prepare_node(id, text, metadata, &self.tenant, &now, true)?);
            if let Some(original) = addition["feedback_replaces"].as_str() {
                if !updates.iter().any(|update| {
                    update["expected"]["id"].as_str() == Some(original)
                        && update["archive_only"] == true
                }) {
                    return Err("feedback replacement lacks its archived source".into());
                }
                results.push(json!({"id":id,"text":text,"archived_id":original,"origin_memory":addition["origin_memory"]}));
            } else {
                added.push(json!({"id":id,"text":text}));
            }
        }
        let result = json!({"add":added,"update":results});
        self.feedback_schema()?;
        let parameters = json!({"tenant":self.tenant,"task":task,"updates":prepared,"nodes":nodes,"cube_scope":scope,"result":result.to_string()});
        // The unique Cube gate serializes all competing feedback plans, including
        // concurrent ADD into an empty graph and different model outputs for one
        // task. Full source locks/snapshots also protect against ordinary edits.
        let statement = "MERGE (gate:MemOSFeedbackCube {user_name:$tenant,user_id:$cube_scope.user_id,mem_cube_id:$cube_scope.mem_cube_id}) SET gate.serial=coalesce(gate.serial,0)+1 WITH gate OPTIONAL MATCH (r:MemOSFeedbackTask {user_name:$tenant,task_id:$task,user_id:$cube_scope.user_id,mem_cube_id:$cube_scope.mem_cube_id}) WITH collect(r) AS receipts WHERE size(receipts)<=1 CALL { WITH receipts WITH receipts WHERE size(receipts)=1 RETURN receipts[0].result AS result UNION WITH receipts WITH receipts WHERE size(receipts)=0 CALL { WITH receipts UNWIND $updates AS change MATCH (n:Memory {id:change.id,user_name:$tenant}) WHERE all(k IN keys($cube_scope) WHERE n[k]=$cube_scope[k]) WITH change,n ORDER BY n.id SET n.id=n.id RETURN collect({change:change,node:n}) AS checked } WITH checked WHERE size(checked)=size($updates) AND all(pair IN checked WHERE size(keys(pair.node))=size(keys(pair.change.expected)) AND all(k IN keys(pair.change.expected) WHERE CASE WHEN k IN ['created_at','updated_at'] THEN toString(pair.node[k])=toString(datetime(pair.change.expected[k])) ELSE pair.node[k]=pair.change.expected[k] END) AND (pair.change.allow_edges=true OR NOT EXISTS { MATCH (linked:Memory)--() WHERE linked=pair.node })) AND none(node IN $nodes WHERE EXISTS { MATCH (existing:Memory {id:node.id,user_name:$tenant}) }) CALL { WITH checked UNWIND checked AS pair WITH pair.node AS n,pair.change AS change SET n += change.fields,n.updated_at=datetime() FOREACH (_ IN CASE WHEN change.archive_only=true THEN [] ELSE [1] END | SET n.covered_history=n.id) RETURN count(*) AS changed } FOREACH (node IN $nodes | CREATE (added:Memory) SET added=node.metadata,added.id=node.id,added.user_name=$tenant,added.memory=node.memory,added.created_at=datetime(node.created_at),added.updated_at=datetime(node.updated_at)) CREATE (receipt:MemOSFeedbackTask) SET receipt=$cube_scope,receipt.task_id=$task,receipt.user_name=$tenant,receipt.result=$result RETURN receipt.result AS result } RETURN result";
        let rows = self
            .client
            .query(statement, parameters.as_object().unwrap(), false)?;
        if rows.len() != 1 {
            return Err(
                "feedback plan rejected: missing, changed, linked or ambiguous source/addition"
                    .into(),
            );
        }
        serde_json::from_str(
            rows[0]["result"]
                .as_str()
                .ok_or("feedback receipt result missing")?,
        )
        .map_err(|error| error.to_string())
    }

    pub fn apply_feedback_updates_scoped(
        &self,
        task: &str,
        updates: &[Value],
        scope: &Map<String, Value>,
    ) -> Result<Vec<Value>, String> {
        self.apply_feedback_plan_scoped(task, updates, &[], scope)?["update"]
            .as_array()
            .cloned()
            .ok_or_else(|| "invalid feedback update receipt".into())
    }

    pub fn feedback_result_scoped(
        &self,
        task: &str,
        scope: &Map<String, Value>,
    ) -> Result<Option<Value>, String> {
        validate_id(task)?;
        if scope.is_empty() {
            return Err("feedback receipt requires Cube scope".into());
        }
        let rows = self.client.query("MATCH (r:MemOSFeedbackTask {task_id:$task,user_name:$tenant}) WHERE all(k IN keys($cube_scope) WHERE r[k]=$cube_scope[k]) RETURN r.result AS result", json!({"task":task,"tenant":self.tenant,"cube_scope":scope}).as_object().unwrap(), true)?;
        if rows.len() > 1 {
            return Err("duplicate feedback task receipts".into());
        }
        rows.first()
            .map(|row| {
                serde_json::from_str(
                    row["result"]
                        .as_str()
                        .ok_or("feedback receipt result missing")?,
                )
                .map_err(|error| error.to_string())
            })
            .transpose()
    }
    pub fn feedback_results_scoped(
        &self,
        task: &str,
        scope: &Map<String, Value>,
    ) -> Result<Vec<Value>, String> {
        Ok(self
            .feedback_result_scoped(task, scope)?
            .and_then(|result| result["update"].as_array().cloned())
            .unwrap_or_default())
    }
}
