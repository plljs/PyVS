//! Native PostgreSQL + pgvector backend for MemOS. SQL values are always bound.
//! Schema names are validated identifiers; immutable tenant/Cube scope is added
//! independently of caller filters. Multi-record writes use one transaction.
#[path = "memos_postgres_feedback.rs"]
pub(crate) mod feedback;
use chrono::{DateTime, NaiveDateTime, Utc};
use poem_sandbox::NetworkGuard;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::{
    Executor, PgPool, Postgres, Row,
    postgres::{PgConnectOptions, PgPoolOptions, PgSslMode},
    types::Json,
};
use std::time::Duration;

#[derive(Clone, Deserialize)]
pub struct ConnectionConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub database: String,
    pub schema: String,
    pub dimension: usize,
    pub max_connections: u32,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct CubeScope {
    pub user_id: String,
    pub mem_cube_id: String,
}
#[derive(Clone)]
pub struct PostgresGraph {
    pub(crate) pool: PgPool,
    schema: String,
    tenant: String,
    scope: Option<CubeScope>,
    dimension: usize,
}
#[derive(Default)]
struct Statement {
    sql: String,
    args: Vec<Value>,
}
impl Statement {
    fn json(&mut self, value: Value) -> String {
        self.args.push(value);
        format!("${}::jsonb", self.args.len())
    }
    fn scalar(&mut self, value: impl Into<Value>) -> String {
        let p = self.json(value.into());
        format!("({p} #>> '{{}}')")
    }
    fn scoped(&mut self, tenant: &str, scope: Option<&CubeScope>, alias: &str) -> String {
        let p = self.scalar(tenant);
        let mut clause = format!("{alias}.user_name={p}");
        if let Some(scope) = scope {
            let p = self.json(json!(scope));
            clause.push_str(&format!(" AND {alias}.properties @> {p}"));
        }
        clause
    }
}
fn error(error: sqlx::Error) -> String {
    match error.as_database_error().and_then(|e| e.code()) {
        Some(code) => format!("PostgreSQL operation failed (SQLSTATE {code})"),
        None => "PostgreSQL connection or query failed".into(),
    }
}
fn identifier(name: &str) -> bool {
    let mut c = name.chars();
    name.len() <= 63
        && c.next()
            .is_some_and(|c| c == '_' || c.is_ascii_alphabetic())
        && c.all(|c| c == '_' || c.is_ascii_alphanumeric())
}
fn text(value: &str, label: &str) -> Result<(), String> {
    if value.is_empty() || value.len() > 4096 || value.contains('\0') {
        Err(format!("invalid PostgreSQL {label}"))
    } else {
        Ok(())
    }
}
fn vector(value: &Value, dimension: usize) -> Result<Option<String>, String> {
    if value.is_null() {
        return Ok(None);
    }
    let values = value.as_array().ok_or("embedding must be an array")?;
    if values.is_empty() {
        return Ok(None);
    }
    if values.len() != dimension
        || values
            .iter()
            .any(|v| v.as_f64().is_none_or(|n| !n.is_finite()))
    {
        return Err("invalid PostgreSQL embedding dimension or value".into());
    }
    serde_json::to_string(value)
        .map(Some)
        .map_err(|_| "invalid embedding".into())
}
fn timestamp(value: Option<Value>) -> Result<DateTime<Utc>, String> {
    let Some(value) = value else {
        return Ok(Utc::now());
    };
    if value.is_null() {
        return Ok(Utc::now());
    }
    let value = value.as_str().ok_or("PostgreSQL timestamp must be text")?;
    DateTime::parse_from_rfc3339(value)
        .map(|v| v.with_timezone(&Utc))
        .or_else(|_| {
            NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f").map(|v| v.and_utc())
        })
        .map_err(|_| "invalid PostgreSQL timestamp".into())
}
async fn rows<'a, E: Executor<'a, Database = Postgres>>(
    executor: E,
    statement: &Statement,
) -> Result<Vec<Value>, String> {
    let mut query = sqlx::query(&statement.sql);
    for value in &statement.args {
        query = query.bind(Json(value.clone()));
    }
    query
        .fetch_all(executor)
        .await
        .map_err(error)?
        .into_iter()
        .map(|row| row.try_get::<Value, _>("value").map_err(error))
        .collect()
}
async fn execute<'a, E: Executor<'a, Database = Postgres>>(
    executor: E,
    statement: &Statement,
) -> Result<u64, String> {
    let mut query = sqlx::query(&statement.sql);
    for value in &statement.args {
        query = query.bind(Json(value.clone()));
    }
    query
        .execute(executor)
        .await
        .map(|r| r.rows_affected())
        .map_err(error)
}
#[derive(Clone)]
struct Node {
    id: String,
    memory: String,
    properties: Value,
    embedding: Option<String>,
    created: DateTime<Utc>,
    updated: DateTime<Utc>,
}
impl PostgresGraph {
    pub async fn connect(
        config: ConnectionConfig,
        tenant: String,
        scope: Option<CubeScope>,
        guard: NetworkGuard,
        timeout: Duration,
    ) -> Result<Self, String> {
        text(&config.host, "host")?;
        text(&tenant, "tenant")?;
        text(&config.user, "user")?;
        text(&config.database, "database")?;
        if !identifier(&config.schema)
            || config.port == 0
            || !(1..=65536).contains(&config.dimension)
            || !(1..=256).contains(&config.max_connections)
            || timeout.is_zero()
        {
            return Err("invalid PostgreSQL configuration".into());
        }
        if let Some(scope) = &scope {
            text(&scope.user_id, "Cube owner")?;
            text(&scope.mem_cube_id, "Cube ID")?;
        }
        let host = if config.host.contains(':') {
            format!("[{}]", config.host)
        } else {
            config.host.clone()
        };
        let url = format!("https://{host}:{}", config.port);
        guard
            .check_url(&url)
            .map_err(|_| "PostgreSQL endpoint blocked by network policy")?;
        if !guard.should_bypass_proxy(&config.host) && guard.proxy_for(&url).is_some() {
            return Err("PostgreSQL proxy transport is not supported".into());
        }
        let addresses = tokio::time::timeout(
            timeout,
            tokio::net::lookup_host((config.host.as_str(), config.port)),
        )
        .await
        .map_err(|_| "PostgreSQL DNS deadline exceeded")?
        .map_err(|_| "PostgreSQL DNS lookup failed")?
        .collect::<Vec<_>>();
        if addresses.is_empty() {
            return Err("PostgreSQL DNS returned no addresses".into());
        }
        for address in &addresses {
            guard
                .check_url(&format!("https://{address}"))
                .map_err(|_| "PostgreSQL resolved address blocked by network policy")?;
        }
        // Pin the checked IP so pool reconnects cannot repeat an unchecked DNS lookup.
        let options = PgConnectOptions::new()
            .host(&addresses[0].ip().to_string())
            .port(config.port)
            .username(&config.user)
            .password(&config.password)
            .database(&config.database)
            .ssl_mode(PgSslMode::Prefer)
            .application_name("poem-memos")
            .options([("statement_timeout", timeout.as_millis().max(1).to_string())]);
        let pool = PgPoolOptions::new()
            .max_connections(config.max_connections)
            .acquire_timeout(timeout)
            .connect_with(options)
            .await
            .map_err(error)?;
        Ok(Self {
            pool,
            schema: config.schema,
            tenant,
            scope,
            dimension: config.dimension,
        })
    }
    pub fn with_scope(&self, scope: Option<CubeScope>) -> Result<Self, String> {
        if let Some(scope) = &scope {
            text(&scope.user_id, "Cube owner")?;
            text(&scope.mem_cube_id, "Cube ID")?;
        }
        let mut result = self.clone();
        result.scope = scope;
        Ok(result)
    }
    fn table(&self, name: &str) -> String {
        format!("\"{}\".{name}", self.schema)
    }
    fn select_node(&self, alias: &str, embedding: bool) -> String {
        let extra = if embedding {
            format!(
                " || jsonb_build_object('embedding',CASE WHEN {alias}.embedding IS NULL THEN NULL ELSE ({alias}.embedding::text)::jsonb END)"
            )
        } else {
            String::new()
        };
        format!(
            "jsonb_build_object('id',{alias}.id,'memory',{alias}.memory,'metadata',{alias}.properties || jsonb_build_object('created_at',to_char({alias}.created_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US'),'updated_at',to_char({alias}.updated_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US')){extra})"
        )
    }
    pub async fn initialize(&self) -> Result<(), String> {
        let mut transaction = self.pool.begin().await.map_err(error)?;
        for sql in [
            format!("CREATE SCHEMA IF NOT EXISTS \"{}\"", self.schema),
            "CREATE EXTENSION IF NOT EXISTS vector".into(),
            format!(
                "CREATE TABLE IF NOT EXISTS {} (id TEXT PRIMARY KEY,memory TEXT NOT NULL DEFAULT '',properties JSONB NOT NULL DEFAULT '{{}}',embedding vector({}),user_name TEXT,created_at TIMESTAMPTZ DEFAULT NOW(),updated_at TIMESTAMPTZ DEFAULT NOW())",
                self.table("memories"),
                self.dimension
            ),
            format!(
                "CREATE TABLE IF NOT EXISTS {} (id BIGSERIAL PRIMARY KEY,source_id TEXT NOT NULL,target_id TEXT NOT NULL,edge_type TEXT NOT NULL,created_at TIMESTAMPTZ DEFAULT NOW(),UNIQUE(source_id,target_id,edge_type))",
                self.table("edges")
            ),
            format!(
                "CREATE TABLE IF NOT EXISTS {} (user_name TEXT NOT NULL,scope_key TEXT NOT NULL,task_id TEXT NOT NULL,source_id TEXT NOT NULL,plan JSONB NOT NULL,result JSONB,PRIMARY KEY(user_name,scope_key,task_id))",
                self.table("organization_plans")
            ),
            format!(
                "CREATE TABLE IF NOT EXISTS {} (user_name TEXT NOT NULL,scope_key TEXT NOT NULL,memory_type TEXT NOT NULL,task_id TEXT NOT NULL,completed BOOLEAN NOT NULL DEFAULT FALSE,PRIMARY KEY(user_name,scope_key,memory_type))",
                self.table("optimization_runs")
            ),
            format!(
                "CREATE TABLE IF NOT EXISTS {} (user_name TEXT NOT NULL,scope_key TEXT NOT NULL,task_id TEXT NOT NULL,memory_type TEXT NOT NULL,PRIMARY KEY(user_name,scope_key,task_id))",
                self.table("optimization_cancellations")
            ),
            format!(
                "CREATE TABLE IF NOT EXISTS {} (user_name TEXT NOT NULL,scope_key TEXT NOT NULL,task_id TEXT NOT NULL,payload JSONB NOT NULL,published BOOLEAN NOT NULL DEFAULT FALSE,PRIMARY KEY(user_name,scope_key,task_id))",
                self.table("organization_outbox")
            ),
            format!(
                "CREATE INDEX IF NOT EXISTS idx_organization_outbox_pending ON {} (user_name,scope_key,task_id) WHERE NOT published",
                self.table("organization_outbox")
            ),
            format!(
                "CREATE INDEX IF NOT EXISTS idx_memories_user ON {} (user_name)",
                self.table("memories")
            ),
            format!(
                "CREATE INDEX IF NOT EXISTS idx_memories_props ON {} USING GIN (properties)",
                self.table("memories")
            ),
            format!(
                "CREATE INDEX IF NOT EXISTS idx_memories_embedding ON {} USING ivfflat (embedding vector_cosine_ops) WITH (lists=100)",
                self.table("memories")
            ),
            format!(
                "CREATE INDEX IF NOT EXISTS idx_edges_source ON {} (source_id)",
                self.table("edges")
            ),
            format!(
                "CREATE INDEX IF NOT EXISTS idx_edges_target ON {} (target_id)",
                self.table("edges")
            ),
        ] {
            sqlx::query(&sql)
                .execute(&mut *transaction)
                .await
                .map_err(error)?;
        }
        transaction.commit().await.map_err(error)
    }
    fn prepare(&self, node: &Value) -> Result<Node, String> {
        let id = node["id"].as_str().ok_or("PostgreSQL node ID missing")?;
        text(id, "node ID")?;
        let memory = node
            .get("memory")
            .map_or(Ok(""), |v| v.as_str().ok_or("node memory must be text"))?;
        if memory.len() > 16 * 1024 * 1024 {
            return Err("PostgreSQL node memory exceeds limit".into());
        }
        let mut properties = node.get("metadata").cloned().unwrap_or_else(|| json!({}));
        let map = properties
            .as_object_mut()
            .ok_or("node metadata must be object")?;
        if let Some(tenant) = map.get("user_name").and_then(Value::as_str) {
            if tenant != self.tenant {
                return Err("PostgreSQL node tenant mismatch".into());
            }
        }
        if let Some(scope) = &self.scope {
            for (key, value) in [
                ("user_id", &scope.user_id),
                ("mem_cube_id", &scope.mem_cube_id),
            ] {
                if map
                    .get(key)
                    .is_some_and(|v| !v.is_null() && v.as_str() != Some(value))
                {
                    return Err("PostgreSQL node Cube scope mismatch".into());
                }
                map.insert(key.into(), json!(value));
            }
        }
        let embedding = vector(
            &map.remove("embedding").unwrap_or(Value::Null),
            self.dimension,
        )?;
        let created = timestamp(map.remove("created_at"))?;
        let updated = timestamp(map.remove("updated_at"))?;
        if let Some(sources) = map.get_mut("sources").and_then(Value::as_array_mut) {
            for source in sources {
                if !source.is_string() {
                    *source = Value::String(
                        serde_json::to_string(source).map_err(|_| "invalid PostgreSQL source")?,
                    );
                }
            }
        }
        Ok(Node {
            id: id.into(),
            memory: memory.into(),
            properties,
            embedding,
            created,
            updated,
        })
    }
    fn insert_statement(&self, node: &Node) -> Statement {
        self.node_insert_statement(node, true)
    }
    fn node_insert_statement(&self, node: &Node, upsert: bool) -> Statement {
        let mut s = Statement::default();
        let id = s.scalar(node.id.clone());
        let memory = s.scalar(node.memory.clone());
        let props = s.json(node.properties.clone());
        let tenant = s.scalar(self.tenant.clone());
        let created = s.scalar(node.created.to_rfc3339());
        let updated = s.scalar(node.updated.to_rfc3339());
        let embedding = node
            .embedding
            .as_ref()
            .map(|v| format!("{}::vector", s.scalar(v.clone())));
        let boundary = s.scoped(&self.tenant, self.scope.as_ref(), "existing");
        let conflict = if upsert {
            format!(
                "ON CONFLICT(id) DO UPDATE SET memory=EXCLUDED.memory,properties=EXCLUDED.properties,{}updated_at=EXCLUDED.updated_at WHERE {boundary}",
                if embedding.is_some() {
                    "embedding=EXCLUDED.embedding,"
                } else {
                    ""
                }
            )
        } else {
            "ON CONFLICT(id) DO NOTHING".into()
        };
        s.sql = match embedding {
            Some(embedding) => format!(
                "INSERT INTO {} AS existing (id,memory,properties,embedding,user_name,created_at,updated_at) VALUES ({id},{memory},{props},{embedding},{tenant},{created}::timestamptz,{updated}::timestamptz) {conflict}",
                self.table("memories")
            ),
            None => format!(
                "INSERT INTO {} AS existing (id,memory,properties,user_name,created_at,updated_at) VALUES ({id},{memory},{props},{tenant},{created}::timestamptz,{updated}::timestamptz) {conflict}",
                self.table("memories")
            ),
        };
        s
    }
    pub async fn add_nodes(&self, nodes: &[Value]) -> Result<u64, String> {
        self.add_nodes_with_retention(nodes, None, &[]).await
    }
    /// Commit a batch and its scoped memory-size policy together. A failed
    /// insertion or retention statement must not leave a partially added batch.
    pub async fn add_nodes_retaining(
        &self,
        nodes: &[Value],
        memory_type: &str,
        keep: usize,
    ) -> Result<u64, String> {
        text(memory_type, "retention memory type")?;
        self.add_nodes_with_retention(nodes, Some((memory_type, keep)), &[])
            .await
    }
    /// Transactional outbox closes the gap between committing graph memories
    /// and submitting their organization work to an external durable queue.
    pub async fn add_nodes_retaining_with_outbox(
        &self,
        nodes: &[Value],
        memory_type: &str,
        keep: usize,
        tasks: &[Value],
    ) -> Result<u64, String> {
        text(memory_type, "retention memory type")?;
        self.add_nodes_with_retention(nodes, Some((memory_type, keep)), tasks)
            .await
    }
    pub async fn enqueue_organization_tasks(&self, tasks: &[Value]) -> Result<(), String> {
        self.add_nodes_with_retention(&[], None, tasks)
            .await
            .map(|_| ())
    }
    pub async fn add_nodes_with_outbox(
        &self,
        nodes: &[Value],
        tasks: &[Value],
    ) -> Result<u64, String> {
        self.add_nodes_with_retention(nodes, None, tasks).await
    }
    async fn add_nodes_with_retention(
        &self,
        nodes: &[Value],
        retention: Option<(&str, usize)>,
        tasks: &[Value],
    ) -> Result<u64, String> {
        if nodes.len() > 10000 || tasks.len() > 10000 {
            return Err("PostgreSQL batch exceeds limit".into());
        }
        for task in tasks {
            text(
                task["item_id"].as_str().ok_or("outbox task ID missing")?,
                "outbox task ID",
            )?;
            if !task.is_object() || task.to_string().len() > 262144 {
                return Err("invalid PostgreSQL organization outbox payload".into());
            }
        }
        let prepared = nodes
            .iter()
            .map(|n| self.prepare(n))
            .collect::<Result<Vec<_>, _>>()?;
        let mut tx = self.pool.begin().await.map_err(error)?;
        for node in &prepared {
            if execute(&mut *tx, &self.insert_statement(node)).await? != 1 {
                return Err("PostgreSQL node ID belongs to another scope".into());
            }
        }
        if let Some(retention) = retention {
            execute(
                &mut *tx,
                &self.delete_statement(None, None, Some(retention))?,
            )
            .await?;
        }
        let sql = format!(
            "INSERT INTO {} AS existing (user_name,scope_key,task_id,payload) VALUES ($1,$2,$3,$4) ON CONFLICT(user_name,scope_key,task_id) DO UPDATE SET task_id=existing.task_id WHERE existing.payload=EXCLUDED.payload",
            self.table("organization_outbox")
        );
        for task in tasks {
            let count = sqlx::query(&sql)
                .bind(&self.tenant)
                .bind(self.organization_scope_key()?)
                .bind(task["item_id"].as_str().unwrap())
                .bind(Json(task.clone()))
                .execute(&mut *tx)
                .await
                .map_err(error)?
                .rows_affected();
            if count != 1 {
                return Err("PostgreSQL outbox task ID conflict".into());
            }
        }
        tx.commit().await.map_err(error)?;
        Ok(prepared.len() as u64)
    }
    pub async fn pending_organization_tasks(&self, limit: usize) -> Result<Vec<Value>, String> {
        if !(1..=1000).contains(&limit) {
            return Err("invalid PostgreSQL outbox limit".into());
        }
        // A registered Cube may not have been initialized yet.
        let exists: Option<String> = sqlx::query_scalar("SELECT to_regclass($1)::text")
            .bind(self.table("organization_outbox"))
            .fetch_one(&self.pool)
            .await
            .map_err(error)?;
        if exists.is_none() {
            return Ok(vec![]);
        }
        let sql = format!(
            "SELECT payload AS value FROM {} WHERE user_name=$1 AND scope_key=$2 AND NOT published ORDER BY task_id LIMIT $3",
            self.table("organization_outbox")
        );
        let found = sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(self.organization_scope_key()?)
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(error)?;
        found
            .into_iter()
            .map(|row| {
                row.try_get::<Json<Value>, _>("value")
                    .map(|v| v.0)
                    .map_err(error)
            })
            .collect()
    }
    pub async fn acknowledge_organization_task(&self, task: &str) -> Result<(), String> {
        text(task, "outbox task ID")?;
        let sql = format!(
            "UPDATE {} SET published=TRUE WHERE user_name=$1 AND scope_key=$2 AND task_id=$3",
            self.table("organization_outbox")
        );
        let count = sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(self.organization_scope_key()?)
            .bind(task)
            .execute(&self.pool)
            .await
            .map_err(error)?
            .rows_affected();
        if count != 1 {
            return Err("PostgreSQL organization outbox task not found".into());
        }
        Ok(())
    }
    pub async fn get_nodes(&self, ids: &[String], embedding: bool) -> Result<Vec<Value>, String> {
        if ids.len() > 10000 {
            return Err("too many PostgreSQL node IDs".into());
        }
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let mut s = Statement::default();
        let boundary = s.scoped(&self.tenant, self.scope.as_ref(), "m");
        let ids = s.json(json!(ids));
        s.sql = format!(
            "SELECT {} AS value FROM {} m WHERE {boundary} AND m.id IN (SELECT jsonb_array_elements_text({ids}))",
            self.select_node("m", embedding),
            self.table("memories")
        );
        rows(&self.pool, &s).await
    }
    pub async fn update_node(&self, id: &str, fields: &Map<String, Value>) -> Result<bool, String> {
        text(id, "node ID")?;
        if fields.is_empty() {
            return Ok(false);
        }
        let mut fields = fields.clone();
        for (key, value) in [("id", id), ("user_name", self.tenant.as_str())] {
            if fields.get(key).is_some_and(|v| v.as_str() != Some(value)) {
                return Err("PostgreSQL update cannot change identity".into());
            }
            fields.remove(key);
        }
        if let Some(scope) = &self.scope {
            for (key, value) in [
                ("user_id", &scope.user_id),
                ("mem_cube_id", &scope.mem_cube_id),
            ] {
                if fields.get(key).is_some_and(|v| v.as_str() != Some(value)) {
                    return Err("PostgreSQL update cannot change Cube scope".into());
                }
            }
        }
        let embedding = vector(
            &fields.remove("embedding").unwrap_or(Value::Null),
            self.dimension,
        )?;
        let memory = fields.remove("memory");
        if memory.as_ref().is_some_and(|v| !v.is_string()) {
            return Err("memory must be text".into());
        }
        let mut s = Statement::default();
        let boundary = s.scoped(&self.tenant, self.scope.as_ref(), "m");
        let id = s.scalar(id);
        let props = s.json(Value::Object(fields));
        let mut changes = vec![
            format!("properties=m.properties || {props}"),
            "updated_at=NOW()".into(),
        ];
        if let Some(memory) = memory {
            changes.push(format!("memory={}", s.scalar(memory)));
        }
        if let Some(embedding) = embedding {
            changes.push(format!("embedding={}::vector", s.scalar(embedding)));
        }
        s.sql = format!(
            "UPDATE {} m SET {} WHERE {boundary} AND m.id={id}",
            self.table("memories"),
            changes.join(",")
        );
        execute(&self.pool, &s).await.map(|count| count > 0)
    }
    pub async fn close(&self) {
        self.pool.close().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn postgres_filters_bind_values_and_keep_recursive_scope_separate() {
        let mut statement = Statement::default();
        let scope = CubeScope {
            user_id: "alice".into(),
            mem_cube_id: "one".into(),
        };
        let fixed = statement.scoped("tenant", Some(&scope), "m");
        let hostile = "x'); DROP TABLE memories; --";
        let conditions=filter(&mut statement,&json!({"and":[{"or":[{"tags":{"in":["a",hostile]}},{"info.project":{"contains":hostile}}]},{"priority":{"gte":2}},{"updated_at":{"lt":"2027-01-01T00:00:00"}}]}),"m",0).unwrap();
        assert!(fixed.contains("m.user_name=") && fixed.contains("m.properties @>"));
        assert!(!conditions.contains(hostile));
        assert!(
            serde_json::to_string(&statement.args)
                .unwrap()
                .contains("DROP TABLE")
        );
        assert!(
            filter(
                &mut Statement::default(),
                &json!({"x' OR TRUE --":"a"}),
                "m",
                0
            )
            .is_err()
        );
        assert!(
            filter(
                &mut Statement::default(),
                &json!({"tags":{"in":"a"}}),
                "m",
                0
            )
            .is_err()
        );
        assert_eq!(
            vector(&json!([1., 0.]), 2).unwrap(),
            Some("[1.0,0.0]".into())
        );
        assert!(vector(&json!([1.]), 2).is_err());
        assert!(timestamp(Some(json!("2026-10-16T12:34:56.123456"))).is_ok());
        assert!(timestamp(Some(json!("2026-10-16T12:34:56Z"))).is_ok());
        assert!(timestamp(Some(json!("not-date"))).is_err());
        for name in ["public; DROP SCHEMA public", "x.y", "", "1bad"] {
            assert!(!identifier(name));
        }
    }

    fn test_config() -> Result<ConnectionConfig, String> {
        let variable =
            |name: &str, default: &str| std::env::var(name).unwrap_or_else(|_| default.into());
        let password = if let Ok(password) = std::env::var("MEMOS_POSTGRES_TEST_PASSWORD") {
            password
        } else {
            let path = std::env::var("MEMOS_POSTGRES_TEST_PASSWORD_FILE").unwrap_or_else(|_| {
                format!(
                    "{}/../../.memos-services/postgres-linux/password.txt",
                    env!("CARGO_MANIFEST_DIR")
                )
            });
            std::fs::read_to_string(path)
                .map_err(|_| "PostgreSQL test password file unavailable")?
                .trim()
                .to_owned()
        };
        Ok(ConnectionConfig {
            host: variable("MEMOS_POSTGRES_TEST_HOST", "127.0.0.1"),
            port: variable("MEMOS_POSTGRES_TEST_PORT", "26432")
                .parse()
                .map_err(|_| "invalid test port")?,
            user: variable("MEMOS_POSTGRES_TEST_USER", "memos"),
            password,
            database: variable("MEMOS_POSTGRES_TEST_DATABASE", "postgres"),
            schema: format!("memos_test_{}", uuid::Uuid::new_v4().simple()),
            dimension: 2,
            max_connections: 4,
        })
    }
    #[tokio::test]
    #[ignore = "subprocess helper for the real PostgreSQL kill/recovery test"]
    async fn postgres_crash_worker() {
        let Ok(schema) = std::env::var("MEMOS_CRASH_SCHEMA") else {
            return;
        };
        let mut config = test_config().unwrap();
        config.schema = schema;
        let graph = PostgresGraph::connect(
            config,
            "crash-tenant".into(),
            Some(CubeScope {
                user_id: "alice".into(),
                mem_cube_id: "cube".into(),
            }),
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
            Duration::from_secs(10),
        )
        .await
        .unwrap();
        graph.initialize().await.unwrap();
        graph
            .claim_optimization("interrupted", "LongTermMemory")
            .await
            .unwrap();
        graph.add_nodes(&[json!({"id":"source","memory":"source","metadata":{"memory_type":"LongTermMemory","status":"activated","embedding":[1.,0.]}})]).await.unwrap();
        let stage = std::env::var("MEMOS_CRASH_STAGE").unwrap();
        if stage != "claimed" {
            let sources = graph.get_nodes(&["source".into()], true).await.unwrap();
            let plan = json!({"sources":sources,"nodes":[{"id":"parent","memory":"summary","metadata":{"memory_type":"LongTermMemory","status":"activated","embedding":[1.,0.]}}],"edges":[["parent","source","PARENT"]],"result":{"operation":"optimize","memory_type":"LongTermMemory"}});
            graph
                .reserve_organization_plan("interrupted", "source", &plan)
                .await
                .unwrap();
            if stage == "applied" {
                graph
                    .apply_organization_plan("interrupted", "source")
                    .await
                    .unwrap();
            }
        }
        // Publish readiness only after the selected durable boundary committed.
        std::fs::write(std::env::var("MEMOS_CRASH_READY").unwrap(), stage).unwrap();
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    #[tokio::test]
    #[ignore = "requires prepared PostgreSQL; forcibly terminates its own test subprocesses"]
    async fn postgres_real_process_kill_recovers_claim_plan_and_receipt() {
        struct Worker(std::process::Child);
        impl Drop for Worker {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        for stage in ["claimed", "planned", "applied"] {
            let config = test_config().unwrap();
            let directory = tempfile::tempdir().unwrap();
            let ready = directory.path().join("ready");
            let mut worker = Worker(
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "memos_postgres::tests::postgres_crash_worker",
                        "--ignored",
                        "--nocapture",
                    ])
                    .env("MEMOS_CRASH_SCHEMA", &config.schema)
                    .env("MEMOS_CRASH_STAGE", stage)
                    .env("MEMOS_CRASH_READY", &ready)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .unwrap(),
            );
            let started = std::time::Instant::now();
            while !ready.exists() {
                assert!(
                    worker.0.try_wait().unwrap().is_none(),
                    "worker exited before {stage} boundary"
                );
                assert!(
                    started.elapsed() < Duration::from_secs(30),
                    "worker did not reach {stage} boundary"
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert_eq!(std::fs::read_to_string(&ready).unwrap(), stage);
            worker.0.kill().unwrap();
            assert!(
                !worker.0.wait().unwrap().success(),
                "the child must be forcibly terminated"
            );
            let graph = PostgresGraph::connect(
                config.clone(),
                "crash-tenant".into(),
                Some(CubeScope {
                    user_id: "alice".into(),
                    mem_cube_id: "cube".into(),
                }),
                NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                    .with_loopback_for_tests(),
                Duration::from_secs(10),
            )
            .await
            .unwrap();
            assert!(
                graph
                    .claim_optimization("competitor", "LongTermMemory")
                    .await
                    .is_err()
            );
            graph
                .claim_optimization("interrupted", "LongTermMemory")
                .await
                .unwrap();
            if stage == "claimed" {
                assert!(
                    graph
                        .organization_record("interrupted")
                        .await
                        .unwrap()
                        .is_none()
                );
                graph
                    .reserve_optimization_noop("interrupted", "LongTermMemory", 1)
                    .await
                    .unwrap();
            } else {
                let record = graph
                    .organization_record("interrupted")
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(!record["receipt"].is_null(), stage == "applied");
                let receipt = graph
                    .apply_organization_plan("interrupted", "source")
                    .await
                    .unwrap();
                assert_eq!(receipt["written_nodes"], 1);
                assert_eq!(receipt["linked_edges"], 1);
                graph.delete_nodes(&["source".into()]).await.unwrap();
                assert_eq!(
                    graph
                        .apply_organization_plan("interrupted", "source")
                        .await
                        .unwrap(),
                    receipt
                );
                assert_eq!(
                    graph
                        .get_nodes(&["parent".into()], true)
                        .await
                        .unwrap()
                        .len(),
                    1
                );
            }
            graph
                .complete_optimization("interrupted", "LongTermMemory")
                .await
                .unwrap();
            graph
                .claim_optimization("competitor", "LongTermMemory")
                .await
                .unwrap();
            graph
                .complete_optimization("interrupted", "LongTermMemory")
                .await
                .unwrap();
            assert!(
                graph
                    .claim_optimization("third", "LongTermMemory")
                    .await
                    .is_err()
            );
            sqlx::query(&format!("DROP SCHEMA \"{}\" CASCADE", config.schema))
                .execute(&graph.pool)
                .await
                .unwrap();
            graph.close().await;
        }
    }
    #[tokio::test]
    #[ignore = "requires prepared PostgreSQL; races cancellation against derived commits"]
    async fn postgres_real_cancellation_races_graph_commit_without_late_writes() {
        let config = test_config().unwrap();
        let graph = PostgresGraph::connect(
            config.clone(),
            "race-tenant".into(),
            Some(CubeScope {
                user_id: "alice".into(),
                mem_cube_id: "base".into(),
            }),
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
            Duration::from_secs(10),
        )
        .await
        .unwrap();
        graph.initialize().await.unwrap();
        let mut committed = 0;
        let mut rejected = 0;
        for round in 0..24 {
            let scoped = graph
                .with_scope(Some(CubeScope {
                    user_id: "alice".into(),
                    mem_cube_id: format!("race-{round}"),
                }))
                .unwrap();
            let source = format!("race-source-{round}");
            let parent = format!("race-parent-{round}");
            let late_parent = format!("race-late-parent-{round}");
            scoped.add_nodes(&[json!({"id":source,"memory":"source","metadata":{"memory_type":"LongTermMemory","status":"activated","embedding":[1.,0.]}})]).await.unwrap();
            scoped
                .claim_optimization("race-root", "LongTermMemory")
                .await
                .unwrap();
            let sources = scoped.get_nodes(&[source.clone()], true).await.unwrap();
            for (index, id) in [&parent, &late_parent].into_iter().enumerate() {
                let plan = json!({"sources":sources,"nodes":[{"id":id,"memory":"summary","metadata":{"memory_type":"LongTermMemory","status":"activated","embedding":[1.,0.]}}],"edges":[[id,source,"PARENT"]],"result":{"operation":"optimization_cluster","root_task":"race-root","memory_type":"LongTermMemory"}});
                scoped
                    .reserve_organization_plan(
                        &format!("race-root:cluster:{index}"),
                        &source,
                        &plan,
                    )
                    .await
                    .unwrap();
            }
            // Both futures run real transactions on separate pooled connections.
            // Either ordering is legal, but cancellation must be a write barrier.
            let (applied, cancelled) = tokio::time::timeout(Duration::from_secs(15), async {
                if round % 2 == 0 {
                    let (applied, cancelled) = tokio::join!(
                        scoped.apply_organization_plan("race-root:cluster:0", &source),
                        scoped.cancel_optimization("race-root", "LongTermMemory")
                    );
                    (applied, cancelled)
                } else {
                    let (cancelled, applied) = tokio::join!(
                        scoped.cancel_optimization("race-root", "LongTermMemory"),
                        scoped.apply_organization_plan("race-root:cluster:0", &source)
                    );
                    (applied, cancelled)
                }
            })
            .await
            .expect("cancel/commit transactions must not deadlock");
            assert_eq!(cancelled.unwrap()["cancelled"], true);
            let stored = scoped.get_nodes(&[parent.clone()], true).await.unwrap();
            let record = scoped
                .organization_record("race-root:cluster:0")
                .await
                .unwrap()
                .unwrap();
            match applied {
                Ok(receipt) => {
                    committed += 1;
                    assert_eq!(stored.len(), 1);
                    assert_eq!(record["receipt"], receipt);
                    assert_eq!(
                        scoped
                            .apply_organization_plan("race-root:cluster:0", &source)
                            .await
                            .unwrap(),
                        receipt
                    );
                }
                Err(_) => {
                    rejected += 1;
                    assert!(stored.is_empty());
                    assert!(record["receipt"].is_null());
                }
            }
            scoped
                .claim_optimization("replacement", "LongTermMemory")
                .await
                .unwrap();
            assert!(
                scoped
                    .apply_organization_plan("race-root:cluster:1", &source)
                    .await
                    .is_err()
            );
            assert!(
                scoped
                    .get_nodes(&[late_parent], true)
                    .await
                    .unwrap()
                    .is_empty()
            );
            assert!(
                scoped
                    .claim_optimization("race-root", "LongTermMemory")
                    .await
                    .is_err()
            );
            assert!(
                scoped
                    .cancel_optimization("race-root", "LongTermMemory")
                    .await
                    .is_err()
            );
            assert!(
                scoped
                    .claim_optimization("third", "LongTermMemory")
                    .await
                    .is_err()
            );
        }
        eprintln!("cancel/commit races: committed={committed}, rejected={rejected}, total=24");
        assert_eq!(committed + rejected, 24);
        sqlx::query(&format!("DROP SCHEMA \"{}\" CASCADE", config.schema))
            .execute(&graph.pool)
            .await
            .unwrap();
        graph.close().await;
    }
    #[tokio::test]
    #[ignore = "requires explicitly prepared PostgreSQL + pgvector service"]
    async fn postgres_real_service_executes_scoped_lifecycle_vectors_transactions_and_graph_queries()
     {
        let config = test_config().unwrap();
        let guard =
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests();
        let graph = PostgresGraph::connect(
            config.clone(),
            "shared-tenant".into(),
            Some(CubeScope {
                user_id: "alice".into(),
                mem_cube_id: "one".into(),
            }),
            guard.clone(),
            Duration::from_secs(10),
        )
        .await
        .unwrap();
        graph.initialize().await.unwrap();
        let other = graph
            .with_scope(Some(CubeScope {
                user_id: "alice".into(),
                mem_cube_id: "other".into(),
            }))
            .unwrap();
        let foreign = PostgresGraph::connect(
            config.clone(),
            "foreign-tenant".into(),
            Some(CubeScope {
                user_id: "bob".into(),
                mem_cube_id: "one".into(),
            }),
            guard.clone(),
            Duration::from_secs(10),
        )
        .await
        .unwrap();
        let node = |id: &str, memory: &str, embedding: Value| json!({"id":id,"memory":memory,"metadata":{"memory_type":"LongTermMemory","status":"activated","embedding":embedding,"tags":["orchid"],"file_ids":["f"],"priority":3,"info":{"project":"garden"},"sources":[{"type":"chat","content":"source"}],"created_at":"2026-10-16T00:00:00","updated_at":"2026-10-16T01:00:00"}});
        graph
            .add_nodes(&[
                node("n1", "orchid primary", json!([1., 0.])),
                node("n2", "orchid secondary", json!([0., 1.])),
            ])
            .await
            .unwrap();
        other
            .add_nodes(&[node("n-other", "foreign Cube", json!([1., 0.]))])
            .await
            .unwrap();
        foreign
            .add_nodes(&[node("n-foreign", "foreign tenant", json!([1., 0.]))])
            .await
            .unwrap();
        let result = graph
            .get_nodes(&["n1".into(), "n-other".into(), "n-foreign".into()], true)
            .await
            .unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(
            result[0]["metadata"]["embedding"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_f64().unwrap())
                .collect::<Vec<_>>(),
            vec![1., 0.]
        );
        assert!(result[0]["metadata"]["sources"][0].is_string());
        assert_eq!(
            result[0]["metadata"]["created_at"],
            "2026-10-16T00:00:00.000000"
        );
        let hits = graph
            .search(&[1., 0.], 5, None, None, Some(0.5), None)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["id"], "n1");
        assert!((hits[0]["score"].as_f64().unwrap() - 1.).abs() < 1e-6);
        let conditions = json!({"and":[{"or":[{"tags":{"contains":"orchid"}},{"info.project":"missing"}]},{"priority":{"gte":3}},{"updated_at":{"lt":"2027-01-01T00:00:00"}}]});
        assert_eq!(
            graph
                .get_all(None, None, Some(&conditions), false)
                .await
                .unwrap()
                .len(),
            2
        );
        assert!(
            graph
                .update_node("n-other", json!({"memory":"ATTACK"}).as_object().unwrap())
                .await
                .unwrap()
                == false
        );
        assert!(
            graph
                .update_node("n1", json!({"mem_cube_id":"other"}).as_object().unwrap())
                .await
                .is_err()
        );
        assert!(
            graph
                .update_node(
                    "n1",
                    json!({"memory":"updated orchid","priority":4})
                        .as_object()
                        .unwrap()
                )
                .await
                .unwrap()
        );
        assert!(graph.add_edge("n1", "n2", "FOLLOWS").await.unwrap());
        assert!(!graph.add_edge("n1", "n-other", "FOLLOWS").await.unwrap());
        assert!(graph.edge_exists("n1", "n2", "FOLLOWS").await.unwrap());
        assert_eq!(
            graph.neighbors("n1", "FOLLOWS", "out").await.unwrap(),
            vec!["n2"]
        );
        assert_eq!(graph.path("n1", "n2", 3).await.unwrap(), vec!["n1", "n2"]);
        assert_eq!(graph.subgraph("n1", 2).await.unwrap().len(), 2);
        assert!(graph.subgraph("n-other", 2).await.unwrap().is_empty());
        assert_eq!(
            graph
                .grouped_counts(&["memory_type".into()], None)
                .await
                .unwrap()[0]["count"],
            2
        );
        assert_eq!(
            graph
                .get_by_metadata(&[json!({"field":"priority","op":">=","value":4})], None)
                .await
                .unwrap(),
            vec!["n1"]
        );
        assert!(
            graph
                .optimization_candidates("LongTermMemory", false)
                .await
                .unwrap()
                .is_empty()
        );
        // Upsert cannot seize an existing ID in another tenant/Cube; the earlier
        // successful insertion in this batch must roll back too.
        assert!(
            graph
                .add_nodes(&[
                    node("rollback-node", "must not commit", json!([1., 0.])),
                    node("n-other", "must not overwrite", json!([1., 0.]))
                ])
                .await
                .is_err()
        );
        assert!(
            graph
                .get_nodes(&["rollback-node".into()], false)
                .await
                .unwrap()
                .is_empty()
        );
        let snapshot = graph.export_graph(true).await.unwrap();
        assert_eq!(snapshot["total_nodes"], 2);
        assert_eq!(snapshot["total_edges"], 1);
        assert_eq!(graph.delete_nodes(&["n-other".into()]).await.unwrap(), 0);
        assert_eq!(graph.clear().await.unwrap(), 2);
        assert_eq!(
            other.get_all(None, None, None, false).await.unwrap().len(),
            1
        );
        graph.import_graph(&snapshot).await.unwrap();
        assert!(graph.edge_exists("n1", "n2", "FOLLOWS").await.unwrap());
        assert!(graph.import_graph(&json!({"nodes":[node("rollback-import","must roll back",json!([1.,0.]))],"edges":[{"source":"rollback-import","target":"n-other","type":"RELATE"}]})).await.is_err());
        assert!(
            graph
                .get_nodes(&["rollback-import".into()], false)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(graph.delete_edge("n1", "n2", "FOLLOWS").await.unwrap());
        assert!(!graph.edge_exists("n1", "n2", "FOLLOWS").await.unwrap());
        assert_eq!(graph.retain_latest("LongTermMemory", 1).await.unwrap(), 1);
        assert_eq!(
            graph
                .delete_by_parameters(&[], &["f".into()], None)
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            foreign
                .get_all(None, None, None, false)
                .await
                .unwrap()
                .len(),
            1
        );
        graph
            .add_nodes(&[node("retained", "existing", json!([1., 0.]))])
            .await
            .unwrap();
        assert!(
            graph
                .add_nodes_retaining(
                    &[
                        node("uncommitted", "must roll back", json!([1., 0.])),
                        node("n-other", "scope conflict", json!([1., 0.])),
                    ],
                    "LongTermMemory",
                    0
                )
                .await
                .is_err()
        );
        assert_eq!(
            graph.get_all(None, None, None, false).await.unwrap().len(),
            1
        );
        graph
            .add_nodes_retaining(
                &[node("replacement", "new", json!([1., 0.]))],
                "LongTermMemory",
                1,
            )
            .await
            .unwrap();
        assert_eq!(
            graph.get_all(None, None, None, false).await.unwrap().len(),
            1
        );
        graph
            .add_nodes_retaining(&[], "LongTermMemory", 0)
            .await
            .unwrap();
        assert!(
            graph
                .get_all(None, None, None, false)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            other.get_all(None, None, None, false).await.unwrap().len(),
            1
        );
        assert_eq!(
            foreign
                .get_all(None, None, None, false)
                .await
                .unwrap()
                .len(),
            1
        );
        graph
            .claim_optimization("owner-a", "LongTermMemory")
            .await
            .unwrap();
        graph
            .claim_optimization("owner-a", "LongTermMemory")
            .await
            .unwrap();
        assert!(
            graph
                .claim_optimization("owner-b", "LongTermMemory")
                .await
                .is_err()
        );
        graph
            .claim_optimization("independent-type", "UserMemory")
            .await
            .unwrap();
        other
            .claim_optimization("independent-cube", "LongTermMemory")
            .await
            .unwrap();
        graph
            .complete_optimization("owner-a", "LongTermMemory")
            .await
            .unwrap();
        assert!(
            graph
                .claim_optimization("owner-b", "LongTermMemory")
                .await
                .is_err(),
            "an unfinished manifest cannot release ownership"
        );
        graph
            .reserve_optimization_noop("owner-a", "LongTermMemory", 0)
            .await
            .unwrap();
        graph
            .complete_optimization("owner-a", "LongTermMemory")
            .await
            .unwrap();
        graph
            .claim_optimization("owner-b", "LongTermMemory")
            .await
            .unwrap();
        graph
            .complete_optimization("owner-a", "LongTermMemory")
            .await
            .unwrap();
        assert!(
            graph
                .claim_optimization("owner-c", "LongTermMemory")
                .await
                .is_err(),
            "a delayed old completion cannot release the new owner"
        );
        let (first, second) = tokio::join!(
            graph.reserve_optimization_noop("empty-job", "LongTermMemory", 0),
            graph.reserve_optimization_noop("empty-job", "LongTermMemory", 19)
        );
        let noop = first.unwrap();
        assert_eq!(
            noop,
            second.unwrap(),
            "competing deliveries retain the first result"
        );
        assert_eq!(
            graph
                .reserve_optimization_noop("empty-job", "LongTermMemory", 8)
                .await
                .unwrap(),
            noop
        );
        assert!(
            other
                .organization_record("empty-job")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            foreign
                .organization_record("empty-job")
                .await
                .unwrap()
                .is_none()
        );
        let record = graph
            .organization_record("empty-job")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(record["receipt"]["written_nodes"], 0);
        assert_eq!(
            graph
                .apply_organization_plan("empty-job", "@optimization:no-op")
                .await
                .unwrap(),
            record["receipt"]
        );
        assert!(
            graph
                .reserve_optimization_noop("bad-noop", "WorkingMemory", 0)
                .await
                .is_err()
        );
        graph
            .add_nodes(&[node("durable-source", "source", json!([1., 0.]))])
            .await
            .unwrap();
        let sources = graph
            .get_nodes(&["durable-source".into()], true)
            .await
            .unwrap();
        let plan = json!({"sources":sources,"nodes":[node("durable-derived","derived",json!([1.,0.]))],
            "edges":[["durable-source","durable-derived","RELATED"]],"result":{"marker":"first"}});
        assert_eq!(
            graph
                .reserve_organization_plan("job", "durable-source", &plan)
                .await
                .unwrap(),
            plan
        );
        let mut replacement = plan.clone();
        replacement["result"]["marker"] = json!("must not replace first plan");
        assert_eq!(
            graph
                .reserve_organization_plan("job", "durable-source", &replacement)
                .await
                .unwrap(),
            plan
        );
        assert!(graph.organization_plan("job", "n-other").await.is_err());
        assert!(
            other
                .organization_plan("job", "durable-source")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            foreign
                .organization_plan("job", "durable-source")
                .await
                .unwrap()
                .is_none()
        );
        // Independent workers contend on the durable receipt. Both return the
        // original write counts, while graph changes are applied only once.
        let (first, second) = tokio::join!(
            graph.apply_organization_plan("job", "durable-source"),
            graph.apply_organization_plan("job", "durable-source")
        );
        let receipt = first.unwrap();
        assert_eq!(second.unwrap(), receipt);
        assert_eq!(receipt["written_nodes"], 1);
        assert_eq!(receipt["linked_edges"], 1);
        let sources = plan["sources"].as_array().unwrap();
        assert!(
            graph
                .apply_derived_plan(
                    sources,
                    &[
                        node("derived-rollback", "must roll back", json!([1., 0.])),
                        node("durable-derived", "must not overwrite", json!([1., 0.]))
                    ],
                    &[]
                )
                .await
                .is_err()
        );
        assert!(
            graph
                .get_nodes(&["derived-rollback".into()], false)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            graph
                .get_nodes(&["durable-derived".into()], false)
                .await
                .unwrap()[0]["memory"],
            "derived"
        );
        assert!(
            graph
                .apply_derived_plan(
                    sources,
                    &[node(
                        "durable-source",
                        "must not overwrite source",
                        json!([1., 0.])
                    )],
                    &[]
                )
                .await
                .is_err()
        );
        graph
            .update_node(
                "durable-source",
                json!({"memory":"changed"}).as_object().unwrap(),
            )
            .await
            .unwrap();
        // Pending plans revalidate sources; committed receipts survive them.
        graph
            .reserve_organization_plan("stale-job", "durable-source", &plan)
            .await
            .unwrap();
        assert!(
            graph
                .apply_organization_plan("stale-job", "durable-source")
                .await
                .is_err()
        );
        graph
            .delete_nodes(&["durable-source".into()])
            .await
            .unwrap();
        assert_eq!(
            graph
                .apply_organization_plan("job", "durable-source")
                .await
                .unwrap(),
            receipt
        );
        assert!(
            graph
                .apply_organization_plan("stale-job", "durable-source")
                .await
                .is_err()
        );
        let payload = json!({"item_id":"outbox-job","label":"test","content":"original"});
        graph
            .add_nodes_retaining_with_outbox(
                &[node("outbox-source", "outbox", json!([1., 0.]))],
                "WorkingMemory",
                20,
                &[payload.clone()],
            )
            .await
            .unwrap();
        assert_eq!(
            graph.pending_organization_tasks(10).await.unwrap(),
            vec![payload.clone()]
        );
        assert!(
            other
                .pending_organization_tasks(10)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            foreign
                .pending_organization_tasks(10)
                .await
                .unwrap()
                .is_empty()
        );
        let mut conflicting = payload.clone();
        conflicting["content"] = json!("changed");
        assert!(
            graph
                .add_nodes_retaining_with_outbox(
                    &[node("outbox-rollback", "must not persist", json!([1., 0.]))],
                    "WorkingMemory",
                    20,
                    &[conflicting]
                )
                .await
                .is_err()
        );
        assert!(
            graph
                .get_nodes(&["outbox-rollback".into()], false)
                .await
                .unwrap()
                .is_empty()
        );
        let reopened = PostgresGraph::connect(
            config.clone(),
            "shared-tenant".into(),
            Some(CubeScope {
                user_id: "alice".into(),
                mem_cube_id: "one".into(),
            }),
            guard,
            Duration::from_secs(10),
        )
        .await
        .unwrap();
        assert_eq!(
            reopened
                .apply_organization_plan("job", "durable-source")
                .await
                .unwrap(),
            receipt
        );
        assert_eq!(
            reopened.pending_organization_tasks(10).await.unwrap(),
            vec![payload]
        );
        assert!(
            other
                .acknowledge_organization_task("outbox-job")
                .await
                .is_err()
        );
        reopened
            .acknowledge_organization_task("outbox-job")
            .await
            .unwrap();
        reopened
            .acknowledge_organization_task("outbox-job")
            .await
            .unwrap();
        assert!(
            graph
                .pending_organization_tasks(10)
                .await
                .unwrap()
                .is_empty()
        );
        reopened.close().await;
        let cancellation = graph
            .with_scope(Some(CubeScope {
                user_id: "alice".into(),
                mem_cube_id: "cancel".into(),
            }))
            .unwrap();
        cancellation
            .add_nodes(&[node("cancel-source", "source", json!([1., 0.]))])
            .await
            .unwrap();
        cancellation
            .claim_optimization("cancel-root", "LongTermMemory")
            .await
            .unwrap();
        let sources = cancellation
            .get_nodes(&["cancel-source".into()], true)
            .await
            .unwrap();
        for index in 0..2 {
            let parent = format!("cancel-parent-{index}");
            let plan = json!({"sources":sources,"nodes":[node(&parent,"summary",json!([1.,0.]))],"edges":[[parent,"cancel-source","PARENT"]],"result":{"operation":"optimization_cluster","root_task":"cancel-root","memory_type":"LongTermMemory"}});
            cancellation
                .reserve_organization_plan(
                    &format!("cancel-root:cluster:{index}"),
                    "cancel-source",
                    &plan,
                )
                .await
                .unwrap();
        }
        let committed = cancellation
            .apply_organization_plan("cancel-root:cluster:0", "cancel-source")
            .await
            .unwrap();
        assert!(
            other
                .cancel_optimization("cancel-root", "LongTermMemory")
                .await
                .is_err()
        );
        assert!(
            cancellation
                .cancel_optimization("wrong-task", "LongTermMemory")
                .await
                .is_err()
        );
        cancellation
            .cancel_optimization("cancel-root", "LongTermMemory")
            .await
            .unwrap();
        cancellation
            .cancel_optimization("cancel-root", "LongTermMemory")
            .await
            .unwrap();
        assert!(
            cancellation
                .apply_organization_plan("cancel-root:cluster:1", "cancel-source")
                .await
                .is_err()
        );
        assert_eq!(
            cancellation
                .apply_organization_plan("cancel-root:cluster:0", "cancel-source")
                .await
                .unwrap(),
            committed
        );
        assert!(
            cancellation
                .get_nodes(&["cancel-parent-1".into()], true)
                .await
                .unwrap()
                .is_empty()
        );
        cancellation
            .claim_optimization("replacement-run", "LongTermMemory")
            .await
            .unwrap();
        cancellation
            .reserve_optimization_noop("replacement-run", "LongTermMemory", 0)
            .await
            .unwrap();
        cancellation
            .complete_optimization("replacement-run", "LongTermMemory")
            .await
            .unwrap();
        assert!(
            cancellation
                .claim_optimization("cancel-root", "LongTermMemory")
                .await
                .is_err(),
            "cancelled task identities must never regain ownership"
        );
        assert!(
            cancellation
                .complete_optimization("cancel-root", "LongTermMemory")
                .await
                .is_err()
        );
        sqlx::query(&format!("DROP SCHEMA \"{}\" CASCADE", config.schema))
            .execute(&graph.pool)
            .await
            .unwrap();
        foreign.close().await;
        graph.close().await;
    }
}

fn field(key: &str, alias: &str) -> Result<(String, String), String> {
    if matches!(
        key,
        "id" | "memory" | "user_name" | "created_at" | "updated_at"
    ) {
        return Ok((format!("{alias}.{key}"), format!("to_jsonb({alias}.{key})")));
    }
    if let Some(key) = key.strip_prefix("info.") {
        if !identifier(key) {
            return Err("invalid PostgreSQL info field".into());
        }
        return Ok((
            format!("{alias}.properties->'info'->>'{key}'"),
            format!("{alias}.properties->'info'->'{key}'"),
        ));
    }
    if !identifier(key) {
        return Err("invalid PostgreSQL filter field".into());
    }
    Ok((
        format!("{alias}.properties->>'{key}'"),
        format!("{alias}.properties->'{key}'"),
    ))
}
fn filter(
    statement: &mut Statement,
    value: &Value,
    alias: &str,
    depth: usize,
) -> Result<String, String> {
    if depth > 16 {
        return Err("PostgreSQL filter depth exceeded".into());
    }
    let values = value
        .as_object()
        .filter(|v| v.len() <= 128)
        .ok_or("PostgreSQL filter must be bounded object")?;
    let mut parts = Vec::new();
    for (key, value) in values {
        if matches!(key.as_str(), "and" | "or") {
            let children = value
                .as_array()
                .filter(|v| v.len() <= 128)
                .ok_or("PostgreSQL logical filter expects bounded array")?;
            let children = children
                .iter()
                .map(|v| filter(statement, v, alias, depth + 1))
                .collect::<Result<Vec<_>, _>>()?;
            parts.push(if children.is_empty() {
                if key == "and" {
                    "TRUE".into()
                } else {
                    "FALSE".into()
                }
            } else {
                format!(
                    "({})",
                    children.join(if key == "and" { " AND " } else { " OR " })
                )
            });
            continue;
        }
        let (text, json) = field(key, alias)?;
        let raw = key.strip_prefix("info.").unwrap_or(key);
        let array = matches!(raw, "tags" | "sources" | "file_ids");
        if let Some(ops) = value.as_object() {
            if ops.is_empty() {
                return Err("PostgreSQL filter comparison is empty".into());
            }
            for (op, value) in ops {
                let condition = match op.as_str() {
                    "gt" | "lt" | "gte" | "lte" => {
                        let operator = match op.as_str() {
                            "gt" => ">",
                            "lt" => "<",
                            "gte" => ">=",
                            _ => "<=",
                        };
                        let p = statement.scalar(value.clone());
                        if raw.ends_with("_at") {
                            format!("({text})::timestamptz {operator} {p}::timestamptz")
                        } else {
                            format!("NULLIF(({text})::text,'')::numeric {operator} {p}::numeric")
                        }
                    }
                    "contains" if array => {
                        let p = statement.json(json!([value]));
                        format!("{json} @> {p}")
                    }
                    "contains" | "like" => {
                        let value = value
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| value.to_string());
                        let p = statement.scalar(format!("%{value}%"));
                        format!("{text} ILIKE {p}")
                    }
                    "in" => {
                        let items = value
                            .as_array()
                            .filter(|v| v.len() <= 10000)
                            .ok_or("PostgreSQL in expects bounded array")?;
                        let p = statement.json(json!(
                            items
                                .iter()
                                .map(|v| v
                                    .as_str()
                                    .map(str::to_owned)
                                    .unwrap_or_else(|| v.to_string()))
                                .collect::<Vec<_>>()
                        ));
                        if array {
                            format!("{json} ?| ARRAY(SELECT jsonb_array_elements_text({p}))")
                        } else {
                            format!("({text})::text IN (SELECT jsonb_array_elements_text({p}))")
                        }
                    }
                    "eq" | "ne" => {
                        let p = statement.scalar(value.clone());
                        format!(
                            "({text})::text {} {p}",
                            if op == "eq" {
                                "IS NOT DISTINCT FROM"
                            } else {
                                "IS DISTINCT FROM"
                            }
                        )
                    }
                    _ => return Err(format!("unsupported PostgreSQL filter operator {op}")),
                };
                parts.push(condition);
            }
        } else if array {
            let p = statement.json(if value.is_array() {
                value.clone()
            } else {
                json!([value])
            });
            parts.push(format!("{json} @> {p}"));
        } else {
            let p = statement.scalar(value.clone());
            parts.push(format!("({text})::text = {p}"));
        }
    }
    Ok(if parts.is_empty() {
        "TRUE".into()
    } else {
        format!("({})", parts.join(" AND "))
    })
}

impl PostgresGraph {
    pub async fn get_all(
        &self,
        memory_type: Option<&str>,
        status: Option<&str>,
        conditions: Option<&Value>,
        embedding: bool,
    ) -> Result<Vec<Value>, String> {
        let mut s = Statement::default();
        let mut boundary = s.scoped(&self.tenant, self.scope.as_ref(), "m");
        if let Some(kind) = memory_type {
            let p = s.scalar(kind);
            boundary.push_str(&format!(" AND m.properties->>'memory_type'={p}"));
        }
        if let Some(status) = status {
            let p = s.scalar(status);
            boundary.push_str(&format!(" AND m.properties->>'status'={p}"));
        }
        if let Some(conditions) = conditions {
            boundary.push_str(&format!(" AND {}", filter(&mut s, conditions, "m", 0)?));
        }
        s.sql = format!(
            "SELECT {} AS value FROM {} m WHERE {boundary} ORDER BY m.created_at DESC,m.id LIMIT 10001",
            self.select_node("m", embedding),
            self.table("memories")
        );
        let result = rows(&self.pool, &s).await?;
        if result.len() > 10000 {
            return Err("PostgreSQL snapshot exceeds 10000 nodes".into());
        }
        Ok(result)
    }
    pub async fn search(
        &self,
        embedding: &[f64],
        top_k: usize,
        memory_type: Option<&str>,
        status: Option<&str>,
        threshold: Option<f64>,
        conditions: Option<&Value>,
    ) -> Result<Vec<Value>, String> {
        if top_k > 10000 || threshold.is_some_and(|v| !v.is_finite()) {
            return Err("invalid PostgreSQL vector search limit or threshold".into());
        }
        let embedding =
            vector(&json!(embedding), self.dimension)?.ok_or("empty PostgreSQL query embedding")?;
        let mut s = Statement::default();
        let boundary = s.scoped(&self.tenant, self.scope.as_ref(), "m");
        let p = s.scalar(embedding);
        let k = s.scalar(json!(top_k));
        let mut conditions_sql = vec![boundary, "m.embedding IS NOT NULL".into()];
        if let Some(kind) = memory_type {
            let p = s.scalar(kind);
            conditions_sql.push(format!("m.properties->>'memory_type'={p}"));
        }
        if let Some(status) = status {
            let p = s.scalar(status);
            conditions_sql.push(format!("m.properties->>'status'={p}"));
        } else {
            conditions_sql.push(
                "(m.properties->>'status'='activated' OR m.properties->>'status' IS NULL)".into(),
            );
        }
        if let Some(conditions) = conditions {
            conditions_sql.push(filter(&mut s, conditions, "m", 0)?);
        }
        s.sql = format!(
            "SELECT jsonb_build_object('id',m.id,'score',1-(m.embedding <=> {p}::vector)) AS value FROM {} m WHERE {} ORDER BY m.embedding <=> {p}::vector LIMIT {k}::bigint",
            self.table("memories"),
            conditions_sql.join(" AND ")
        );
        Ok(rows(&self.pool, &s)
            .await?
            .into_iter()
            .filter(|v| threshold.is_none_or(|t| v["score"].as_f64().is_some_and(|s| s >= t)))
            .collect())
    }
    fn delete_statement(
        &self,
        ids: Option<&[String]>,
        conditions: Option<&Value>,
        retention: Option<(&str, usize)>,
    ) -> Result<Statement, String> {
        let mut s = Statement::default();
        let mut boundary = s.scoped(&self.tenant, self.scope.as_ref(), "m");
        if let Some(ids) = ids {
            if ids.len() > 10000 {
                return Err("too many PostgreSQL delete IDs".into());
            }
            let p = s.json(json!(ids));
            boundary.push_str(&format!(
                " AND m.id IN (SELECT jsonb_array_elements_text({p}))"
            ));
        }
        if let Some(conditions) = conditions {
            boundary.push_str(&format!(" AND {}", filter(&mut s, conditions, "m", 0)?));
        }
        let order = if let Some((kind, keep)) = retention {
            let p = s.scalar(kind);
            boundary.push_str(&format!(" AND m.properties->>'memory_type'={p}"));
            let p = s.scalar(json!(keep));
            format!(" ORDER BY m.updated_at DESC OFFSET {p}::bigint")
        } else {
            String::new()
        };
        s.sql = format!(
            "WITH selected AS MATERIALIZED (SELECT m.id FROM {} m WHERE {boundary}{order} FOR UPDATE),deleted_edges AS (DELETE FROM {} e USING selected d WHERE e.source_id=d.id OR e.target_id=d.id) DELETE FROM {} m USING selected d WHERE m.id=d.id",
            self.table("memories"),
            self.table("edges"),
            self.table("memories")
        );
        Ok(s)
    }
    pub async fn delete_nodes(&self, ids: &[String]) -> Result<u64, String> {
        if ids.is_empty() {
            return Ok(0);
        }
        execute(&self.pool, &self.delete_statement(Some(ids), None, None)?).await
    }
    pub async fn delete_by_parameters(
        &self,
        ids: &[String],
        file_ids: &[String],
        conditions: Option<&Value>,
    ) -> Result<u64, String> {
        if ids.is_empty() && file_ids.is_empty() && conditions.is_none() {
            return Ok(0);
        }
        if file_ids.len() > 10000 {
            return Err("too many PostgreSQL file IDs".into());
        }
        let combined = match (file_ids.is_empty(), conditions) {
            (true, None) => None,
            (true, Some(filter)) => Some(filter.clone()),
            (false, None) => Some(json!({"file_ids":{"in":file_ids}})),
            (false, Some(filter)) => Some(json!({"and":[{"file_ids":{"in":file_ids}},filter]})),
        };
        execute(
            &self.pool,
            &self.delete_statement((!ids.is_empty()).then_some(ids), combined.as_ref(), None)?,
        )
        .await
    }
    pub async fn clear(&self) -> Result<u64, String> {
        execute(&self.pool, &self.delete_statement(None, None, None)?).await
    }
    pub async fn retain_latest(&self, memory_type: &str, keep: usize) -> Result<u64, String> {
        execute(
            &self.pool,
            &self.delete_statement(None, None, Some((memory_type, keep)))?,
        )
        .await
    }
    fn edge_statement(
        &self,
        source: &str,
        target: &str,
        kind: &str,
        action: &str,
    ) -> Result<Statement, String> {
        text(source, "edge source")?;
        text(target, "edge target")?;
        text(kind, "edge type")?;
        let mut s = Statement::default();
        let a = s.scoped(&self.tenant, self.scope.as_ref(), "a");
        let b = s.scoped(&self.tenant, self.scope.as_ref(), "b");
        let source = s.scalar(source);
        let target = s.scalar(target);
        let kind = s.scalar(kind);
        let nodes = format!("a.id={source} AND b.id={target} AND {a} AND {b}");
        s.sql = match action {
            "add" => format!(
                "INSERT INTO {} (source_id,target_id,edge_type) SELECT a.id,b.id,{kind} FROM {} a CROSS JOIN {} b WHERE {nodes} ON CONFLICT(source_id,target_id,edge_type) DO NOTHING",
                self.table("edges"),
                self.table("memories"),
                self.table("memories")
            ),
            "delete" => format!(
                "DELETE FROM {} e USING {} a,{} b WHERE e.source_id=a.id AND e.target_id=b.id AND e.edge_type={kind} AND {nodes}",
                self.table("edges"),
                self.table("memories"),
                self.table("memories")
            ),
            "exists" => format!(
                "SELECT to_jsonb(EXISTS(SELECT 1 FROM {} e JOIN {} a ON e.source_id=a.id JOIN {} b ON e.target_id=b.id WHERE e.edge_type={kind} AND {nodes})) AS value",
                self.table("edges"),
                self.table("memories"),
                self.table("memories")
            ),
            _ => return Err("invalid PostgreSQL edge action".into()),
        };
        Ok(s)
    }
    pub async fn add_edge(&self, source: &str, target: &str, kind: &str) -> Result<bool, String> {
        execute(
            &self.pool,
            &self.edge_statement(source, target, kind, "add")?,
        )
        .await
        .map(|n| n > 0)
    }
    pub async fn delete_edge(
        &self,
        source: &str,
        target: &str,
        kind: &str,
    ) -> Result<bool, String> {
        execute(
            &self.pool,
            &self.edge_statement(source, target, kind, "delete")?,
        )
        .await
        .map(|n| n > 0)
    }
    pub async fn edge_exists(
        &self,
        source: &str,
        target: &str,
        kind: &str,
    ) -> Result<bool, String> {
        Ok(rows(
            &self.pool,
            &self.edge_statement(source, target, kind, "exists")?,
        )
        .await?
        .first()
        .and_then(Value::as_bool)
        .unwrap_or(false))
    }
    pub async fn neighbors(
        &self,
        id: &str,
        kind: &str,
        direction: &str,
    ) -> Result<Vec<String>, String> {
        if !matches!(direction, "in" | "out" | "both") {
            return Err("invalid PostgreSQL neighbor direction".into());
        }
        text(id, "node ID")?;
        text(kind, "edge type")?;
        let mut s = Statement::default();
        let a = s.scoped(&self.tenant, self.scope.as_ref(), "a");
        let b = s.scoped(&self.tenant, self.scope.as_ref(), "b");
        let p = s.scalar(id);
        let k = s.scalar(kind);
        let condition = match direction {
            "out" => format!("a.id={p}"),
            "in" => format!("b.id={p}"),
            _ => format!("(a.id={p} OR b.id={p})"),
        };
        s.sql = format!(
            "SELECT DISTINCT to_jsonb(CASE WHEN a.id={p} THEN b.id ELSE a.id END) AS value FROM {} e JOIN {} a ON a.id=e.source_id JOIN {} b ON b.id=e.target_id WHERE {a} AND {b} AND e.edge_type={k} AND {condition} ORDER BY value LIMIT 10001",
            self.table("edges"),
            self.table("memories"),
            self.table("memories")
        );
        let values = rows(&self.pool, &s).await?;
        if values.len() > 10000 {
            return Err("PostgreSQL neighbor limit exceeded".into());
        }
        values
            .into_iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or("invalid PostgreSQL neighbor row".into())
            })
            .collect()
    }
    pub async fn path(
        &self,
        source: &str,
        target: &str,
        max_depth: usize,
    ) -> Result<Vec<String>, String> {
        if !(1..=16).contains(&max_depth) {
            return Err("PostgreSQL path depth must be 1..16".into());
        }
        text(source, "path source")?;
        text(target, "path target")?;
        let mut s = Statement::default();
        let boundary = s.scoped(&self.tenant, self.scope.as_ref(), "m");
        let source = s.scalar(source);
        let target = s.scalar(target);
        let depth = s.scalar(json!(max_depth));
        s.sql = format!(
            "WITH RECURSIVE allowed AS MATERIALIZED (SELECT m.id FROM {} m WHERE {boundary}),paths AS (SELECT a.id AS current,ARRAY[a.id] AS nodes,0 AS depth FROM allowed a WHERE a.id={source} UNION ALL SELECT e.target_id,p.nodes||e.target_id,p.depth+1 FROM paths p JOIN {} e ON e.source_id=p.current JOIN allowed n ON n.id=e.target_id WHERE p.depth<{depth}::int AND NOT e.target_id=ANY(p.nodes)) SELECT to_jsonb(nodes) AS value FROM paths WHERE current={target} AND depth>0 ORDER BY depth LIMIT 1",
            self.table("memories"),
            self.table("edges")
        );
        let result = rows(&self.pool, &s).await?;
        result
            .first()
            .map(|v| {
                serde_json::from_value(v.clone()).map_err(|_| "invalid PostgreSQL path row".into())
            })
            .unwrap_or_else(|| Ok(vec![]))
    }
    pub async fn subgraph(&self, id: &str, depth: usize) -> Result<Vec<String>, String> {
        if depth > 16 {
            return Err("PostgreSQL subgraph depth exceeds 16".into());
        }
        text(id, "node ID")?;
        let mut s = Statement::default();
        let boundary = s.scoped(&self.tenant, self.scope.as_ref(), "m");
        let id = s.scalar(id);
        let depth = s.scalar(json!(depth));
        s.sql = format!(
            "WITH RECURSIVE allowed AS MATERIALIZED (SELECT m.id FROM {} m WHERE {boundary}),walk AS (SELECT a.id,0 AS depth,ARRAY[a.id] AS visited FROM allowed a WHERE a.id={id} UNION ALL SELECT n.id,w.depth+1,w.visited||n.id FROM walk w JOIN {} e ON e.source_id=w.id OR e.target_id=w.id JOIN allowed n ON n.id=CASE WHEN e.source_id=w.id THEN e.target_id ELSE e.source_id END WHERE w.depth<{depth}::int AND NOT n.id=ANY(w.visited)) SELECT DISTINCT to_jsonb(id) AS value FROM walk LIMIT 10001",
            self.table("memories"),
            self.table("edges")
        );
        let result = rows(&self.pool, &s).await?;
        if result.len() > 10000 {
            return Err("PostgreSQL subgraph result exceeds limit".into());
        }
        result
            .into_iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or("invalid PostgreSQL subgraph row".into())
            })
            .collect()
    }

    pub async fn optimization_candidates(
        &self,
        memory_type: &str,
        embedding: bool,
    ) -> Result<Vec<Value>, String> {
        let mut s = Statement::default();
        let boundary = s.scoped(&self.tenant, self.scope.as_ref(), "m");
        let kind = s.scalar(memory_type);
        s.sql = format!(
            "SELECT {} AS value FROM {} m WHERE {boundary} AND m.properties->>'memory_type'={kind} AND m.properties->>'status'='activated' AND NOT EXISTS(SELECT 1 FROM {} e WHERE e.source_id=m.id OR e.target_id=m.id) ORDER BY m.id LIMIT 10001",
            self.select_node("m", embedding),
            self.table("memories"),
            self.table("edges")
        );
        let result = rows(&self.pool, &s).await?;
        if result.len() > 10000 {
            return Err("PostgreSQL optimization candidate limit exceeded".into());
        }
        Ok(result)
    }
    pub async fn grouped_counts(
        &self,
        fields: &[String],
        conditions: Option<&Value>,
    ) -> Result<Vec<Value>, String> {
        if fields.is_empty() || fields.len() > 32 {
            return Err("PostgreSQL group_fields must have 1..32 entries".into());
        }
        let mut s = Statement::default();
        let mut boundary = s.scoped(&self.tenant, self.scope.as_ref(), "m");
        if let Some(conditions) = conditions {
            boundary.push_str(&format!(" AND {}", filter(&mut s, conditions, "m", 0)?));
        }
        let mut expressions = Vec::new();
        let mut pairs = Vec::new();
        for name in fields {
            let (expr, _) = field(name, "m")?;
            let key = s.scalar(name.clone());
            pairs.push(format!("{key},{expr}"));
            expressions.push(expr);
        }
        s.sql = format!(
            "SELECT jsonb_build_object({},'count',COUNT(*)) AS value FROM {} m WHERE {boundary} GROUP BY {}",
            pairs.join(","),
            self.table("memories"),
            expressions.join(",")
        );
        rows(&self.pool, &s).await
    }
    pub async fn get_by_metadata(
        &self,
        conditions: &[Value],
        status: Option<&str>,
    ) -> Result<Vec<String>, String> {
        let mut filters = Vec::new();
        for condition in conditions {
            let name = condition["field"]
                .as_str()
                .ok_or("PostgreSQL metadata condition missing field")?;
            let op = condition["op"].as_str().unwrap_or("=");
            let value = condition
                .get("value")
                .cloned()
                .ok_or("PostgreSQL metadata condition missing value")?;
            let comparison = match op {
                "=" => value,
                ">" => json!({"gt":value}),
                ">=" => json!({"gte":value}),
                "<" => json!({"lt":value}),
                "<=" => json!({"lte":value}),
                "in" => json!({"in":value}),
                "contains" => json!({"contains":value}),
                _ => return Err("unsupported PostgreSQL metadata operator".into()),
            };
            let mut entry = Map::new();
            entry.insert(name.into(), comparison);
            filters.push(Value::Object(entry));
        }
        Ok(self
            .get_all(None, status, Some(&json!({"and":filters})), false)
            .await?
            .into_iter()
            .map(|v| v["id"].as_str().unwrap().into())
            .collect())
    }
    pub async fn export_graph(&self, embedding: bool) -> Result<Value, String> {
        let mut tx = self.pool.begin().await.map_err(error)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        let mut s = Statement::default();
        let boundary = s.scoped(&self.tenant, self.scope.as_ref(), "m");
        s.sql = format!(
            "SELECT {} AS value FROM {} m WHERE {boundary} ORDER BY m.created_at DESC,m.id LIMIT 10001",
            self.select_node("m", embedding),
            self.table("memories")
        );
        let nodes = rows(&mut *tx, &s).await?;
        if nodes.len() > 10000 {
            return Err("PostgreSQL export node limit exceeded".into());
        }
        let mut s = Statement::default();
        let a = s.scoped(&self.tenant, self.scope.as_ref(), "a");
        let b = s.scoped(&self.tenant, self.scope.as_ref(), "b");
        s.sql = format!(
            "SELECT jsonb_build_object('source',e.source_id,'target',e.target_id,'type',e.edge_type) AS value FROM {} e JOIN {} a ON a.id=e.source_id JOIN {} b ON b.id=e.target_id WHERE {a} AND {b} ORDER BY e.id LIMIT 100001",
            self.table("edges"),
            self.table("memories"),
            self.table("memories")
        );
        let edges = rows(&mut *tx, &s).await?;
        if edges.len() > 100000 {
            return Err("PostgreSQL export edge limit exceeded".into());
        }
        tx.commit().await.map_err(error)?;
        Ok(json!({"total_nodes":nodes.len(),"total_edges":edges.len(),"nodes":nodes,"edges":edges}))
    }
    pub async fn import_graph(&self, data: &Value) -> Result<Value, String> {
        let object = data
            .as_object()
            .ok_or("PostgreSQL graph import must be object")?;
        let nodes = object.get("nodes").map_or(Ok(&[][..]), |v| {
            v.as_array()
                .map(Vec::as_slice)
                .ok_or("PostgreSQL graph nodes must be array")
        })?;
        let edges = object.get("edges").map_or(Ok(&[][..]), |v| {
            v.as_array()
                .map(Vec::as_slice)
                .ok_or("PostgreSQL graph edges must be array")
        })?;
        if nodes.len() > 10000 || edges.len() > 100000 {
            return Err("PostgreSQL graph import exceeds limit".into());
        }
        let nodes = nodes
            .iter()
            .map(|n| self.prepare(n))
            .collect::<Result<Vec<_>, _>>()?;
        let edges = edges
            .iter()
            .map(|edge| {
                let source = edge["source"].as_str().ok_or("graph edge source missing")?;
                let target = edge["target"].as_str().ok_or("graph edge target missing")?;
                let kind = edge["type"].as_str().ok_or("graph edge type missing")?;
                self.edge_statement(source, target, kind, "add")?;
                Ok((source, target, kind))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let mut tx = self.pool.begin().await.map_err(error)?;
        for node in &nodes {
            if execute(&mut *tx, &self.insert_statement(node)).await? != 1 {
                return Err("PostgreSQL import node outside scope".into());
            }
        }
        for (source, target, kind) in &edges {
            if execute(&mut *tx, &self.edge_statement(source, target, kind, "add")?).await? == 0 {
                // Existing edges are idempotent; missing or foreign endpoints abort
                // the complete import rather than acknowledging a partial graph.
                if !rows(
                    &mut *tx,
                    &self.edge_statement(source, target, kind, "exists")?,
                )
                .await?
                .first()
                .and_then(Value::as_bool)
                .unwrap_or(false)
                {
                    return Err("PostgreSQL import edge endpoint missing or outside scope".into());
                }
            }
        }
        tx.commit().await.map_err(error)?;
        Ok(json!({"nodes":nodes.len(),"edges":edges.len()}))
    }
    pub async fn tag_neighbors(
        &self,
        tags: &[String],
        excluded: &[String],
        top_k: usize,
        min_overlap: usize,
    ) -> Result<Vec<Value>, String> {
        if tags.len() > 10000 || excluded.len() > 10000 || top_k > 10000 {
            return Err("PostgreSQL tag query exceeds limit".into());
        }
        let mut s = Statement::default();
        let boundary = s.scoped(&self.tenant, self.scope.as_ref(), "m");
        let tags = s.json(json!(tags));
        let excluded = s.json(json!(excluded));
        let k = s.scalar(json!(top_k));
        let minimum = s.scalar(json!(min_overlap));
        s.sql = format!(
            "SELECT {} AS value FROM {} m CROSS JOIN LATERAL (SELECT COUNT(*) AS overlap FROM jsonb_array_elements_text(COALESCE(m.properties->'tags','[]'::jsonb)) t(tag) WHERE t.tag IN (SELECT jsonb_array_elements_text({tags}))) overlap WHERE {boundary} AND NOT m.id IN (SELECT jsonb_array_elements_text({excluded})) AND m.properties->>'status'='activated' AND COALESCE(m.properties->>'type','')<>'reasoning' AND m.properties->>'memory_type'<>'WorkingMemory' AND overlap.overlap>={minimum}::bigint ORDER BY overlap.overlap DESC,m.id LIMIT {k}::bigint",
            self.select_node("m", true),
            self.table("memories")
        );
        rows(&self.pool, &s).await
    }
    /// Revalidate full source records while holding row locks, then atomically
    /// save model-derived nodes and relationships. Scope changes invalidate work.
    pub async fn apply_derived_plan(
        &self,
        sources: &[Value],
        nodes: &[Value],
        edges: &[(String, String, String)],
    ) -> Result<(u64, u64), String> {
        let mut tx = self.pool.begin().await.map_err(error)?;
        let result = self
            .write_derived_plan(&mut tx, sources, nodes, edges)
            .await?;
        tx.commit().await.map_err(error)?;
        Ok(result)
    }
    async fn write_derived_plan(
        &self,
        connection: &mut sqlx::PgConnection,
        sources: &[Value],
        nodes: &[Value],
        edges: &[(String, String, String)],
    ) -> Result<(u64, u64), String> {
        if sources.is_empty()
            || sources.len() > 10000
            || nodes.len() > 10000
            || edges.len() > 100000
        {
            return Err("invalid PostgreSQL derived plan limits".into());
        }
        let prepared = nodes
            .iter()
            .map(|v| self.prepare(v))
            .collect::<Result<Vec<_>, _>>()?;
        let mut ids = std::collections::HashSet::new();
        for source in sources {
            let id = source["id"]
                .as_str()
                .ok_or("PostgreSQL source snapshot ID missing")?;
            if !ids.insert(id.to_owned()) {
                return Err("duplicate PostgreSQL source snapshot".into());
            }
        }
        let mut s = Statement::default();
        let boundary = s.scoped(&self.tenant, self.scope.as_ref(), "m");
        let ids_parameter = s.json(json!(ids.iter().collect::<Vec<_>>()));
        s.sql = format!(
            "SELECT {} AS value FROM {} m WHERE {boundary} AND m.id IN (SELECT jsonb_array_elements_text({ids_parameter})) ORDER BY m.id FOR UPDATE",
            self.select_node("m", true),
            self.table("memories")
        );
        let current = rows(&mut *connection, &s)
            .await?
            .into_iter()
            .map(|v| (v["id"].as_str().unwrap().to_owned(), v))
            .collect::<std::collections::HashMap<_, _>>();
        if sources
            .iter()
            .any(|snapshot| current.get(snapshot["id"].as_str().unwrap()) != Some(snapshot))
        {
            return Err("PostgreSQL derived plan source changed or left authorized scope".into());
        }
        let mut allowed = ids;
        for node in &prepared {
            if !allowed.insert(node.id.clone()) {
                return Err(
                    "PostgreSQL derived node ID collides with a source or another derived node"
                        .into(),
                );
            }
        }
        for (source, target, kind) in edges {
            if !allowed.contains(source)
                || !allowed.contains(target)
                || !matches!(kind.as_str(), "PARENT" | "RELATED" | "FOLLOWING")
            {
                return Err("PostgreSQL derived relation references unverified endpoint".into());
            }
        }
        for node in &prepared {
            if execute(&mut *connection, &self.node_insert_statement(node, false)).await? != 1 {
                return Err("PostgreSQL derived node ID already exists".into());
            }
        }
        let mut linked = 0;
        for (source, target, kind) in edges {
            linked += execute(
                &mut *connection,
                &self.edge_statement(source, target, kind, "add")?,
            )
            .await?;
        }
        Ok((nodes.len() as u64, linked))
    }
    fn organization_scope_key(&self) -> Result<String, String> {
        serde_json::to_string(&self.scope).map_err(|_| "cannot encode organization scope".into())
    }
    /// The task identity is immutable within a tenant and Cube. The first
    /// reserved model output wins, including when another worker races us.
    pub async fn reserve_organization_plan(
        &self,
        task: &str,
        source: &str,
        plan: &Value,
    ) -> Result<Value, String> {
        text(task, "organization task")?;
        text(source, "organization source")?;
        let sources = plan["sources"]
            .as_array()
            .ok_or("organization sources missing")?;
        if !sources.iter().any(|v| v["id"].as_str() == Some(source))
            || !plan["nodes"].is_array()
            || !plan["edges"].is_array()
        {
            return Err("invalid organization plan".into());
        }
        let sql = format!(
            "INSERT INTO {} AS existing (user_name,scope_key,task_id,source_id,plan) VALUES ($1,$2,$3,$4,$5) ON CONFLICT(user_name,scope_key,task_id) DO UPDATE SET task_id=existing.task_id WHERE existing.source_id=EXCLUDED.source_id RETURNING plan",
            self.table("organization_plans")
        );
        let row = sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(self.organization_scope_key()?)
            .bind(task)
            .bind(source)
            .bind(Json(plan.clone()))
            .fetch_optional(&self.pool)
            .await
            .map_err(error)?
            .ok_or("organization task already bound to another source")?;
        row.try_get::<Json<Value>, _>("plan")
            .map(|v| v.0)
            .map_err(error)
    }
    pub async fn organization_plan(
        &self,
        task: &str,
        source: &str,
    ) -> Result<Option<Value>, String> {
        text(task, "organization task")?;
        text(source, "organization source")?;
        let sql = format!(
            "SELECT source_id,plan FROM {} WHERE user_name=$1 AND scope_key=$2 AND task_id=$3",
            self.table("organization_plans")
        );
        let row = sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(self.organization_scope_key()?)
            .bind(task)
            .fetch_optional(&self.pool)
            .await
            .map_err(error)?;
        row.map(|row| {
            if row.try_get::<String, _>("source_id").map_err(error)? != source {
                return Err("organization task already bound to another source".into());
            }
            row.try_get::<Json<Value>, _>("plan")
                .map(|v| v.0)
                .map_err(error)
        })
        .transpose()
    }
    /// Durable ownership survives worker death. Only the original task may
    /// resume an unfinished run; a completed run permits the next task.
    pub async fn claim_optimization(&self, task: &str, memory_type: &str) -> Result<(), String> {
        text(task, "optimization task")?;
        if !matches!(memory_type, "LongTermMemory" | "UserMemory") {
            return Err("invalid optimization memory type".into());
        }
        let sql = format!(
            "INSERT INTO {} AS existing (user_name,scope_key,memory_type,task_id) VALUES ($1,$2,$3,$4) ON CONFLICT(user_name,scope_key,memory_type) DO UPDATE SET task_id=EXCLUDED.task_id,completed=FALSE WHERE existing.completed OR existing.task_id=EXCLUDED.task_id RETURNING task_id",
            self.table("optimization_runs")
        );
        let mut tx = self.pool.begin().await.map_err(error)?;
        let claimed = sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(self.organization_scope_key()?)
            .bind(memory_type)
            .bind(task)
            .fetch_optional(&mut *tx)
            .await
            .map_err(error)?;
        if claimed.is_none() {
            return Err("another unfinished optimization owns this Cube memory type; resume its original task".into());
        }
        self.check_optimization_not_cancelled(&mut tx, task).await?;
        tx.commit().await.map_err(error)?;
        Ok(())
    }
    /// Cancel queued or running work without releasing a different task's ownership.
    pub async fn request_optimization_cancellation(
        &self,
        task: &str,
        memory_type: &str,
    ) -> Result<(), String> {
        text(task, "optimization task")?;
        if !matches!(memory_type, "LongTermMemory" | "UserMemory") {
            return Err("invalid optimization memory type".into());
        }
        let mut tx = self.pool.begin().await.map_err(error)?;
        let scope = self.organization_scope_key()?;
        // Insert a completed sentinel when the slot has never been claimed. The
        // conflicting upsert locks the owner row, serializing with claim/apply.
        let sql = format!(
            "INSERT INTO {} AS existing (user_name,scope_key,memory_type,task_id,completed) VALUES ($1,$2,$3,$4,TRUE) ON CONFLICT(user_name,scope_key,memory_type) DO UPDATE SET completed=existing.completed RETURNING task_id",
            self.table("optimization_runs")
        );
        sqlx::query_scalar::<_, String>(&sql)
            .bind(&self.tenant)
            .bind(&scope)
            .bind(memory_type)
            .bind(task)
            .fetch_one(&mut *tx)
            .await
            .map_err(error)?;
        let sql = format!(
            "INSERT INTO {} (user_name,scope_key,task_id,memory_type) VALUES ($1,$2,$3,$4) ON CONFLICT DO NOTHING",
            self.table("optimization_cancellations")
        );
        sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(&scope)
            .bind(task)
            .bind(memory_type)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        let sql = format!(
            "UPDATE {} SET completed=TRUE WHERE user_name=$1 AND scope_key=$2 AND memory_type=$3 AND task_id=$4",
            self.table("optimization_runs")
        );
        sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(&scope)
            .bind(memory_type)
            .bind(task)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        tx.commit().await.map_err(error)?;
        Ok(())
    }
    pub async fn optimization_cancelled(&self, task: &str) -> Result<bool, String> {
        text(task, "optimization task")?;
        let sql = format!(
            "SELECT EXISTS (SELECT 1 FROM {} WHERE user_name=$1 AND scope_key=$2 AND task_id=$3)",
            self.table("optimization_cancellations")
        );
        sqlx::query_scalar(&sql)
            .bind(&self.tenant)
            .bind(self.organization_scope_key()?)
            .bind(task)
            .fetch_one(&self.pool)
            .await
            .map_err(error)
    }
    async fn check_optimization_not_cancelled(
        &self,
        connection: &mut sqlx::PgConnection,
        task: &str,
    ) -> Result<(), String> {
        let sql = format!(
            "SELECT EXISTS (SELECT 1 FROM {} WHERE user_name=$1 AND scope_key=$2 AND task_id=$3)",
            self.table("optimization_cancellations")
        );
        let cancelled: bool = sqlx::query_scalar(&sql)
            .bind(&self.tenant)
            .bind(self.organization_scope_key()?)
            .bind(task)
            .fetch_one(connection)
            .await
            .map_err(error)?;
        if cancelled {
            return Err("optimization task was cancelled; use a new task identity".into());
        }
        Ok(())
    }
    /// Fence pending graph writes before releasing a failed/interrupted run.
    /// Previously committed groups remain intact; cancelled identities never
    /// regain ownership, including after a new run completes.
    pub async fn cancel_optimization(
        &self,
        task: &str,
        memory_type: &str,
    ) -> Result<Value, String> {
        text(task, "optimization task")?;
        let mut tx = self.pool.begin().await.map_err(error)?;
        let scope = self.organization_scope_key()?;
        let sql = format!(
            "SELECT task_id FROM {} WHERE user_name=$1 AND scope_key=$2 AND memory_type=$3 FOR UPDATE",
            self.table("optimization_runs")
        );
        let current: Option<String> = sqlx::query_scalar(&sql)
            .bind(&self.tenant)
            .bind(&scope)
            .bind(memory_type)
            .fetch_optional(&mut *tx)
            .await
            .map_err(error)?;
        if current.as_deref() != Some(task) {
            return Err(
                "optimization cancellation requires the current task and memory type".into(),
            );
        }
        let sql = format!(
            "INSERT INTO {} (user_name,scope_key,task_id,memory_type) VALUES ($1,$2,$3,$4) ON CONFLICT DO NOTHING",
            self.table("optimization_cancellations")
        );
        sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(&scope)
            .bind(task)
            .bind(memory_type)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        let sql = format!(
            "UPDATE {} SET completed=TRUE WHERE user_name=$1 AND scope_key=$2 AND memory_type=$3 AND task_id=$4",
            self.table("optimization_runs")
        );
        sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(&scope)
            .bind(memory_type)
            .bind(task)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        tx.commit().await.map_err(error)?;
        Ok(json!({"task_id":task,"cancelled":true,"committed_groups_preserved":true}))
    }
    pub async fn complete_optimization(&self, task: &str, memory_type: &str) -> Result<(), String> {
        text(task, "optimization task")?;
        let mut tx = self.pool.begin().await.map_err(error)?;
        let sql = format!(
            "UPDATE {} SET completed=TRUE WHERE user_name=$1 AND scope_key=$2 AND memory_type=$3 AND task_id=$4 AND EXISTS (SELECT 1 FROM {} p WHERE p.user_name=$1 AND p.scope_key=$2 AND p.task_id=$4 AND p.result IS NOT NULL AND p.plan->'result'->>'operation'='optimize' AND p.plan->'result'->>'memory_type'=$3)",
            self.table("optimization_runs"),
            self.table("organization_plans")
        );
        sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(self.organization_scope_key()?)
            .bind(memory_type)
            .bind(task)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        self.check_optimization_not_cancelled(&mut tx, task).await?;
        tx.commit().await.map_err(error)?;
        Ok(())
    }
    /// Persist a completed optimizer decision that requires no graph writes.
    pub async fn reserve_optimization_noop(
        &self,
        task: &str,
        memory_type: &str,
        candidates: usize,
    ) -> Result<Value, String> {
        text(task, "optimization task")?;
        if !matches!(memory_type, "LongTermMemory" | "UserMemory") || candidates > 10000 {
            return Err("invalid optimization no-op".into());
        }
        let plan = json!({"sources":[],"nodes":[],"edges":[],
            "result":{"operation":"optimize","memory_type":memory_type,"candidates":candidates,"groups":[]}});
        let receipt = json!({"result":plan["result"],"written_nodes":0,"linked_edges":0});
        // First writer wins even when a concurrent worker selected a different
        // candidate set. Return its manifest rather than replacing its plan.
        let sql = format!(
            "INSERT INTO {} AS existing (user_name,scope_key,task_id,source_id,plan,result) VALUES ($1,$2,$3,'@optimization:no-op',$4,$5) ON CONFLICT(user_name,scope_key,task_id) DO UPDATE SET task_id=existing.task_id RETURNING plan",
            self.table("organization_plans")
        );
        let row = sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(self.organization_scope_key()?)
            .bind(task)
            .bind(Json(plan))
            .bind(Json(receipt))
            .fetch_one(&self.pool)
            .await
            .map_err(error)?;
        row.try_get::<Json<Value>, _>("plan")
            .map(|v| v.0)
            .map_err(error)
    }
    /// Read an authorized task manifest without re-selecting its source nodes.
    /// Optimizers use this to resume the original partition after partial writes.
    pub async fn organization_record(&self, task: &str) -> Result<Option<Value>, String> {
        text(task, "organization task")?;
        let sql = format!(
            "SELECT jsonb_build_object('source_id',source_id,'plan',plan,'receipt',result) AS value FROM {} WHERE user_name=$1 AND scope_key=$2 AND task_id=$3",
            self.table("organization_plans")
        );
        let row = sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(self.organization_scope_key()?)
            .bind(task)
            .fetch_optional(&self.pool)
            .await
            .map_err(error)?;
        row.map(|row| {
            row.try_get::<Json<Value>, _>("value")
                .map(|v| v.0)
                .map_err(error)
        })
        .transpose()
    }
    /// Save derived graph changes and their durable receipt in one transaction.
    /// A replay returns the original receipt even after source mutation/deletion.
    pub async fn apply_organization_plan(&self, task: &str, source: &str) -> Result<Value, String> {
        text(task, "organization task")?;
        text(source, "organization source")?;
        let mut tx = self.pool.begin().await.map_err(error)?;
        let scope = self.organization_scope_key()?;
        let sql = format!(
            "SELECT source_id,plan,result FROM {} WHERE user_name=$1 AND scope_key=$2 AND task_id=$3 FOR UPDATE",
            self.table("organization_plans")
        );
        let row = sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(&scope)
            .bind(task)
            .fetch_optional(&mut *tx)
            .await
            .map_err(error)?
            .ok_or("organization plan not found")?;
        if row.try_get::<String, _>("source_id").map_err(error)? != source {
            return Err("organization task already bound to another source".into());
        }
        if let Some(result) = row
            .try_get::<Option<Json<Value>>, _>("result")
            .map_err(error)?
        {
            tx.commit().await.map_err(error)?;
            return Ok(result.0);
        }
        let plan = row.try_get::<Json<Value>, _>("plan").map_err(error)?.0;
        let sources = plan["sources"]
            .as_array()
            .ok_or("organization sources missing")?;
        let nodes = plan["nodes"]
            .as_array()
            .ok_or("organization nodes missing")?;
        let edges: Vec<(String, String, String)> = serde_json::from_value(plan["edges"].clone())
            .map_err(|_| "invalid organization edges")?;
        if matches!(
            plan["result"]["operation"].as_str(),
            Some("optimize" | "optimization_cluster")
        ) {
            let root = if plan["result"]["operation"] == "optimize" {
                task
            } else {
                plan["result"]["root_task"]
                    .as_str()
                    .or_else(|| task.rsplit_once(":cluster:").map(|(root, _)| root))
                    .ok_or("optimization cluster root missing")?
            };
            let memory_type = plan["result"]["memory_type"]
                .as_str()
                .or_else(|| {
                    sources
                        .first()
                        .and_then(|source| source["metadata"]["memory_type"].as_str())
                })
                .ok_or("optimization memory type missing")?;
            let sql = format!(
                "SELECT task_id,completed FROM {} WHERE user_name=$1 AND scope_key=$2 AND memory_type=$3 FOR UPDATE",
                self.table("optimization_runs")
            );
            let owner = sqlx::query(&sql)
                .bind(&self.tenant)
                .bind(&scope)
                .bind(memory_type)
                .fetch_optional(&mut *tx)
                .await
                .map_err(error)?
                .ok_or("optimization ownership missing")?;
            self.check_optimization_not_cancelled(&mut tx, root).await?;
            if owner.try_get::<String, _>("task_id").map_err(error)? != root
                || owner.try_get::<bool, _>("completed").map_err(error)?
            {
                return Err("optimization ownership changed; refusing stale graph writes".into());
            }
        }
        let (written, linked) = self
            .write_derived_plan(&mut tx, sources, nodes, &edges)
            .await?;
        let result = json!({"result":plan["result"],"written_nodes":written,"linked_edges":linked});
        let sql = format!(
            "UPDATE {} SET result=$4 WHERE user_name=$1 AND scope_key=$2 AND task_id=$3",
            self.table("organization_plans")
        );
        sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(scope)
            .bind(task)
            .bind(Json(result.clone()))
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        tx.commit().await.map_err(error)?;
        Ok(result)
    }
    /// These methods are placeholders in the referenced upstream backend too.
    pub fn detect_conflicts(&self) -> Vec<(String, String)> {
        vec![]
    }
    pub fn deduplicate_nodes(&self) {}
    pub fn merge_nodes(&self, _: &str, _: &str) -> Result<String, String> {
        Err("PostgresGraphDB.merge_nodes is not implemented upstream".into())
    }
}
