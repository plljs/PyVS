//! Atomic PostgreSQL feedback plans with scoped snapshots and task receipts.
use super::*;
impl PostgresGraph {
    async fn initialize_feedback_journal(&self) -> Result<(), String> {
        let mut tx = self.pool.begin().await.map_err(error)?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("{}:memos-feedback-schema", self.schema))
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        sqlx::query(&format!("CREATE TABLE IF NOT EXISTS {} (user_name TEXT NOT NULL,scope_key TEXT NOT NULL,task_id TEXT NOT NULL,plan JSONB NOT NULL,result JSONB,PRIMARY KEY(user_name,scope_key,task_id))",self.table("feedback_plans")))
            .execute(&mut *tx).await.map_err(error)?;
        tx.commit().await.map_err(error)
    }
    pub async fn feedback_nodes(&self, ids: &[String]) -> Result<Vec<Value>, String> {
        if self.scope.is_none() {
            return Err("feedback reads require a Cube scope".into());
        }
        Ok(self
            .get_nodes(ids, true)
            .await?
            .into_iter()
            .map(|mut node| {
                node["_source_snapshot"] = node.clone();
                node
            })
            .collect())
    }
    pub async fn feedback_result(&self, task: &str) -> Result<Option<Value>, String> {
        text(task, "feedback task")?;
        if self.scope.is_none() {
            return Err("feedback receipts require a Cube scope".into());
        }
        let exists: Option<String> = sqlx::query_scalar("SELECT to_regclass($1)::text")
            .bind(self.table("feedback_plans"))
            .fetch_one(&self.pool)
            .await
            .map_err(error)?;
        if exists.is_none() {
            return Ok(None);
        }
        let result: Option<Option<Json<Value>>> = sqlx::query_scalar(&format!(
            "SELECT result FROM {} WHERE user_name=$1 AND scope_key=$2 AND task_id=$3",
            self.table("feedback_plans")
        ))
        .bind(&self.tenant)
        .bind(self.organization_scope_key()?)
        .bind(task)
        .fetch_optional(&self.pool)
        .await
        .map_err(error)?;
        Ok(result.flatten().map(|result| result.0))
    }
    pub async fn apply_feedback_plan(
        &self,
        task: &str,
        updates: &[Value],
        additions: &[Value],
    ) -> Result<Value, String> {
        text(task, "feedback task")?;
        let scope = self
            .scope
            .as_ref()
            .ok_or("feedback commits require a Cube scope")?;
        validate_plan(updates, additions, scope)?;
        let prepared_additions = additions
            .iter()
            .map(|node| self.prepare(node))
            .collect::<Result<Vec<_>, _>>()?;
        if prepared_additions
            .iter()
            .any(|node| node.embedding.is_none())
        {
            return Err("feedback additions require embeddings".into());
        }
        self.initialize_feedback_journal().await?;
        let mut tx = self.pool.begin().await.map_err(error)?;
        let key = self.organization_scope_key()?;
        let plan = json!({"updates":updates,"additions":additions});
        sqlx::query(&format!("INSERT INTO {} (user_name,scope_key,task_id,plan) VALUES ($1,$2,$3,$4) ON CONFLICT(user_name,scope_key,task_id) DO NOTHING",self.table("feedback_plans")))
            .bind(&self.tenant).bind(&key).bind(task).bind(Json(plan)).execute(&mut *tx).await.map_err(error)?;
        let row = sqlx::query(&format!(
            "SELECT result FROM {} WHERE user_name=$1 AND scope_key=$2 AND task_id=$3 FOR UPDATE",
            self.table("feedback_plans")
        ))
        .bind(&self.tenant)
        .bind(&key)
        .bind(task)
        .fetch_one(&mut *tx)
        .await
        .map_err(error)?;
        if let Some(result) = row
            .try_get::<Option<Json<Value>>, _>("result")
            .map_err(error)?
        {
            tx.commit().await.map_err(error)?;
            return Ok(result.0);
        }
        // Row locks protect the complete source preimage against ordinary edits.
        // The edge-table lock also fences ordinary edge writers that do not take
        // source row locks; it is acquired after source locks to match graph writes.
        let mut statement = Statement::default();
        let boundary = statement.scoped(&self.tenant, Some(scope), "m");
        let ids = updates
            .iter()
            .map(|update| update["expected"]["id"].clone())
            .collect::<Vec<_>>();
        let ids = statement.json(json!(ids));
        statement.sql = format!(
            "SELECT {} AS value FROM {} m WHERE {boundary} AND m.id IN (SELECT jsonb_array_elements_text({ids})) ORDER BY m.id FOR UPDATE OF m",
            self.select_node("m", true),
            self.table("memories")
        );
        let current = rows(&mut *tx, &statement)
            .await?
            .into_iter()
            .map(|node| (node["id"].as_str().unwrap().to_owned(), node))
            .collect::<std::collections::BTreeMap<_, _>>();
        if updates.iter().any(|update| {
            current.get(update["expected"]["id"].as_str().unwrap()) != Some(&update["expected"])
        }) {
            return Err("feedback source changed or left authorized PostgreSQL scope".into());
        }
        sqlx::query(&format!("LOCK TABLE {} IN SHARE MODE", self.table("edges")))
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        for update in updates {
            let id = update["expected"]["id"].as_str().unwrap();
            if update["allow_edges"] != true {
                let linked: bool = sqlx::query_scalar(&format!(
                    "SELECT EXISTS(SELECT 1 FROM {} WHERE source_id=$1 OR target_id=$1)",
                    self.table("edges")
                ))
                .bind(id)
                .fetch_one(&mut *tx)
                .await
                .map_err(error)?;
                if linked {
                    return Err("feedback semantic target acquired graph edges".into());
                }
            }
            let mut node = update["expected"].clone();
            node["memory"] = update["fields"]["memory"].clone();
            for (key, value) in update["fields"].as_object().unwrap() {
                if key != "memory" {
                    node["metadata"][key] = value.clone();
                }
            }
            node["metadata"]["updated_at"] = json!(Utc::now().to_rfc3339());
            if update["archive_only"] != true {
                node["metadata"]["covered_history"] = json!(id);
            }
            let node = self.prepare(&node)?;
            let mut statement = Statement::default();
            let boundary = statement.scoped(&self.tenant, Some(scope), "m");
            let id = statement.scalar(id);
            let memory = statement.scalar(node.memory);
            let properties = statement.json(node.properties);
            let embedding = statement.scalar(
                node.embedding
                    .ok_or("feedback revision requires embedding")?,
            );
            statement.sql = format!(
                "UPDATE {} m SET memory={memory},properties={properties},embedding={embedding}::vector,updated_at=NOW() WHERE {boundary} AND m.id={id}",
                self.table("memories")
            );
            if execute(&mut *tx, &statement).await? != 1 {
                return Err("feedback source disappeared during PostgreSQL commit".into());
            }
        }
        for node in &prepared_additions {
            if execute(&mut *tx, &self.node_insert_statement(node, false)).await? != 1 {
                return Err("feedback addition ID already exists".into());
            }
        }
        let result = plan_result(updates, additions)?;
        sqlx::query(&format!(
            "UPDATE {} SET result=$4 WHERE user_name=$1 AND scope_key=$2 AND task_id=$3",
            self.table("feedback_plans")
        ))
        .bind(&self.tenant)
        .bind(&key)
        .bind(task)
        .bind(Json(result.clone()))
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        tx.commit().await.map_err(error)?;
        Ok(result)
    }
}

