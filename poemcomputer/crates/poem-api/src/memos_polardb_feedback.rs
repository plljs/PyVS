//! Feedback revision/creation and durable result receipts in one AGE transaction.
use super::*;
impl PolarDbGraph {
    fn feedback_table(&self) -> String {
        format!("\"{}\".\"_poem_feedback_plans\"", self.graph)
    }
    async fn initialize_feedback_journal(&self) -> Result<(), String> {
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("polardb-initialize:{}", self.graph))
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
        sqlx::query(&format!("CREATE TABLE IF NOT EXISTS {} (user_name TEXT NOT NULL,user_id TEXT NOT NULL,cube_id TEXT NOT NULL,task_id TEXT NOT NULL,plan JSONB NOT NULL,result JSONB,PRIMARY KEY(user_name,user_id,cube_id,task_id))",self.feedback_table()))
            .execute(&mut *tx).await.map_err(failure)?;
        tx.commit().await.map_err(failure)
    }
    pub async fn feedback_nodes(&self, ids: &[String]) -> Result<Vec<Value>, String> {
        Ok(self
            .get_nodes(ids)
            .await?
            .into_iter()
            .map(|mut node| {
                node["_source_snapshot"] = node.clone();
                node
            })
            .collect())
    }
    pub async fn feedback_result(&self, task: &str) -> Result<Option<Value>, String> {
        organization_identity(task, task)?;
        let exists: Option<String> = sqlx::query_scalar("SELECT to_regclass($1)::text")
            .bind(self.feedback_table())
            .fetch_one(&self.connection.pool)
            .await
            .map_err(failure)?;
        if exists.is_none() {
            return Ok(None);
        }
        let result: Option<Option<Value>> = sqlx::query_scalar(&format!(
            "SELECT result FROM {} WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND task_id=$4",
            self.feedback_table()
        ))
        .bind(&self.tenant)
        .bind(&self.scope.user_id)
        .bind(&self.scope.mem_cube_id)
        .bind(task)
        .fetch_optional(&self.connection.pool)
        .await
        .map_err(failure)?;
        Ok(result.flatten())
    }
    pub async fn apply_feedback_plan(
        &self,
        task: &str,
        updates: &[Value],
        additions: &[Value],
    ) -> Result<Value, String> {
        organization_identity(task, task)?;
        crate::memos_postgres::feedback::validate_plan(updates, additions, &self.scope)?;
        let data = json!({"nodes":additions,"edges":[]});
        let validated = snapshot(&data, self.dimension, &self.scope())?;
        for node in validated.nodes {
            if embedding(&node["metadata"]["embedding"], self.dimension)?.is_none() {
                return Err("feedback addition embedding missing".into());
            }
        }
        let result = crate::memos_postgres::feedback::plan_result(updates, additions)?;
        self.initialize_feedback_journal().await?;
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        self.lock_scope(&mut tx).await?;
        sqlx::query(&format!("INSERT INTO {} (user_name,user_id,cube_id,task_id,plan) VALUES ($1,$2,$3,$4,$5) ON CONFLICT(user_name,user_id,cube_id,task_id) DO NOTHING",self.feedback_table()))
            .bind(&self.tenant).bind(&self.scope.user_id).bind(&self.scope.mem_cube_id).bind(task).bind(json!({"updates":updates,"additions":additions})).execute(&mut *tx).await.map_err(failure)?;
        let prior:Option<Value>=sqlx::query_scalar(&format!("SELECT result FROM {} WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND task_id=$4 FOR UPDATE",self.feedback_table()))
            .bind(&self.tenant).bind(&self.scope.user_id).bind(&self.scope.mem_cube_id).bind(task).fetch_one(&mut *tx).await.map_err(failure)?;
        if let Some(result) = prior {
            tx.commit().await.map_err(failure)?;
            return Ok(result);
        }
        let ids = updates
            .iter()
            .map(|update| update["expected"]["id"].as_str().unwrap())
            .chain(additions.iter().map(|node| node["id"].as_str().unwrap()))
            .collect::<std::collections::BTreeSet<_>>();
        for id in ids {
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
                .bind(format!("{}:{id}", self.graph))
                .execute(&mut *tx)
                .await
                .map_err(failure)?;
        }
        // Sources are read with the same projection used to capture snapshots.
        // The scope lock coordinates native writers; row and edge-table locks
        // also fence ordinary SQL updates and edge changes at the commit boundary.
        let mut ordered = updates.iter().collect::<Vec<_>>();
        ordered.sort_by_key(|update| update["expected"]["id"].as_str().unwrap());
        for update in &ordered {
            let id = update["expected"]["id"].as_str().unwrap();
            let sql = format!(
                "SELECT {} FROM (SELECT properties::text::jsonb AS p,{} FROM {} WHERE properties::text::jsonb @> $1::jsonb AND properties::text::jsonb->>'id'=$2 FOR UPDATE) n",
                self.projection(),
                vector_column(self.dimension)?,
                self.table()
            );
            let current: Option<Value> = sqlx::query_scalar(&sql)
                .bind(self.scope())
                .bind(id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(failure)?;
            if current.as_ref() != Some(&update["expected"])
                || update["expected"]["metadata"]["delete_time"]
                    .as_str()
                    .is_some_and(|value| !value.is_empty())
            {
                return Err(
                    "feedback source changed, deleted or left authorized PolarDB scope".into(),
                );
            }
        }
        sqlx::query(&format!(
            "LOCK TABLE \"{}\".\"_ag_label_edge\" IN SHARE MODE",
            self.graph
        ))
        .execute(&mut *tx)
        .await
        .map_err(failure)?;
        for update in ordered {
            let id = update["expected"]["id"].as_str().unwrap();
            if update["allow_edges"] != true {
                let linked:bool=sqlx::query_scalar(&format!("SELECT EXISTS(SELECT 1 FROM \"{}\".\"_ag_label_edge\" e JOIN {} n ON e.start_id=n.id OR e.end_id=n.id WHERE n.properties::text::jsonb @> $1::jsonb AND n.properties::text::jsonb->>'id'=$2)",self.graph,self.table()))
                    .bind(self.scope()).bind(id).fetch_one(&mut *tx).await.map_err(failure)?;
                if linked {
                    return Err("feedback semantic target acquired AGE graph edges".into());
                }
            }
            let mut fields = update["fields"].clone();
            fields["updated_at"] = json!(chrono::Utc::now().to_rfc3339());
            if update["archive_only"] != true {
                fields["covered_history"] = json!(id);
            }
            let (patch, vector) = update_fields(fields, &self.scope())?;
            let vector = vector
                .map(|value| embedding(&value, self.dimension))
                .transpose()?
                .flatten()
                .ok_or("feedback revision embedding missing")?;
            let column = vector_column(self.dimension)?;
            let sql = format!(
                "UPDATE {} SET properties=((properties::text::jsonb || $3::jsonb)::text)::ag_catalog.agtype,{column}=$4::text::vector({}) WHERE properties::text::jsonb @> $1::jsonb AND properties::text::jsonb->>'id'=$2",
                self.table(),
                self.dimension
            );
            if sqlx::query(&sql)
                .bind(self.scope())
                .bind(id)
                .bind(patch)
                .bind(vector)
                .execute(&mut *tx)
                .await
                .map_err(failure)?
                .rows_affected()
                != 1
            {
                return Err("feedback source disappeared during AGE commit".into());
            }
        }
        for node in validated.nodes {
            let id = node["id"].as_str().unwrap();
            let exists:bool=sqlx::query_scalar(&format!("SELECT EXISTS(SELECT 1 FROM {} WHERE id=ag_catalog._make_graph_id($1::name,'Memory'::name,$2::text::cstring))",self.table()))
                .bind(&self.graph).bind(id).fetch_one(&mut *tx).await.map_err(failure)?;
            if exists {
                return Err("feedback AGE addition ID already exists".into());
            }
            // INSERT-only is intentional. Native generic add is an upsert and
            // can delete/reinsert a colliding graph identity; feedback must never
            // overwrite an existing ID even when an ordinary writer races it.
            let mut properties = node["metadata"].as_object().unwrap().clone();
            let vector = embedding(
                &properties.remove("embedding").unwrap_or(Value::Null),
                self.dimension,
            )?
            .ok_or("feedback addition embedding missing")?;
            properties.insert("id".into(), json!(id));
            properties.insert("memory".into(), node["memory"].clone());
            for (key, value) in self.scope().as_object().unwrap() {
                properties.insert(key.clone(), value.clone());
            }
            let now = chrono::Utc::now().to_rfc3339();
            properties.entry("created_at").or_insert(json!(now));
            properties.insert("updated_at".into(), json!(now));
            let sql = format!(
                "INSERT INTO {} (id,properties,{}) VALUES (ag_catalog._make_graph_id($1::name,'Memory'::name,$2::text::cstring),$3::text::ag_catalog.agtype,$4::text::vector({}))",
                self.table(),
                vector_column(self.dimension)?,
                self.dimension
            );
            sqlx::query(&sql)
                .bind(&self.graph)
                .bind(id)
                .bind(Value::Object(properties).to_string())
                .bind(vector)
                .execute(&mut *tx)
                .await
                .map_err(failure)?;
        }
        sqlx::query(&format!("UPDATE {} SET result=$5 WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND task_id=$4",self.feedback_table()))
            .bind(&self.tenant).bind(&self.scope.user_id).bind(&self.scope.mem_cube_id).bind(task).bind(result.clone()).execute(&mut *tx).await.map_err(failure)?;
        tx.commit().await.map_err(failure)?;
        Ok(result)
    }
}