pub(crate) fn validate_plan(
    updates: &[Value],
    additions: &[Value],
    scope: &CubeScope,
) -> Result<(), String> {
    if updates.len() + additions.len() > 1000 {
        return Err("feedback plan exceeds limit".into());
    }
    let mut ids = std::collections::BTreeSet::new();
    for update in updates {
        let expected = &update["expected"];
        let id = expected["id"]
            .as_str()
            .ok_or("feedback source ID missing")?;
        text(id, "feedback source")?;
        if !ids.insert(id)
            || expected["metadata"]["user_id"] != scope.user_id
            || expected["metadata"]["mem_cube_id"] != scope.mem_cube_id
        {
            return Err("feedback source scope mismatch or duplicate target".into());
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
            return Err("feedback update fields invalid".into());
        }
        if !fields
            .get("embedding")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                !items.is_empty()
                    && items
                        .iter()
                        .all(|item| item.as_f64().is_some_and(f64::is_finite))
            })
        {
            return Err("feedback update embedding must be finite and nonempty".into());
        }
        if fields.get("tags").is_some_and(|tags| {
            !tags
                .as_array()
                .is_some_and(|tags| tags.iter().all(Value::is_string))
        }) {
            return Err("feedback tags must be strings".into());
        }
    }
    for addition in additions {
        let id = addition["id"]
            .as_str()
            .ok_or("feedback addition ID missing")?;
        text(id, "feedback addition")?;
        if !ids.insert(id)
            || addition["metadata"]["user_id"] != scope.user_id
            || addition["metadata"]["mem_cube_id"] != scope.mem_cube_id
        {
            return Err("feedback addition scope mismatch or duplicate ID".into());
        }
        if !addition["memory"]
            .as_str()
            .is_some_and(|text| !text.trim().is_empty())
        {
            return Err("feedback addition content missing".into());
        }
    }
    Ok(())
}
pub(crate) fn plan_result(updates: &[Value], additions: &[Value]) -> Result<Value, String> {
    let mut updated=updates.iter().filter(|update| update["archive_only"]!=true).map(|update| json!({"id":update["expected"]["id"],"text":update["fields"]["memory"],"origin_memory":update["expected"]["memory"],"archived_id":update["expected"]["id"]})).collect::<Vec<_>>();
    let mut added = Vec::new();
    for addition in additions {
        if let Some(original) = addition["feedback_replaces"].as_str() {
            if !updates.iter().any(|update| {
                update["expected"]["id"].as_str() == Some(original)
                    && update["archive_only"] == true
            }) {
                return Err("feedback replacement lacks archived source".into());
            }
            updated.push(json!({"id":addition["id"],"text":addition["memory"],"archived_id":original,"origin_memory":addition["origin_memory"]}));
        } else {
            added.push(json!({"id":addition["id"],"text":addition["memory"]}));
        }
    }
    Ok(json!({"add":added,"update":updated}))
}
