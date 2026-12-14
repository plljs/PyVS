//! PolarDB AGE Memory-label storage. This adapter uses the upstream graph
//! schema, not the relational tables initialized by PostgresGraph.
#[path = "memos_polardb_feedback.rs"]
mod feedback;
use crate::memos_postgres::{ConnectionConfig, CubeScope, PostgresGraph};
use poem_sandbox::NetworkGuard;
use serde_json::{Value, json};
use sqlx::Row;
use std::time::Duration;

#[derive(Clone)]
pub struct PolarDbGraph {
    connection: PostgresGraph,
    graph: String,
    tenant: String,
    scope: CubeScope,
    dimension: usize,
}

fn validate_metadata_filters(filters: &Value) -> Result<(), String> {
    let items = filters
        .as_array()
        .ok_or("PolarDB metadata filters must be an array")?;
    if items.len() > 100 {
        return Err("PolarDB metadata filter limit exceeded".into());
    }
    for item in items {
        let object = item.as_object().ok_or("invalid PolarDB metadata filter")?;
        if object
            .keys()
            .any(|key| !matches!(key.as_str(), "field" | "op" | "value"))
        {
            return Err("unknown PolarDB metadata filter field".into());
        }
        let field = item
            .get("field")
            .and_then(Value::as_str)
            .ok_or("metadata field required")?;
        if field.is_empty() || field.len() > 256 || field.contains('\0') {
            return Err("invalid PolarDB metadata field".into());
        }
        let op = match item.get("op") {
            None => "=",
            Some(value) => value.as_str().ok_or("invalid metadata operator")?,
        };
        let value = item.get("value").ok_or("metadata value required")?;
        let valid = match op {
            "=" | "contains" => true,
            "in" => value.as_array().is_some_and(|v| v.len() <= 10000),
            "starts_with" | "ends_with" | "like" => value.is_string(),
            ">" | ">=" | "<" | "<=" => value.is_number() || value.is_string(),
            _ => false,
        };
        if !valid {
            return Err("unsupported metadata operator or value type".into());
        }
    }
    Ok(())
}

fn vector_column(dimension: usize) -> Result<&'static str, String> {
    match dimension {
        1024 => Ok("embedding"),
        768 => Ok("embedding_768"),
        3072 => Ok("embedding_3072"),
        _ => Err("PolarDB AGE supports vector dimensions 768, 1024 or 3072".into()),
    }
}

fn keyword_result(properties: &Value, fields: &[String]) -> Value {
    let mut result = json!({"id": properties["id"]});
    for field in fields {
        let mut chars = field.chars();
        let valid = chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
        if valid && field != "id" {
            if let Some(value) = properties.get(field) {
                result[field] = value.clone();
            }
        }
    }
    result
}

fn fulltext_input(words: &[String], column: &str, config: &str) -> Result<String, String> {
    if words.len() > 1000
        || words.iter().any(|s| s.contains('\0'))
        || words.iter().map(String::len).sum::<usize>() > 65536
        || column.is_empty()
        || column.len() > 63
        || !column
            .bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || (i > 0 && b.is_ascii_digit()))
        || config.is_empty()
        || config.len() > 256
        || config.contains('\0')
    {
        return Err("invalid PolarDB fulltext query".into());
    }
    Ok(words.join(" | "))
}
fn deletion_record(record: &str) -> Result<(), String> {
    if record.trim().is_empty() || record.len() > 4096 || record.contains('\0') {
        return Err("invalid PolarDB deletion record ID".into());
    }
    Ok(())
}
fn filtered_deletion_input(
    ids: &[String],
    files: &[String],
    filter: Option<&Value>,
) -> Result<Option<(String, Vec<Value>)>, String> {
    for values in [ids, files] {
        if values.len() > 10000
            || values
                .iter()
                .any(|v| v.trim().is_empty() || v.len() > 4096 || v.contains('\0'))
        {
            return Err("invalid PolarDB filtered deletion IDs".into());
        }
    }
    let compiled = crate::memos_polardb_filter::compile(filter, 3)?;
    if ids.is_empty() && files.is_empty() && compiled.1.is_empty() {
        return Ok(None);
    }
    Ok(Some(compiled))
}
fn legacy_tag_overlap(value: &Value, tags: &[String]) -> usize {
    let decoded = value
        .as_str()
        .and_then(|s| serde_json::from_str::<Value>(s).ok());
    let value = decoded.as_ref().unwrap_or(value);
    tags.iter()
        .filter(|tag| match value {
            Value::Array(values) => values.iter().any(|v| v.as_str() == Some(tag.as_str())),
            Value::Object(values) => values.contains_key(tag.as_str()),
            Value::String(text) if decoded.is_some() => text.contains(tag.as_str()),
            _ => false,
        })
        .count()
}
fn deletion_column_assignment(kind: Option<&str>, restoring: bool) -> Result<&'static str, String> {
    match (kind, restoring) {
        (None, _) => Ok(""),
        (Some(_), true) => Ok(",deletetime=NULL"),
        (Some("timestamp"), false) => Ok(",deletetime=($2::jsonb->>'delete_time')::timestamp"),
        (Some("timestamptz"), false) => {
            Ok(",deletetime=(($2::jsonb->>'delete_time')::timestamp AT TIME ZONE 'UTC')")
        }
        (Some("text" | "varchar" | "bpchar"), false) => Ok(",deletetime=$2::jsonb->>'delete_time'"),
        _ => Err("unsupported PolarDB deletetime column type".into()),
    }
}

pub struct FulltextOptions<'a> {
    pub words: &'a [String],
    /// None selects upstream TFIDF keyword matching without ranking.
    pub top_k: Option<usize>,
    pub threshold: Option<f64>,
    pub memory_type: Option<&'a str>,
    pub status: Option<&'a str>,
    pub search_filter: &'a Value,
    pub filter: Option<&'a Value>,
    pub return_fields: &'a [String],
    pub tsvector_field: &'a str,
    pub tsquery_config: &'a str,
}

fn validate_organization_tasks(tasks: &[Value], owner: &str, cube: &str) -> Result<(), String> {
    if tasks.len() > 1000 {
        return Err("PolarDB outbox batch limit exceeded".into());
    }
    let mut identities = std::collections::BTreeSet::new();
    for task in tasks {
        let id = task["item_id"]
            .as_str()
            .ok_or("PolarDB outbox task ID missing")?;
        let content: Value = serde_json::from_str(
            task["content"]
                .as_str()
                .ok_or("PolarDB outbox content missing")?,
        )
        .map_err(|_| "invalid PolarDB outbox content")?;
        let optimizing = task["label"] == "polardb_optimize";
        let source = if optimizing {
            id
        } else {
            content["id"]
                .as_str()
                .ok_or("PolarDB outbox source missing")?
        };
        organization_identity(id, source)?;
        let valid_operation = if optimizing {
            matches!(
                content["memory_type"].as_str(),
                Some("LongTermMemory" | "UserMemory")
            ) && content["candidate_limit"]
                .as_u64()
                .is_some_and(|k| (20..=10000).contains(&k))
        } else {
            task["label"] == "polardb_organize"
                && content["top_k"]
                    .as_u64()
                    .is_some_and(|k| (1..=100).contains(&k))
        };
        if !identities.insert(id)
            || task.to_string().len() > 262144
            || task["user_id"].as_str() != Some(owner)
            || !valid_operation
            || content["cube_id"].as_str() != Some(cube)
            || !content["target_binding"]
                .as_str()
                .is_some_and(|s| !s.is_empty() && s.len() <= 4096)
            || !content["slot"]
                .as_str()
                .is_some_and(|s| !s.is_empty() && s.len() <= 256)
            || !task["session_id"]
                .as_str()
                .is_some_and(|s| !s.is_empty() && s.len() <= 4096)
            || !task["mem_cube_id"]
                .as_str()
                .is_some_and(|s| !s.is_empty() && s.len() <= 4096)
        {
            return Err("invalid PolarDB organization outbox payload or scope".into());
        }
    }
    Ok(())
}

fn grouping_fields(fields: &[String]) -> Result<Value, String> {
    if fields.is_empty() || fields.len() > 16 {
        return Err("PolarDB grouping requires 1..16 fields".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    for field in fields {
        if field.is_empty()
            || field.len() > 256
            || field.contains('\0')
            || field == "count"
            || !seen.insert(field)
        {
            return Err("invalid or duplicate PolarDB grouping field".into());
        }
    }
    Ok(json!(fields))
}

fn optimization_manifest(
    plan: &Value,
    kind: &str,
    dimension: usize,
    scope: &Value,
) -> Result<(), String> {
    if !matches!(kind, "LongTermMemory" | "UserMemory") {
        return Err("invalid PolarDB optimization memory type".into());
    }
    let source = plan
        .get("sources")
        .and_then(Value::as_array)
        .ok_or("optimization sources missing")?;
    let data = json!({"nodes":source,"edges":[]});
    let prepared = snapshot(&data, dimension, scope)?;
    if source
        .iter()
        .any(|n| n["metadata"]["memory_type"] != kind || n["metadata"]["status"] != "activated")
    {
        return Err("optimization sources must have matching active memory type".into());
    }
    let groups = plan
        .get("groups")
        .and_then(Value::as_array)
        .filter(|v| v.len() <= 10000)
        .ok_or("optimization groups missing or too large")?;
    let mut grouped = std::collections::BTreeSet::new();
    for group in groups {
        let ids = group
            .as_array()
            .filter(|v| !v.is_empty() && v.len() <= 10000)
            .ok_or("invalid optimization group")?;
        for id in ids {
            let id = id.as_str().ok_or("invalid optimization group ID")?;
            if !prepared.ids.contains(id) || !grouped.insert(id) {
                return Err("optimization groups contain duplicate or unknown source".into());
            }
        }
    }
    if plan.as_object().is_none_or(|p| {
        p.keys()
            .any(|k| !matches!(k.as_str(), "sources" | "groups"))
    }) {
        return Err("unexpected optimization manifest field".into());
    }
    Ok(())
}

struct SubgraphTraversal {
    core: String,
    visited: std::collections::BTreeSet<String>,
    neighbors: std::collections::BTreeMap<String, Value>,
    edges: std::collections::BTreeMap<(String, String, String), Value>,
}

fn validate_optimization_group(manifest: &Value, index: usize, plan: &Value) -> Result<(), String> {
    let group = manifest["groups"]
        .as_array()
        .and_then(|v| v.get(index))
        .and_then(Value::as_array)
        .ok_or("PolarDB optimizer group missing")?;
    let sources = manifest["sources"]
        .as_array()
        .ok_or("PolarDB optimizer sources missing")?;
    let actual = plan["sources"]
        .as_array()
        .ok_or("PolarDB group sources missing")?;
    if actual.len() != group.len() {
        return Err("PolarDB optimizer group source count mismatch".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    for node in actual {
        let id = node["id"]
            .as_str()
            .ok_or("invalid PolarDB group source ID")?;
        if !seen.insert(id)
            || !group.iter().any(|v| v.as_str() == Some(id))
            || !sources.iter().any(|v| v == node)
        {
            return Err("PolarDB optimizer group sources differ from manifest".into());
        }
    }
    Ok(())
}
impl SubgraphTraversal {
    fn new(core: &str, graph_id: String) -> Self {
        Self {
            core: core.into(),
            visited: std::collections::BTreeSet::from([graph_id]),
            neighbors: Default::default(),
            edges: Default::default(),
        }
    }
    fn accept(
        &mut self,
        graph_id: String,
        node: Value,
        edge: Value,
    ) -> Result<Option<String>, String> {
        let id = node["id"]
            .as_str()
            .ok_or("invalid PolarDB traversal node")?
            .to_owned();
        let source = edge["source"]
            .as_str()
            .ok_or("invalid PolarDB traversal source")?
            .to_owned();
        let target = edge["target"]
            .as_str()
            .ok_or("invalid PolarDB traversal target")?
            .to_owned();
        let label = edge["type"]
            .as_str()
            .ok_or("invalid PolarDB traversal edge")?
            .to_owned();
        if target != id {
            return Err("PolarDB traversal endpoint mismatch".into());
        }
        self.edges.insert((source, target, label), edge);
        if id != self.core {
            self.neighbors.insert(id, node);
        }
        let fresh = self.visited.insert(graph_id.clone());
        if self.visited.len() > 10000 || self.edges.len() > 100000 {
            return Err("PolarDB subgraph limit exceeded".into());
        }
        Ok(fresh.then_some(graph_id))
    }
}
fn failure(_: sqlx::Error) -> String {
    "PolarDB AGE operation failed".into()
}
const EDGE_TYPES: [&str; 6] = [
    "AGGREGATE_TO",
    "FOLLOWS",
    "INFERS",
    "MERGED_TO",
    "RELATE_TO",
    "PARENT",
];
fn edge_label(label: &str) -> Result<&str, String> {
    if EDGE_TYPES.contains(&label) {
        Ok(label)
    } else {
        Err("unsupported PolarDB edge label".into())
    }
}
fn update_fields(fields: Value, scope: &Value) -> Result<(Value, Option<Value>), String> {
    let mut fields = fields
        .as_object()
        .cloned()
        .ok_or("PolarDB update fields must be an object")?;
    if fields.contains_key("id") || fields.contains_key("graph_id") {
        return Err("PolarDB node identity is immutable".into());
    }
    for (key, expected) in scope.as_object().expect("scope object") {
        if fields.get(key).is_some_and(|actual| actual != expected) {
            return Err("PolarDB node scope is immutable".into());
        }
        fields.remove(key);
    }
    if fields.get("memory").is_some_and(|v| !v.is_string()) {
        return Err("PolarDB memory must be text".into());
    }
    let vector = fields.remove("embedding");
    fields.insert("updated_at".into(), json!(chrono::Utc::now().to_rfc3339()));
    Ok((Value::Object(fields), vector))
}
fn embedding(value: &Value, dimension: usize) -> Result<Option<String>, String> {
    if value.is_null() || value.as_array().is_some_and(Vec::is_empty) {
        return Ok(None);
    }
    let values = value
        .as_array()
        .ok_or("PolarDB embedding must be an array")?;
    if values.len() != dimension
        || values
            .iter()
            .any(|v| v.as_f64().is_none_or(|n| !n.is_finite()))
    {
        return Err("invalid PolarDB embedding dimension or value".into());
    }
    Ok(Some(value.to_string()))
}
struct Snapshot<'a> {
    nodes: &'a [Value],
    edges: &'a [Value],
    ids: std::collections::BTreeSet<&'a str>,
}
fn deletion_ids(ids: &[String]) -> Result<std::collections::BTreeSet<&str>, String> {
    if ids.is_empty()
        || ids.len() > 10000
        || ids.iter().any(|id| id.is_empty() || id.contains('\0'))
    {
        return Err("PolarDB deletion requires 1 to 10000 nonempty valid IDs".into());
    }
    Ok(ids.iter().map(String::as_str).collect())
}
fn organization_identity(task: &str, source: &str) -> Result<(), String> {
    if [task, source]
        .iter()
        .any(|value| value.is_empty() || value.len() > 4096 || value.contains('\0'))
    {
        return Err("invalid PolarDB organization task/source identity".into());
    }
    Ok(())
}
fn snapshot<'a>(data: &'a Value, dimension: usize, scope: &Value) -> Result<Snapshot<'a>, String> {
    let nodes = data
        .get("nodes")
        .and_then(Value::as_array)
        .ok_or("PolarDB snapshot nodes must be an array")?;
    let edges = data
        .get("edges")
        .and_then(Value::as_array)
        .ok_or("PolarDB snapshot edges must be an array")?;
    if nodes.len() > 10000 || edges.len() > 100000 {
        return Err("PolarDB import exceeds limit".into());
    }
    let mut ids = std::collections::BTreeSet::new();
    for node in nodes {
        let id = node["id"]
            .as_str()
            .filter(|s| !s.is_empty() && !s.contains('\0'))
            .ok_or("invalid PolarDB snapshot ID")?;
        if !ids.insert(id) {
            return Err("duplicate PolarDB snapshot ID".into());
        }
        if !node["memory"].is_string() || !node["metadata"].is_object() {
            return Err("invalid PolarDB snapshot node".into());
        }
        embedding(&node["metadata"]["embedding"], dimension)?;
        for (key, value) in scope.as_object().ok_or("invalid PolarDB scope")? {
            if node["metadata"]
                .get(key)
                .is_some_and(|actual| actual != value)
            {
                return Err("PolarDB snapshot scope mismatch".into());
            }
        }
    }
    for edge in edges {
        let source = edge["source"]
            .as_str()
            .ok_or("snapshot edge source missing")?;
        let target = edge["target"]
            .as_str()
            .ok_or("snapshot edge target missing")?;
        edge_label(edge["type"].as_str().ok_or("snapshot edge type missing")?)?;
        if !ids.contains(source) || !ids.contains(target) {
            return Err("snapshot edge endpoint missing".into());
        }
    }
    Ok(Snapshot { nodes, edges, ids })
}
impl PolarDbGraph {
    /// The trusted config schema must be the existing AGE graph name (usually
    /// `<db_name>_graph`). Does not create substitute relational tables.
    pub async fn connect(
        config: ConnectionConfig,
        tenant: String,
        scope: CubeScope,
        guard: NetworkGuard,
        timeout: Duration,
    ) -> Result<Self, String> {
        vector_column(config.dimension)?;
        let graph = config.schema.clone();
        let dimension = config.dimension;
        let connection =
            PostgresGraph::connect(config, tenant.clone(), Some(scope.clone()), guard, timeout)
                .await?;
        Ok(Self {
            connection,
            graph,
            tenant,
            scope,
            dimension,
        })
    }
    fn table(&self) -> String {
        format!("\"{}\".\"Memory\"", self.graph)
    }
    /// Create AGE catalog objects and vector columns atomically. Administrative
    /// extension/DDL privileges are required; failures are never swallowed.
    pub async fn initialize(&self) -> Result<(), String> {
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("polardb-initialize:{}", self.graph))
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
        for extension in [
            "CREATE EXTENSION IF NOT EXISTS polar_age",
            "CREATE EXTENSION IF NOT EXISTS vector",
        ] {
            sqlx::query(extension)
                .execute(&mut *tx)
                .await
                .map_err(failure)?;
        }
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM ag_catalog.ag_graph WHERE name=$1::name)",
        )
        .bind(&self.graph)
        .fetch_one(&mut *tx)
        .await
        .map_err(failure)?;
        if !exists {
            sqlx::query("SELECT ag_catalog.create_graph($1::name)")
                .bind(&self.graph)
                .execute(&mut *tx)
                .await
                .map_err(failure)?;
        }
        for label in std::iter::once("Memory").chain(EDGE_TYPES) {
            let kind = if label == "Memory" { "v" } else { "e" };
            let existing:Option<String>=sqlx::query_scalar("SELECT l.kind::text FROM ag_catalog.ag_label l JOIN ag_catalog.ag_graph g ON l.graph=g.graphid WHERE g.name=$1::name AND l.name=$2::name").bind(&self.graph).bind(label).fetch_optional(&mut *tx).await.map_err(failure)?;
            if existing.as_deref().is_some_and(|actual| actual != kind) {
                return Err("PolarDB existing label has incompatible kind".into());
            }
            if existing.is_none() {
                let sql = if kind == "v" {
                    "SELECT ag_catalog.create_vlabel($1::name,$2::name)"
                } else {
                    "SELECT ag_catalog.create_elabel($1::name,$2::name)"
                };
                sqlx::query(sql)
                    .bind(&self.graph)
                    .bind(label)
                    .execute(&mut *tx)
                    .await
                    .map_err(failure)?;
            }
        }
        for dimension in [768, 1024, 3072] {
            let column = vector_column(dimension)?;
            let sql = format!(
                "ALTER TABLE {} ADD COLUMN IF NOT EXISTS {column} vector({dimension})",
                self.table()
            );
            sqlx::query(&sql).execute(&mut *tx).await.map_err(failure)?;
            // IF NOT EXISTS alone can silently accept an old JSONB column or
            // a vector with a different dimension. Reject either explicitly.
            let sql = "SELECT format_type(a.atttypid,a.atttypmod) FROM pg_attribute a WHERE a.attrelid=$1::text::regclass AND a.attname=$2 AND NOT a.attisdropped";
            let actual: String = sqlx::query_scalar(sql)
                .bind(self.table())
                .bind(column)
                .fetch_one(&mut *tx)
                .await
                .map_err(failure)?;
            if actual != format!("vector({dimension})")
                && actual != format!("public.vector({dimension})")
            {
                return Err("PolarDB existing vector column has incompatible type".into());
            }
        }
        tx.commit().await.map_err(failure)
    }
    fn journal_table(&self) -> String {
        format!("\"{}\".\"_poem_organization_plans\"", self.graph)
    }
    /// Explicit administrative operation; do not create indexes during reads.
    pub async fn create_indexes(&self) -> Result<Value, String> {
        let column = vector_column(self.dimension)?;
        // pgvector's vector IVFFlat operator class supports at most 2000 dims.
        // Never silently report success for an unindexable 3072-dim vector.
        if self.dimension > 2000 {
            return Err("PolarDB vector IVFFlat index supports at most 2000 dimensions; 3072-dimensional search remains available without this index".into());
        }
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("polardb-initialize:{}", self.graph))
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
        let sql = format!(
            "CREATE INDEX IF NOT EXISTS _poem_memory_properties ON {} USING gin (properties)",
            self.table()
        );
        sqlx::query(&sql).execute(&mut *tx).await.map_err(failure)?;
        let index = format!("_poem_memory_vector_{}", self.dimension);
        let sql = format!(
            "CREATE INDEX IF NOT EXISTS {index} ON {} USING ivfflat ({column} vector_cosine_ops)",
            self.table()
        );
        sqlx::query(&sql).execute(&mut *tx).await.map_err(failure)?;
        for (name, method, field, opclass) in [
            ("_poem_memory_properties", "gin", "properties", None),
            (index.as_str(), "ivfflat", column, Some("vector_cosine_ops")),
        ] {
            let valid: Option<bool> = sqlx::query_scalar("SELECT i.indrelid=to_regclass($1) AND am.amname=$3 AND i.indisvalid AND i.indnkeyatts=1 AND i.indnatts=1 AND i.indpred IS NULL AND i.indexprs IS NULL AND a.attname=$4 AND ($5::text IS NULL OR oc.opcname=$5) FROM pg_catalog.pg_index i JOIN pg_catalog.pg_class c ON c.oid=i.indexrelid JOIN pg_catalog.pg_am am ON am.oid=c.relam JOIN pg_catalog.pg_attribute a ON a.attrelid=i.indrelid AND a.attnum=i.indkey[0] JOIN pg_catalog.pg_opclass oc ON oc.oid=i.indclass[0] WHERE i.indexrelid=to_regclass($2)")
                .bind(self.table()).bind(format!("\"{}\".\"{name}\"", self.graph)).bind(method).bind(field).bind(opclass)
                .fetch_optional(&mut *tx).await.map_err(failure)?;
            if valid != Some(true) {
                return Err(format!(
                    "PolarDB existing index {name} has an incompatible definition"
                ));
            }
        }
        tx.commit().await.map_err(failure)?;
        Ok(
            json!({"properties_index":"_poem_memory_properties","vector_index":index,"dimensions":self.dimension}),
        )
    }
    fn cancellation_table(&self) -> String {
        format!("\"{}\".\"_poem_organization_cancellations\"", self.graph)
    }
    /// Explicit schema migration. Stored generation backfills old rows and
    /// maintains the vector for every writer, including AGE/Cypher writers.
    pub async fn create_fulltext_index(&self, column: &str, config: &str) -> Result<Value, String> {
        fulltext_input(&[], column, config)?;
        // Never adopt a core column, even if its current type happens to match.
        if !column.starts_with("properties_tsvector_") {
            return Err(
                "PolarDB managed fulltext column must start with properties_tsvector_".into(),
            );
        }
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("polardb-initialize:{}", self.graph))
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
        let config_oid: Option<i64> = sqlx::query_scalar("SELECT to_regconfig($1)::oid::bigint")
            .bind(config)
            .fetch_one(&mut *tx)
            .await
            .map_err(failure)?;
        let config_oid = config_oid.ok_or("PolarDB fulltext configuration does not exist")?;
        let expression = format!(
            "to_tsvector({config_oid}::oid::regconfig, COALESCE(properties::text::jsonb->>'memory',''))"
        );
        // Ask PostgreSQL to normalize the expression, rather than accepting a
        // same-type legacy column with different language or source content.
        let probe = format!("_poem_fts_{}", uuid::Uuid::new_v4().simple());
        let sql = format!(
            "CREATE TEMP TABLE {probe} (properties ag_catalog.agtype, \"{column}\" tsvector GENERATED ALWAYS AS ({expression}) STORED) ON COMMIT DROP"
        );
        sqlx::query(&sql).execute(&mut *tx).await.map_err(failure)?;
        let catalog = "SELECT format_type(a.atttypid,a.atttypmod) AS kind,a.attgenerated::text AS generated,pg_get_expr(d.adbin,d.adrelid) AS expression FROM pg_attribute a LEFT JOIN pg_attrdef d ON d.adrelid=a.attrelid AND d.adnum=a.attnum WHERE a.attrelid=to_regclass($1) AND a.attname=$2 AND NOT a.attisdropped";
        let expected = sqlx::query(catalog)
            .bind(format!("pg_temp.{probe}"))
            .bind(column)
            .fetch_one(&mut *tx)
            .await
            .map_err(failure)?;
        let expected: String = expected.try_get("expression").map_err(failure)?;
        let sql = format!(
            "ALTER TABLE {} ADD COLUMN IF NOT EXISTS \"{column}\" tsvector GENERATED ALWAYS AS ({expression}) STORED",
            self.table()
        );
        sqlx::query(&sql).execute(&mut *tx).await.map_err(failure)?;
        let actual = sqlx::query(catalog)
            .bind(self.table())
            .bind(column)
            .fetch_one(&mut *tx)
            .await
            .map_err(failure)?;
        let kind: String = actual.try_get("kind").map_err(failure)?;
        let generated: String = actual.try_get("generated").map_err(failure)?;
        let actual_expression: Option<String> = actual.try_get("expression").map_err(failure)?;
        if kind != "tsvector"
            || generated != "s"
            || actual_expression.as_deref() != Some(expected.as_str())
        {
            return Err("PolarDB existing fulltext column has incompatible type, generation or configuration; migrate it explicitly".into());
        }
        // Replacing the longer required prefix keeps the index under 63 bytes
        // without truncation collisions between language/column names.
        let index = format!("_poem_fts_{}", &column["properties_tsvector_".len()..]);
        let sql = format!(
            "CREATE INDEX IF NOT EXISTS \"{index}\" ON {} USING gin (\"{column}\")",
            self.table()
        );
        sqlx::query(&sql).execute(&mut *tx).await.map_err(failure)?;
        let valid: Option<bool> = sqlx::query_scalar("SELECT i.indrelid=to_regclass($1) AND am.amname='gin' AND i.indisvalid AND i.indnkeyatts=1 AND i.indnatts=1 AND i.indpred IS NULL AND i.indexprs IS NULL AND a.attname=$3 AND oc.opcname='tsvector_ops' FROM pg_catalog.pg_index i JOIN pg_catalog.pg_class c ON c.oid=i.indexrelid JOIN pg_catalog.pg_am am ON am.oid=c.relam JOIN pg_catalog.pg_attribute a ON a.attrelid=i.indrelid AND a.attnum=i.indkey[0] JOIN pg_catalog.pg_opclass oc ON oc.oid=i.indclass[0] WHERE i.indexrelid=to_regclass($2)")
            .bind(self.table()).bind(format!("\"{}\".\"{index}\"", self.graph)).bind(column)
            .fetch_optional(&mut *tx).await.map_err(failure)?;
        if valid != Some(true) {
            return Err("PolarDB existing fulltext index has incompatible definition".into());
        }
        tx.commit().await.map_err(failure)?;
        Ok(json!({"column":column,"index":index,"tsquery_config":config,"generation":"stored"}))
    }
    fn outbox_table(&self) -> String {
        format!("\"{}\".\"_poem_organization_outbox\"", self.graph)
    }
    fn optimization_table(&self) -> String {
        format!("\"{}\".\"_poem_optimization_runs\"", self.graph)
    }
    async fn check_organization_cancellation(
        &self,
        connection: &mut sqlx::PgConnection,
        task: &str,
        source: &str,
    ) -> Result<(), String> {
        organization_identity(task, source)?;
        let sql = format!(
            "SELECT source_id FROM {} WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND task_id=$4",
            self.cancellation_table()
        );
        let cancelled: Option<String> = sqlx::query_scalar(&sql)
            .bind(&self.tenant)
            .bind(&self.scope.user_id)
            .bind(&self.scope.mem_cube_id)
            .bind(task)
            .fetch_optional(connection)
            .await
            .map_err(failure)?;
        if let Some(anchor) = cancelled {
            if anchor != source {
                return Err("PolarDB organization task source mismatch".into());
            }
            return Err("PolarDB organization task cancelled".into());
        }
        Ok(())
    }
    pub async fn initialize_organization_journal(&self) -> Result<(), String> {
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("polardb-initialize:{}", self.graph))
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
        let sql = format!(
            "CREATE TABLE IF NOT EXISTS {} (user_name TEXT NOT NULL,user_id TEXT NOT NULL,cube_id TEXT NOT NULL,task_id TEXT NOT NULL,source_id TEXT NOT NULL,plan JSONB NOT NULL,result JSONB,PRIMARY KEY(user_name,user_id,cube_id,task_id))",
            self.journal_table()
        );
        sqlx::query(&sql).execute(&mut *tx).await.map_err(failure)?;
        let sql = format!(
            "CREATE TABLE IF NOT EXISTS {} (user_name TEXT NOT NULL,user_id TEXT NOT NULL,cube_id TEXT NOT NULL,task_id TEXT NOT NULL,source_id TEXT NOT NULL,PRIMARY KEY(user_name,user_id,cube_id,task_id))",
            self.cancellation_table()
        );
        sqlx::query(&sql).execute(&mut *tx).await.map_err(failure)?;
        let sql = format!(
            "ALTER TABLE {} ADD COLUMN IF NOT EXISTS optimization_task TEXT, ADD COLUMN IF NOT EXISTS optimization_group BIGINT",
            self.journal_table()
        );
        sqlx::query(&sql).execute(&mut *tx).await.map_err(failure)?;
        let sql = format!(
            "CREATE TABLE IF NOT EXISTS {} (user_name TEXT NOT NULL,user_id TEXT NOT NULL,cube_id TEXT NOT NULL,task_id TEXT NOT NULL,payload JSONB NOT NULL,published BOOLEAN NOT NULL DEFAULT FALSE,PRIMARY KEY(user_name,user_id,cube_id,task_id))",
            self.outbox_table()
        );
        sqlx::query(&sql).execute(&mut *tx).await.map_err(failure)?;
        let sql = format!(
            "CREATE TABLE IF NOT EXISTS {} (user_name TEXT NOT NULL,user_id TEXT NOT NULL,cube_id TEXT NOT NULL,task_id TEXT NOT NULL,memory_type TEXT NOT NULL,manifest JSONB NOT NULL,status TEXT NOT NULL CHECK(status IN ('queued','running','completed','cancelled')),receipt JSONB,PRIMARY KEY(user_name,user_id,cube_id,task_id))",
            self.optimization_table()
        );
        sqlx::query(&sql).execute(&mut *tx).await.map_err(failure)?;
        let sql = format!(
            "ALTER TABLE {} DROP CONSTRAINT IF EXISTS _poem_optimization_runs_status_check, ADD CONSTRAINT _poem_optimization_runs_status_check CHECK(status IN ('queued','running','completed','cancelled'))",
            self.optimization_table()
        );
        sqlx::query(&sql).execute(&mut *tx).await.map_err(failure)?;
        let sql = format!(
            "CREATE UNIQUE INDEX IF NOT EXISTS _poem_optimization_active ON {} (user_name,user_id,cube_id,memory_type) WHERE status='running'",
            self.optimization_table()
        );
        sqlx::query(&sql).execute(&mut *tx).await.map_err(failure)?;
        tx.commit().await.map_err(failure)
    }
    pub async fn optimization_record(&self, task: &str) -> Result<Option<Value>, String> {
        organization_identity(task, task)?;
        let exists: Option<String> = sqlx::query_scalar("SELECT to_regclass($1)::text")
            .bind(self.optimization_table())
            .fetch_one(&self.connection.pool)
            .await
            .map_err(failure)?;
        if exists.is_none() {
            return Ok(None);
        }
        let sql = format!(
            "SELECT jsonb_build_object('memory_type',memory_type,'manifest',manifest,'status',status,'receipt',receipt) AS value FROM {} WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND task_id=$4",
            self.optimization_table()
        );
        sqlx::query_scalar(&sql)
            .bind(&self.tenant)
            .bind(&self.scope.user_id)
            .bind(&self.scope.mem_cube_id)
            .bind(task)
            .fetch_optional(&self.connection.pool)
            .await
            .map_err(failure)
    }
    /// Register before publishing to any external queue. Clear can then fence
    /// even deliveries which have not yet selected candidate snapshots.
    pub async fn register_optimization_task(
        &self,
        task: &str,
        kind: &str,
    ) -> Result<Value, String> {
        organization_identity(task, kind)?;
        if !matches!(kind, "LongTermMemory" | "UserMemory") {
            return Err("invalid PolarDB optimization memory type".into());
        }
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        self.lock_scope(&mut tx).await?;
        let status = self
            .register_optimization_task_in(&mut tx, task, kind)
            .await?;
        tx.commit().await.map_err(failure)?;
        Ok(json!({"status":status,"task_id":task,"memory_type":kind}))
    }
    /// Caller holds the scope lock. Reuse the caller transaction so a failed
    /// outbox insert cannot leave a newly registered but undeliverable task.
    async fn register_optimization_task_in(
        &self,
        tx: &mut sqlx::PgConnection,
        task: &str,
        kind: &str,
    ) -> Result<String, String> {
        let sql = format!(
            "INSERT INTO {} (user_name,user_id,cube_id,task_id,memory_type,manifest,status) VALUES ($1,$2,$3,$4,$5,$6,'queued') ON CONFLICT(user_name,user_id,cube_id,task_id) DO NOTHING",
            self.optimization_table()
        );
        sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(&self.scope.user_id)
            .bind(&self.scope.mem_cube_id)
            .bind(task)
            .bind(kind)
            .bind(json!({"sources":[],"groups":[]}))
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
        let sql = format!(
            "SELECT memory_type,status FROM {} WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND task_id=$4",
            self.optimization_table()
        );
        let row = sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(&self.scope.user_id)
            .bind(&self.scope.mem_cube_id)
            .bind(task)
            .fetch_one(&mut *tx)
            .await
            .map_err(failure)?;
        if row.get::<String, _>("memory_type") != kind {
            return Err("PolarDB optimization task memory type changed".into());
        }
        let status: String = row.get("status");
        Ok(status)
    }
    /// Persist the winning partition before model calls. An empty partition is
    /// a durable completed no-op, including when no candidate nodes exist.
    pub async fn reserve_optimization(
        &self,
        task: &str,
        kind: &str,
        plan: &Value,
    ) -> Result<Value, String> {
        organization_identity(task, kind)?;
        optimization_manifest(plan, kind, self.dimension, &self.scope())?;
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        self.lock_scope(&mut tx).await?;
        let sql = format!(
            "SELECT memory_type,manifest,status,receipt FROM {} WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND task_id=$4 FOR UPDATE",
            self.optimization_table()
        );
        if let Some(row) = sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(&self.scope.user_id)
            .bind(&self.scope.mem_cube_id)
            .bind(task)
            .fetch_optional(&mut *tx)
            .await
            .map_err(failure)?
        {
            if row.get::<String, _>("memory_type") != kind {
                return Err("PolarDB optimizer task memory type changed".into());
            }
            if row.get::<String, _>("status") == "cancelled" {
                return Err("PolarDB optimizer task cancelled".into());
            }
            if row.get::<String, _>("status") != "queued" {
                let result = json!({"memory_type":kind,"manifest":row.get::<Value,_>("manifest"),"status":row.get::<String,_>("status"),"receipt":row.get::<Option<Value>,_>("receipt")});
                tx.commit().await.map_err(failure)?;
                return Ok(result);
            }
        }
        let sql = format!(
            "SELECT EXISTS(SELECT 1 FROM {} WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND memory_type=$4 AND status='running')",
            self.optimization_table()
        );
        let busy: bool = sqlx::query_scalar(&sql)
            .bind(&self.tenant)
            .bind(&self.scope.user_id)
            .bind(&self.scope.mem_cube_id)
            .bind(kind)
            .fetch_one(&mut *tx)
            .await
            .map_err(failure)?;
        if busy {
            return Err("another unfinished PolarDB optimization owns this memory type".into());
        }
        for source in plan["sources"].as_array().unwrap() {
            let sql = format!(
                "SELECT {} FROM (SELECT id,properties::text::jsonb AS p,{} FROM {} WHERE properties::text::jsonb @> $1::jsonb AND properties::text::jsonb->>'id'=$2 FOR UPDATE) n WHERE COALESCE(p->>'delete_time','')='' AND NOT EXISTS(SELECT 1 FROM \"{}\".\"PARENT\" e JOIN {} other ON (e.start_id=n.id AND e.end_id=other.id) OR (e.end_id=n.id AND e.start_id=other.id) WHERE other.properties::text::jsonb @> $1::jsonb AND COALESCE(other.properties::text::jsonb->>'delete_time','')='')",
                self.projection(),
                vector_column(self.dimension)?,
                self.table(),
                self.graph,
                self.table()
            );
            let current: Option<Value> = sqlx::query_scalar(&sql)
                .bind(self.scope())
                .bind(source["id"].as_str().unwrap())
                .fetch_optional(&mut *tx)
                .await
                .map_err(failure)?;
            if current.as_ref() != Some(source) {
                return Err(
                    "PolarDB optimization candidate changed or gained a parent relation".into(),
                );
            }
        }
        let empty = plan["groups"].as_array().unwrap().is_empty();
        let status = if empty { "completed" } else { "running" };
        let receipt=empty.then(||json!({"task_id":task,"memory_type":kind,"candidates":plan["sources"].as_array().unwrap().len(),"parents":0,"clusters":0,"linked_edges":0}));
        let sql = format!(
            "INSERT INTO {} AS existing (user_name,user_id,cube_id,task_id,memory_type,manifest,status,receipt) VALUES ($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT(user_name,user_id,cube_id,task_id) DO UPDATE SET manifest=excluded.manifest,status=excluded.status,receipt=excluded.receipt WHERE existing.status='queued' AND existing.memory_type=excluded.memory_type",
            self.optimization_table()
        );
        sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(&self.scope.user_id)
            .bind(&self.scope.mem_cube_id)
            .bind(task)
            .bind(kind)
            .bind(plan)
            .bind(status)
            .bind(&receipt)
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
        tx.commit().await.map_err(failure)?;
        Ok(json!({"memory_type":kind,"manifest":plan,"status":status,"receipt":receipt}))
    }
    pub async fn cancel_optimization(&self, task: &str, kind: &str) -> Result<Value, String> {
        organization_identity(task, kind)?;
        if !matches!(kind, "LongTermMemory" | "UserMemory") {
            return Err("invalid PolarDB optimization memory type".into());
        }
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        self.lock_scope(&mut tx).await?;
        let sql = format!(
            "SELECT memory_type,status,receipt FROM {} WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND task_id=$4 FOR UPDATE",
            self.optimization_table()
        );
        if let Some(row) = sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(&self.scope.user_id)
            .bind(&self.scope.mem_cube_id)
            .bind(task)
            .fetch_optional(&mut *tx)
            .await
            .map_err(failure)?
        {
            if row.get::<String, _>("memory_type") != kind {
                return Err("PolarDB optimization cancellation memory type mismatch".into());
            }
            if row.get::<String, _>("status") == "completed" {
                let result =
                    json!({"cancelled":false,"receipt":row.get::<Option<Value>,_>("receipt")});
                tx.commit().await.map_err(failure)?;
                return Ok(result);
            }
        }
        let sql = format!(
            "INSERT INTO {} AS existing (user_name,user_id,cube_id,task_id,memory_type,manifest,status) VALUES ($1,$2,$3,$4,$5,$6,'cancelled') ON CONFLICT(user_name,user_id,cube_id,task_id) DO UPDATE SET status='cancelled'",
            self.optimization_table()
        );
        sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(&self.scope.user_id)
            .bind(&self.scope.mem_cube_id)
            .bind(task)
            .bind(kind)
            .bind(json!({"sources":[],"groups":[]}))
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
        tx.commit().await.map_err(failure)?;
        Ok(json!({"cancelled":true,"task_id":task,"memory_type":kind}))
    }
    pub async fn pending_organization_tasks(&self, limit: usize) -> Result<Vec<Value>, String> {
        if !(1..=1000).contains(&limit) {
            return Err("invalid PolarDB outbox limit".into());
        }
        let exists: Option<String> = sqlx::query_scalar("SELECT to_regclass($1)::text")
            .bind(self.outbox_table())
            .fetch_one(&self.connection.pool)
            .await
            .map_err(failure)?;
        if exists.is_none() {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT payload FROM {} WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND NOT published ORDER BY task_id LIMIT $4",
            self.outbox_table()
        );
        let rows = sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(&self.scope.user_id)
            .bind(&self.scope.mem_cube_id)
            .bind(limit as i64)
            .fetch_all(&self.connection.pool)
            .await
            .map_err(failure)?;
        rows.into_iter()
            .map(|r| r.try_get("payload").map_err(failure))
            .collect()
    }
    pub async fn organization_cancelled(&self, task: &str, source: &str) -> Result<bool, String> {
        organization_identity(task, source)?;
        let exists: Option<String> = sqlx::query_scalar("SELECT to_regclass($1)::text")
            .bind(self.cancellation_table())
            .fetch_one(&self.connection.pool)
            .await
            .map_err(failure)?;
        if exists.is_none() {
            return Ok(false);
        }
        let sql = format!(
            "SELECT source_id FROM {} WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND task_id=$4",
            self.cancellation_table()
        );
        let found: Option<String> = sqlx::query_scalar(&sql)
            .bind(&self.tenant)
            .bind(&self.scope.user_id)
            .bind(&self.scope.mem_cube_id)
            .bind(task)
            .fetch_optional(&self.connection.pool)
            .await
            .map_err(failure)?;
        if found.as_deref().is_some_and(|value| value != source) {
            return Err("PolarDB cancellation source mismatch".into());
        }
        Ok(found.is_some())
    }
    /// Compare the complete payload before acknowledging publication. A stale
    /// publisher cannot acknowledge a different task sharing an ID.
    pub async fn acknowledge_organization_task(&self, payload: &Value) -> Result<(), String> {
        validate_organization_tasks(
            std::slice::from_ref(payload),
            &self.scope.user_id,
            &self.scope.mem_cube_id,
        )?;
        let sql = format!(
            "UPDATE {} SET published=TRUE WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND task_id=$4 AND payload=$5",
            self.outbox_table()
        );
        let count = sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(&self.scope.user_id)
            .bind(&self.scope.mem_cube_id)
            .bind(payload["item_id"].as_str().unwrap())
            .bind(payload)
            .execute(&self.connection.pool)
            .await
            .map_err(failure)?
            .rows_affected();
        if count != 1 {
            return Err("PolarDB outbox task missing or payload changed".into());
        }
        Ok(())
    }
    pub async fn add_nodes_with_outbox(
        &self,
        nodes: &[Value],
        tasks: &[Value],
        retention: Option<(&str, usize)>,
    ) -> Result<Value, String> {
        self.import_graph_inner(
            &json!({"nodes":nodes,"edges":[]}),
            retention,
            None,
            None,
            tasks,
        )
        .await
    }
    /// Cancellation before reservation is durable too. Completed tasks retain
    /// their receipt; cancellation cannot retroactively undo committed output.
    pub async fn cancel_organization(&self, task: &str, source: &str) -> Result<Value, String> {
        organization_identity(task, source)?;
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        self.lock_scope(&mut tx).await?;
        let sql = format!(
            "SELECT source_id,result FROM {} WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND task_id=$4 FOR UPDATE",
            self.journal_table()
        );
        let row = sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(&self.scope.user_id)
            .bind(&self.scope.mem_cube_id)
            .bind(task)
            .fetch_optional(&mut *tx)
            .await
            .map_err(failure)?;
        if let Some(row) = row {
            if row.get::<String, _>("source_id") != source {
                return Err("PolarDB organization task source mismatch".into());
            }
            if let Some(receipt) = row.try_get::<Option<Value>, _>("result").map_err(failure)? {
                tx.commit().await.map_err(failure)?;
                return Ok(json!({"cancelled":false,"result":receipt}));
            }
        }
        let sql = format!(
            "INSERT INTO {} (user_name,user_id,cube_id,task_id,source_id) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING",
            self.cancellation_table()
        );
        sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(&self.scope.user_id)
            .bind(&self.scope.mem_cube_id)
            .bind(task)
            .bind(source)
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
        let sql = format!(
            "SELECT source_id FROM {} WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND task_id=$4",
            self.cancellation_table()
        );
        let anchor: String = sqlx::query_scalar(&sql)
            .bind(&self.tenant)
            .bind(&self.scope.user_id)
            .bind(&self.scope.mem_cube_id)
            .bind(task)
            .fetch_one(&mut *tx)
            .await
            .map_err(failure)?;
        if anchor != source {
            return Err("PolarDB organization task source mismatch".into());
        }
        tx.commit().await.map_err(failure)?;
        Ok(json!({"task_id":task,"source_id":source,"cancelled":true}))
    }
    pub async fn organization_plan(
        &self,
        task: &str,
        source: &str,
    ) -> Result<Option<Value>, String> {
        let mut connection = self.connection.pool.acquire().await.map_err(failure)?;
        self.check_organization_cancellation(&mut connection, task, source)
            .await?;
        let sql = format!(
            "SELECT source_id,plan,result FROM {} WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND task_id=$4",
            self.journal_table()
        );
        let row = sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(&self.scope.user_id)
            .bind(&self.scope.mem_cube_id)
            .bind(task)
            .fetch_optional(&mut *connection)
            .await
            .map_err(failure)?;
        row.map(|row| {
            if row.get::<String,_>("source_id")!=source {return Err("PolarDB organization task source mismatch".into());}
            Ok(json!({"plan":row.get::<Value,_>("plan"),"result":row.get::<Option<Value>,_>("result")}))
        }).transpose()
    }
    pub async fn reserve_organization_plan(
        &self,
        task: &str,
        source: &str,
        plan: &Value,
    ) -> Result<Value, String> {
        self.reserve_plan_inner(task, source, plan, None).await
    }
    pub async fn reserve_optimization_group(
        &self,
        root: &str,
        index: usize,
        plan: &Value,
    ) -> Result<Value, String> {
        let task = format!("{root}:cluster:{index}");
        let source = plan["sources"]
            .as_array()
            .and_then(|v| v.first())
            .and_then(|v| v["id"].as_str())
            .ok_or("optimizer group anchor missing")?;
        self.reserve_plan_inner(&task, source, plan, Some((root, index)))
            .await
    }
    async fn check_optimization_group(
        &self,
        connection: &mut sqlx::PgConnection,
        root: &str,
        index: usize,
        plan: &Value,
    ) -> Result<(), String> {
        let sql = format!(
            "SELECT manifest,status FROM {} WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND task_id=$4 FOR UPDATE",
            self.optimization_table()
        );
        let row = sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(&self.scope.user_id)
            .bind(&self.scope.mem_cube_id)
            .bind(root)
            .fetch_optional(&mut *connection)
            .await
            .map_err(failure)?
            .ok_or("PolarDB optimizer task missing")?;
        if row.get::<String, _>("status") != "running" {
            return Err("PolarDB optimizer is no longer running".into());
        }
        validate_optimization_group(&row.get::<Value, _>("manifest"), index, plan)
    }
    async fn reserve_plan_inner(
        &self,
        task: &str,
        source: &str,
        plan: &Value,
        optimization: Option<(&str, usize)>,
    ) -> Result<Value, String> {
        organization_identity(task, source)?;
        let sources = plan["sources"]
            .as_array()
            .ok_or("organization sources missing")?;
        let nodes = plan["nodes"]
            .as_array()
            .ok_or("organization nodes missing")?;
        let edges = plan["edges"]
            .as_array()
            .ok_or("organization edges missing")?;
        if !sources
            .iter()
            .any(|node| node["id"].as_str() == Some(source))
        {
            return Err("organization anchor not in sources".into());
        }
        snapshot(
            &json!({"nodes":sources.iter().chain(nodes).cloned().collect::<Vec<_>>(),"edges":edges}),
            self.dimension,
            &self.scope(),
        )?;
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        self.lock_scope(&mut tx).await?;
        if let Some((root, index)) = optimization {
            self.check_optimization_group(&mut tx, root, index, plan)
                .await?;
        }
        self.check_organization_cancellation(&mut tx, task, source)
            .await?;
        let sql = format!(
            "INSERT INTO {} (user_name,user_id,cube_id,task_id,source_id,plan,optimization_task,optimization_group) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT DO NOTHING",
            self.journal_table()
        );
        sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(&self.scope.user_id)
            .bind(&self.scope.mem_cube_id)
            .bind(task)
            .bind(source)
            .bind(plan)
            .bind(optimization.map(|v| v.0))
            .bind(
                optimization
                    .map(|v| i64::try_from(v.1))
                    .transpose()
                    .map_err(|_| "invalid optimizer group index")?,
            )
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
        let sql = format!(
            "SELECT source_id,plan,optimization_task,optimization_group FROM {} WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND task_id=$4 FOR UPDATE",
            self.journal_table()
        );
        let row = sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(&self.scope.user_id)
            .bind(&self.scope.mem_cube_id)
            .bind(task)
            .fetch_one(&mut *tx)
            .await
            .map_err(failure)?;
        if row.get::<String, _>("source_id") != source {
            return Err("PolarDB organization task source mismatch".into());
        }
        if row.get::<Option<String>, _>("optimization_task").as_deref() != optimization.map(|v| v.0)
            || row.get::<Option<i64>, _>("optimization_group") != optimization.map(|v| v.1 as i64)
        {
            return Err("PolarDB organization/optimization task binding conflict".into());
        }
        let plan: Value = row.try_get("plan").map_err(failure)?;
        tx.commit().await.map_err(failure)?;
        Ok(plan)
    }
    pub async fn apply_organization_plan(&self, task: &str, source: &str) -> Result<Value, String> {
        let saved = self
            .organization_plan(task, source)
            .await?
            .ok_or("PolarDB organization plan missing")?;
        if !saved["result"].is_null() {
            return Ok(saved["result"].clone());
        }
        let plan = &saved["plan"];
        let sources = plan["sources"]
            .as_array()
            .ok_or("organization sources missing")?;
        let nodes = plan["nodes"]
            .as_array()
            .ok_or("organization nodes missing")?;
        let all = sources.iter().chain(nodes).cloned().collect::<Vec<_>>();
        self.import_graph_inner(
            &json!({"nodes":all,"edges":plan["edges"]}),
            None,
            Some(sources),
            Some((task, source, plan)),
            &[],
        )
        .await
    }
    pub async fn apply_optimization_group(
        &self,
        root: &str,
        index: usize,
    ) -> Result<Value, String> {
        let task = format!("{root}:cluster:{index}");
        organization_identity(&task, root)?;
        let sql = format!(
            "SELECT source_id FROM {} WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND task_id=$4 AND optimization_task=$5 AND optimization_group=$6",
            self.journal_table()
        );
        let source: String = sqlx::query_scalar(&sql)
            .bind(&self.tenant)
            .bind(&self.scope.user_id)
            .bind(&self.scope.mem_cube_id)
            .bind(&task)
            .bind(root)
            .bind(i64::try_from(index).map_err(|_| "invalid optimizer group index")?)
            .fetch_optional(&self.connection.pool)
            .await
            .map_err(failure)?
            .ok_or("PolarDB optimization group plan missing")?;
        self.apply_organization_plan(&task, &source).await
    }
    pub async fn complete_optimization(&self, task: &str) -> Result<Value, String> {
        organization_identity(task, task)?;
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        self.lock_scope(&mut tx).await?;
        let sql = format!(
            "SELECT memory_type,manifest,status,receipt FROM {} WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND task_id=$4 FOR UPDATE",
            self.optimization_table()
        );
        let row = sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(&self.scope.user_id)
            .bind(&self.scope.mem_cube_id)
            .bind(task)
            .fetch_optional(&mut *tx)
            .await
            .map_err(failure)?
            .ok_or("PolarDB optimization task missing")?;
        let status: String = row.get("status");
        if status == "cancelled" {
            return Err("PolarDB optimization cancelled".into());
        }
        if status == "completed" {
            let receipt: Value = row
                .get::<Option<Value>, _>("receipt")
                .ok_or("completed optimizer receipt missing")?;
            tx.commit().await.map_err(failure)?;
            return Ok(receipt);
        }
        let manifest: Value = row.get("manifest");
        let groups = manifest["groups"]
            .as_array()
            .ok_or("invalid optimization manifest groups")?;
        let mut parents = 0u64;
        let mut edges = 0u64;
        for index in 0..groups.len() {
            let child = format!("{task}:cluster:{index}");
            let sql = format!(
                "SELECT plan,result FROM {} WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND task_id=$4 AND optimization_task=$5 AND optimization_group=$6 FOR UPDATE",
                self.journal_table()
            );
            let group = sqlx::query(&sql)
                .bind(&self.tenant)
                .bind(&self.scope.user_id)
                .bind(&self.scope.mem_cube_id)
                .bind(&child)
                .bind(task)
                .bind(index as i64)
                .fetch_optional(&mut *tx)
                .await
                .map_err(failure)?
                .ok_or("PolarDB optimizer has unfinished groups")?;
            validate_optimization_group(&manifest, index, &group.get::<Value, _>("plan"))?;
            let receipt: Value = group
                .get::<Option<Value>, _>("result")
                .ok_or("PolarDB optimizer group has no commit receipt")?;
            parents = parents
                .checked_add(
                    receipt["commit"]["nodes"]
                        .as_u64()
                        .ok_or("invalid optimizer group node receipt")?,
                )
                .ok_or("optimizer count overflow")?;
            edges = edges
                .checked_add(
                    receipt["commit"]["edges"]
                        .as_u64()
                        .ok_or("invalid optimizer group edge receipt")?,
                )
                .ok_or("optimizer count overflow")?;
        }
        let receipt = json!({"task_id":task,"memory_type":row.get::<String,_>("memory_type"),"candidates":manifest["sources"].as_array().ok_or("invalid optimization sources")?.len(),"parents":parents,"clusters":groups.len(),"linked_edges":edges});
        let sql = format!(
            "UPDATE {} SET status='completed',receipt=$5 WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND task_id=$4",
            self.optimization_table()
        );
        sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(&self.scope.user_id)
            .bind(&self.scope.mem_cube_id)
            .bind(task)
            .bind(&receipt)
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
        tx.commit().await.map_err(failure)?;
        Ok(receipt)
    }
    fn scope(&self) -> Value {
        json!({"user_name": self.tenant, "user_id": self.scope.user_id, "mem_cube_id": self.scope.mem_cube_id})
    }
    async fn lock_scope(&self, connection: &mut sqlx::PgConnection) -> Result<(), String> {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(json!(["polardb-write", self.graph, self.tenant, self.scope]).to_string())
            .execute(connection)
            .await
            .map_err(failure)?;
        Ok(())
    }
    fn projection(&self) -> String {
        format!(
            "jsonb_build_object('id',p->'id','memory',p->'memory','metadata',(p-'id'-'memory'-'user_name') || jsonb_build_object('embedding',CASE WHEN {v} IS NULL THEN NULL ELSE ({v}::text)::jsonb END)) AS value",
            v = vector_column(self.dimension).expect("validated dimension")
        )
    }
    pub async fn get_nodes(&self, ids: &[String]) -> Result<Vec<Value>, String> {
        if ids.len() > 10000 {
            return Err("PolarDB get node limit exceeded".into());
        }
        let sql = format!(
            "SELECT {} FROM (SELECT properties::text::jsonb AS p,{} FROM {}) n WHERE p @> $1::jsonb AND p->>'id'=ANY($2) ORDER BY array_position($2,p->>'id')",
            self.projection(),
            vector_column(self.dimension)?,
            self.table()
        );
        let rows = sqlx::query(&sql)
            .bind(self.scope())
            .bind(ids)
            .fetch_all(&self.connection.pool)
            .await
            .map_err(failure)?;
        rows.into_iter()
            .map(|r| r.try_get("value").map_err(failure))
            .collect()
    }
    pub async fn get_user_names_by_memory_ids(&self, ids: &[String]) -> Result<Value, String> {
        if ids.len() > 10000 || ids.iter().any(|id| id.len() > 4096 || id.contains('\0')) {
            return Err("invalid PolarDB ownership lookup IDs".into());
        }
        let mut result = serde_json::Map::new();
        for id in ids {
            result.insert(id.clone(), Value::Null);
        }
        if ids.is_empty() {
            return Ok(Value::Object(result));
        }
        let sql = format!(
            "SELECT properties::text::jsonb->>'id' AS id,properties::text::jsonb->>'user_name' AS tenant FROM {} WHERE properties::text::jsonb @> $1::jsonb AND properties::text::jsonb->>'id'=ANY($2::text[])",
            self.table()
        );
        let rows = sqlx::query(&sql)
            .bind(self.scope())
            .bind(ids)
            .fetch_all(&self.connection.pool)
            .await
            .map_err(failure)?;
        for row in rows {
            let id: String = row.try_get("id").map_err(failure)?;
            let tenant: Option<String> = row.try_get("tenant").map_err(failure)?;
            result.insert(
                id,
                tenant
                    .filter(|s| !s.is_empty())
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
        }
        Ok(Value::Object(result))
    }
    pub async fn exist_user_name(&self, tenant: &str) -> Result<Value, String> {
        if tenant != self.tenant {
            return Err("PolarDB tenant existence lookup outside configured scope".into());
        }
        let sql = format!(
            "SELECT EXISTS(SELECT 1 FROM {} WHERE properties::text::jsonb @> $1::jsonb)",
            self.table()
        );
        let exists: bool = sqlx::query_scalar(&sql)
            .bind(self.scope())
            .fetch_one(&self.connection.pool)
            .await
            .map_err(failure)?;
        let mut result = serde_json::Map::new();
        result.insert(tenant.into(), json!(exists));
        Ok(Value::Object(result))
    }
    /// Bound JSON filters are evaluated inside the scoped query, before the
    /// result limit. No caller-controlled field or operator becomes SQL text.
    pub async fn get_by_metadata(
        &self,
        filters: &Value,
        status: Option<&str>,
    ) -> Result<Vec<String>, String> {
        self.get_by_metadata_filtered(filters, status, None).await
    }
    pub async fn get_by_metadata_filtered(
        &self,
        filters: &Value,
        status: Option<&str>,
        filter: Option<&Value>,
    ) -> Result<Vec<String>, String> {
        validate_metadata_filters(filters)?;
        let (condition, parameters) = crate::memos_polardb_filter::compile(filter, 3)?;
        let sql = format!(
            "SELECT p->>'id' AS id FROM (SELECT properties::text::jsonb AS p FROM {}) n \
             WHERE p @> $1::jsonb AND COALESCE(p->>'delete_time','')='' \
             AND ($2::text IS NULL OR p->>'status'=$2) \
             AND NOT EXISTS (SELECT 1 FROM jsonb_array_elements($3::jsonb) f WHERE NOT COALESCE( \
             CASE COALESCE(f->>'op','=') \
             WHEN '=' THEN p->(f->>'field') = f->'value' \
             WHEN 'in' THEN EXISTS (SELECT 1 FROM jsonb_array_elements(f->'value') v WHERE v=p->(f->>'field')) \
             WHEN 'contains' THEN CASE WHEN jsonb_typeof(p->(f->>'field'))='array' THEN p->(f->>'field') @> jsonb_build_array(f->'value') ELSE false END \
             WHEN 'starts_with' THEN jsonb_typeof(p->(f->>'field'))='string' AND starts_with(p->>(f->>'field'),f->>'value') \
             WHEN 'ends_with' THEN jsonb_typeof(p->(f->>'field'))='string' AND right(p->>(f->>'field'),length(f->>'value'))=f->>'value' \
             WHEN 'like' THEN jsonb_typeof(p->(f->>'field'))='string' AND strpos(p->>(f->>'field'),f->>'value')>0 \
             WHEN '>' THEN jsonb_typeof(p->(f->>'field'))=jsonb_typeof(f->'value') AND p->(f->>'field')>f->'value' \
             WHEN '>=' THEN jsonb_typeof(p->(f->>'field'))=jsonb_typeof(f->'value') AND p->(f->>'field')>=f->'value' \
             WHEN '<' THEN jsonb_typeof(p->(f->>'field'))=jsonb_typeof(f->'value') AND p->(f->>'field')<f->'value' \
             WHEN '<=' THEN jsonb_typeof(p->(f->>'field'))=jsonb_typeof(f->'value') AND p->(f->>'field')<=f->'value' \
             ELSE false END,false)) AND ({condition}) ORDER BY p->>'id' LIMIT 10001",
            self.table()
        );
        let mut query = sqlx::query(&sql)
            .bind(self.scope())
            .bind(status)
            .bind(filters);
        for parameter in parameters {
            query = query.bind(parameter);
        }
        let rows = query
            .fetch_all(&self.connection.pool)
            .await
            .map_err(failure)?;
        if rows.len() > 10000 {
            return Err("PolarDB metadata result limit exceeded".into());
        }
        rows.into_iter()
            .map(|row| row.try_get("id").map_err(failure))
            .collect()
    }
    /// SQL LIKE pattern semantics match upstream search_by_keywords_like:
    /// callers supply %/_ themselves; default status is activated.
    pub async fn search_by_keywords_like(
        &self,
        pattern: &str,
        memory_type: Option<&str>,
        status: Option<&str>,
        search_filter: &Value,
        return_fields: &[String],
    ) -> Result<Vec<Value>, String> {
        self.search_by_keywords_like_filtered(
            pattern,
            memory_type,
            status,
            search_filter,
            return_fields,
            None,
        )
        .await
    }
    pub async fn search_by_keywords_like_filtered(
        &self,
        pattern: &str,
        memory_type: Option<&str>,
        status: Option<&str>,
        search_filter: &Value,
        return_fields: &[String],
        filter: Option<&Value>,
    ) -> Result<Vec<Value>, String> {
        if pattern.len() > 65536 || pattern.contains('\0') || return_fields.len() > 100 {
            return Err("invalid PolarDB keyword query".into());
        }
        let exact_filter = search_filter
            .as_object()
            .ok_or("keyword search_filter must be an object")?;
        if exact_filter.len() > 100 {
            return Err("PolarDB keyword filter limit exceeded".into());
        }
        let (condition, parameters) = crate::memos_polardb_filter::compile(filter, 5)?;
        let sql = format!(
            "SELECT p FROM (SELECT properties::text::jsonb AS p FROM {}) n \
             WHERE p @> $1::jsonb AND COALESCE(p->>'delete_time','')='' \
             AND ($2::text IS NULL OR p->>'memory_type'=$2) AND p->>'status'=$3 \
             AND p->>'memory' LIKE $4 \
             AND NOT EXISTS (SELECT 1 FROM jsonb_each($5::jsonb) f WHERE NOT COALESCE(p->f.key=f.value,false)) \
             AND ({condition}) ORDER BY p->>'id' LIMIT 10001",
            self.table()
        );
        let mut query = sqlx::query(&sql)
            .bind(self.scope())
            .bind(memory_type)
            .bind(status.unwrap_or("activated"))
            .bind(pattern)
            .bind(search_filter);
        for parameter in parameters {
            query = query.bind(parameter);
        }
        let rows = query
            .fetch_all(&self.connection.pool)
            .await
            .map_err(failure)?;
        if rows.len() > 10000 {
            return Err("PolarDB keyword result limit exceeded".into());
        }
        rows.into_iter()
            .map(|row| {
                let properties: Value = row.try_get("p").map_err(failure)?;
                Ok(keyword_result(&properties, return_fields))
            })
            .collect()
    }
    pub async fn search_by_fulltext(
        &self,
        options: FulltextOptions<'_>,
    ) -> Result<Vec<Value>, String> {
        let text = fulltext_input(
            options.words,
            options.tsvector_field,
            options.tsquery_config,
        )?;
        if options.top_k.is_some_and(|k| !(1..=10000).contains(&k))
            || options.threshold.is_some_and(|v| !v.is_finite())
            || options.return_fields.len() > 100
            || !options
                .search_filter
                .as_object()
                .is_some_and(|v| v.len() <= 100)
        {
            return Err("invalid PolarDB fulltext options".into());
        }
        let (condition, parameters) = crate::memos_polardb_filter::compile(options.filter, 6)?;
        let limit = options.top_k.unwrap_or(10001);
        let order = if options.top_k.is_some() {
            "rank DESC,p->>'id'"
        } else {
            "p->>'id'"
        };
        let sql = format!(
            "WITH q AS (SELECT to_tsquery($6::regconfig,$4) AS fq) \
             SELECT p,ts_rank(v,q.fq)::float8 AS rank FROM \
             (SELECT properties::text::jsonb AS p,\"{}\" AS v FROM {}) n CROSS JOIN q \
             WHERE p @> $1::jsonb AND COALESCE(p->>'delete_time','')='' \
             AND ($2::text IS NULL OR p->>'memory_type'=$2) AND p->>'status'=$3 \
             AND v @@ q.fq AND NOT EXISTS (SELECT 1 FROM jsonb_each($5::jsonb) f WHERE NOT COALESCE(p->f.key=f.value,false)) \
             AND ({condition}) ORDER BY {order} LIMIT {limit}",
            options.tsvector_field,
            self.table()
        );
        let mut query = sqlx::query(&sql)
            .bind(self.scope())
            .bind(options.memory_type)
            .bind(options.status.unwrap_or("activated"))
            .bind(text)
            .bind(options.search_filter)
            .bind(options.tsquery_config);
        for parameter in parameters {
            query = query.bind(parameter);
        }
        let rows = query
            .fetch_all(&self.connection.pool)
            .await
            .map_err(failure)?;
        if options.top_k.is_none() && rows.len() > 10000 {
            return Err("PolarDB fulltext result limit exceeded".into());
        }
        let mut output = Vec::new();
        for row in rows {
            let score: f64 = row.try_get("rank").map_err(failure)?;
            if options.top_k.is_some() && options.threshold.is_some_and(|t| score < t) {
                continue;
            }
            let properties: Value = row.try_get("p").map_err(failure)?;
            let mut item = keyword_result(&properties, options.return_fields);
            if options.top_k.is_some() {
                item["score"] = json!(score);
            }
            output.push(item);
        }
        Ok(output)
    }
    pub async fn get_neighbors_by_tag(
        &self,
        tags: &[String],
        exclude_ids: &[String],
        top_k: usize,
        min_overlap: usize,
        include_embedding: bool,
        memory_type: Option<&str>,
    ) -> Result<Vec<Value>, String> {
        if tags.len() > 1000
            || exclude_ids.len() > 10000
            || !(1..=10000).contains(&top_k)
            || tags
                .iter()
                .chain(exclude_ids)
                .any(|v| v.contains('\0') || v.len() > 4096)
        {
            return Err("invalid PolarDB tag neighbor query".into());
        }
        if tags.is_empty() {
            return Ok(Vec::new());
        }
        // Keep native arrays ranked in SQL. Decode legacy JSON strings in Rust
        // so malformed historical values cannot abort a database cast.
        let sql = format!(
            "WITH scoped AS MATERIALIZED (SELECT properties::text::jsonb AS p,{} FROM {} \
             WHERE properties::text::jsonb @> $1::jsonb AND NOT (properties::text::jsonb->>'id'=ANY($3::text[])) \
             AND COALESCE(properties::text::jsonb->>'delete_time','')='' AND properties::text::jsonb->>'status'='activated' \
             AND COALESCE(properties::text::jsonb->>'node_type','')<>'reasoning' AND COALESCE(properties::text::jsonb->>'memory_type','')<>'WorkingMemory' \
             AND ($6::text IS NULL OR properties::text::jsonb->>'memory_type'=$6)) \
             (SELECT {},ranking.overlap FROM scoped n \
             CROSS JOIN LATERAL (SELECT count(*) AS overlap FROM unnest($2::text[]) tag \
             WHERE (CASE WHEN jsonb_typeof(p->'tags')='array' THEN p->'tags' ELSE '[]'::jsonb END) @> jsonb_build_array(tag)) ranking \
             WHERE jsonb_typeof(p->'tags') IS DISTINCT FROM 'string' AND ranking.overlap >= $4 \
             ORDER BY ranking.overlap DESC,p->>'id' LIMIT $5) \
             UNION ALL (SELECT {},-1::bigint AS overlap FROM scoped n WHERE jsonb_typeof(p->'tags')='string' ORDER BY p->>'id' LIMIT 10001)",
            vector_column(self.dimension)?,
            self.table(),
            self.projection(),
            self.projection()
        );
        let rows = sqlx::query(&sql)
            .bind(self.scope())
            .bind(tags)
            .bind(exclude_ids)
            .bind(i64::try_from(min_overlap).map_err(|_| "invalid tag overlap limit")?)
            .bind(top_k as i64)
            .bind(memory_type)
            .fetch_all(&self.connection.pool)
            .await
            .map_err(failure)?;
        let mut legacy_count = 0;
        let mut ranked = Vec::new();
        for row in rows {
            let mut value: Value = row.try_get("value").map_err(failure)?;
            let rank: i64 = row.try_get("overlap").map_err(failure)?;
            let overlap = if rank < 0 {
                legacy_count += 1;
                if legacy_count > 10000 {
                    return Err("PolarDB legacy tag candidate limit exceeded".into());
                }
                legacy_tag_overlap(&value["metadata"]["tags"], tags)
            } else {
                rank as usize
            };
            if overlap < min_overlap {
                continue;
            }
            if !include_embedding {
                if let Some(metadata) = value.get_mut("metadata").and_then(Value::as_object_mut) {
                    metadata.remove("embedding");
                }
            }
            ranked.push((overlap, value));
        }
        ranked.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1["id"].as_str().cmp(&b.1["id"].as_str()))
        });
        Ok(ranked
            .into_iter()
            .take(top_k)
            .map(|(_, node)| node)
            .collect())
    }
    pub async fn get_all(
        &self,
        memory_type: Option<&str>,
        status: Option<&str>,
    ) -> Result<Vec<Value>, String> {
        self.get_all_filtered(memory_type, status, None).await
    }
    pub async fn get_all_filtered(
        &self,
        memory_type: Option<&str>,
        status: Option<&str>,
        filter: Option<&Value>,
    ) -> Result<Vec<Value>, String> {
        let (condition, parameters) = crate::memos_polardb_filter::compile(filter, 3)?;
        let sql = format!(
            "SELECT {} FROM (SELECT properties::text::jsonb AS p,{} FROM {}) n WHERE p @> $1::jsonb AND ($2::text IS NULL OR p->>'memory_type'=$2) AND ($3::text IS NULL OR p->>'status'=$3) AND COALESCE(p->>'delete_time','')='' AND ({condition}) ORDER BY p->>'id' LIMIT 10001",
            self.projection(),
            vector_column(self.dimension)?,
            self.table()
        );
        let mut query = sqlx::query(&sql)
            .bind(self.scope())
            .bind(memory_type)
            .bind(status);
        for parameter in parameters {
            query = query.bind(parameter);
        }
        let rows = query
            .fetch_all(&self.connection.pool)
            .await
            .map_err(failure)?;
        if rows.len() > 10000 {
            return Err("PolarDB get_all node limit exceeded".into());
        }
        rows.into_iter()
            .map(|row| row.try_get("value").map_err(failure))
            .collect()
    }
    /// Use the same transaction, scope preflight and deterministic locks as
    /// snapshot import, rather than committing each node independently.
    pub async fn add_nodes(&self, nodes: &[Value]) -> Result<usize, String> {
        self.import_graph(&json!({"nodes":nodes,"edges":[]}))
            .await?;
        Ok(nodes.len())
    }
    pub async fn add_nodes_retaining(
        &self,
        nodes: &[Value],
        memory_type: &str,
        keep: usize,
    ) -> Result<Value, String> {
        self.import_graph_inner(
            &json!({"nodes":nodes,"edges":[]}),
            Some((memory_type, keep)),
            None,
            None,
            &[],
        )
        .await
    }
    async fn retain_in(
        &self,
        connection: &mut sqlx::PgConnection,
        memory_type: &str,
        keep: usize,
    ) -> Result<usize, String> {
        if memory_type.is_empty() || keep > 10000 {
            return Err("invalid PolarDB retention policy".into());
        }
        let sql = format!(
            "SELECT id::text AS graph_id FROM {} WHERE properties::text::jsonb @> $1::jsonb AND properties::text::jsonb->>'memory_type'=$2 AND COALESCE(properties::text::jsonb->>'delete_time','')='' ORDER BY properties::text::jsonb->>'updated_at' DESC NULLS LAST,properties::text::jsonb->>'id' DESC OFFSET $3 FOR UPDATE",
            self.table()
        );
        let ids = sqlx::query(&sql)
            .bind(self.scope())
            .bind(memory_type)
            .bind(keep as i64)
            .fetch_all(&mut *connection)
            .await
            .map_err(failure)?
            .into_iter()
            .map(|row| row.try_get::<String, _>("graph_id").map_err(failure))
            .collect::<Result<Vec<_>, _>>()?;
        if ids.is_empty() {
            return Ok(0);
        }
        // Fresh statements after endpoint row locks observe edges committed by
        // earlier add_edge holders. Remove all AGE labels before their nodes.
        let sql = format!(
            "DELETE FROM \"{}\".\"_ag_label_edge\" WHERE start_id::text=ANY($1) OR end_id::text=ANY($1)",
            self.graph
        );
        sqlx::query(&sql)
            .bind(&ids)
            .execute(&mut *connection)
            .await
            .map_err(failure)?;
        let sql = format!("DELETE FROM {} WHERE id::text=ANY($1)", self.table());
        let removed = sqlx::query(&sql)
            .bind(&ids)
            .execute(&mut *connection)
            .await
            .map_err(failure)?
            .rows_affected();
        Ok(removed as usize)
    }
    pub async fn retain_latest(&self, memory_type: &str, keep: usize) -> Result<usize, String> {
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        self.lock_scope(&mut tx).await?;
        let removed = self.retain_in(&mut tx, memory_type, keep).await?;
        tx.commit().await.map_err(failure)?;
        Ok(removed)
    }
    /// Merge properties in the database rather than read/replace them, so
    /// simultaneous updates to distinct fields do not lose each other's work.
    pub async fn update_node(&self, id: &str, fields: Value) -> Result<bool, String> {
        if fields.as_object().is_some_and(serde_json::Map::is_empty) {
            return Ok(false);
        }
        let (patch, vector) = update_fields(fields, &self.scope())?;
        let vector = vector.map(|v| embedding(&v, self.dimension)).transpose()?;
        let column = vector_column(self.dimension)?;
        let sql = format!(
            "UPDATE {} SET properties=((properties::text::jsonb || $3::jsonb)::text)::ag_catalog.agtype,{column}=CASE WHEN $4 THEN $5::text::vector({}) ELSE {column} END WHERE properties::text::jsonb @> $1::jsonb AND properties::text::jsonb->>'id'=$2",
            self.table(),
            self.dimension
        );
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        self.lock_scope(&mut tx).await?;
        let changed = sqlx::query(&sql)
            .bind(self.scope())
            .bind(id)
            .bind(patch)
            .bind(vector.is_some())
            .bind(vector.flatten())
            .execute(&mut *tx)
            .await
            .map_err(failure)?
            .rows_affected();
        tx.commit().await.map_err(failure)?;
        Ok(changed > 0)
    }
    pub async fn count_nodes(
        &self,
        memory_type: Option<&str>,
        status: Option<&str>,
        filter: Option<&Value>,
        include_deleted: bool,
    ) -> Result<i64, String> {
        let (condition, parameters) = crate::memos_polardb_filter::compile(filter, 4)?;
        let sql = format!(
            "SELECT count(*) FROM (SELECT properties::text::jsonb AS p FROM {}) n WHERE p @> $1::jsonb AND ($2::text IS NULL OR p->>'memory_type'=$2) AND ($3::text IS NULL OR p->>'status'=$3) AND ($4 OR COALESCE(p->>'delete_time','')='') AND ({condition})",
            self.table()
        );
        let mut query = sqlx::query_scalar(&sql)
            .bind(self.scope())
            .bind(memory_type)
            .bind(status)
            .bind(include_deleted);
        for parameter in parameters {
            query = query.bind(parameter);
        }
        query
            .fetch_one(&self.connection.pool)
            .await
            .map_err(failure)
    }
    /// Group the entire filtered scope, not an arbitrary first 100 records.
    /// Group field names are data; dotted names remain literal AGE properties.
    pub async fn get_grouped_counts(
        &self,
        fields: &[String],
        filter: Option<&Value>,
        include_deleted: bool,
    ) -> Result<Vec<Value>, String> {
        let fields = grouping_fields(fields)?;
        let (condition, parameters) = crate::memos_polardb_filter::compile(filter, 3)?;
        let sql = format!(
            "SELECT groups.value || jsonb_build_object('count',count(*)) AS value FROM (SELECT properties::text::jsonb AS p FROM {}) n CROSS JOIN LATERAL (SELECT jsonb_object_agg(field,COALESCE(p->field,'null'::jsonb)) AS value FROM jsonb_array_elements_text($2::jsonb) field) groups WHERE p @> $1::jsonb AND ($3 OR COALESCE(p->>'delete_time','')='') AND ({condition}) GROUP BY groups.value ORDER BY groups.value LIMIT 10001",
            self.table()
        );
        let mut query = sqlx::query(&sql)
            .bind(self.scope())
            .bind(fields)
            .bind(include_deleted);
        for parameter in parameters {
            query = query.bind(parameter);
        }
        let rows = query
            .fetch_all(&self.connection.pool)
            .await
            .map_err(failure)?;
        if rows.len() > 10000 {
            return Err("PolarDB grouped result limit exceeded".into());
        }
        rows.into_iter()
            .map(|r| r.try_get("value").map_err(failure))
            .collect()
    }
    /// Clear only this immutable tenant/user/Cube scope. Keep plans, receipts
    /// and cancellation tombstones so old workers cannot regain write rights.
    pub async fn clear(&self) -> Result<u64, String> {
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        self.lock_scope(&mut tx).await?;
        let optimization_exists: Option<String> =
            sqlx::query_scalar("SELECT to_regclass($1)::text")
                .bind(self.optimization_table())
                .fetch_one(&mut *tx)
                .await
                .map_err(failure)?;
        if optimization_exists.is_some() {
            let sql = format!(
                "UPDATE {} SET status='cancelled' WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND status IN ('queued','running')",
                self.optimization_table()
            );
            sqlx::query(&sql)
                .bind(&self.tenant)
                .bind(&self.scope.user_id)
                .bind(&self.scope.mem_cube_id)
                .execute(&mut *tx)
                .await
                .map_err(failure)?;
        }
        let cancellation_exists: Option<String> =
            sqlx::query_scalar("SELECT to_regclass($1)::text")
                .bind(self.cancellation_table())
                .fetch_one(&mut *tx)
                .await
                .map_err(failure)?;
        if cancellation_exists.is_some() {
            let plans_exist: Option<String> = sqlx::query_scalar("SELECT to_regclass($1)::text")
                .bind(self.journal_table())
                .fetch_one(&mut *tx)
                .await
                .map_err(failure)?;
            if plans_exist.is_some() {
                let sql = format!(
                    "INSERT INTO {} (user_name,user_id,cube_id,task_id,source_id) SELECT user_name,user_id,cube_id,task_id,source_id FROM {} WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND result IS NULL ON CONFLICT DO NOTHING",
                    self.cancellation_table(),
                    self.journal_table()
                );
                sqlx::query(&sql)
                    .bind(&self.tenant)
                    .bind(&self.scope.user_id)
                    .bind(&self.scope.mem_cube_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(failure)?;
                let outbox_exists: Option<String> =
                    sqlx::query_scalar("SELECT to_regclass($1)::text")
                        .bind(self.outbox_table())
                        .fetch_one(&mut *tx)
                        .await
                        .map_err(failure)?;
                if outbox_exists.is_some() {
                    // Fence queued optimizers which have not reserved a root
                    // manifest yet, including already published deliveries.
                    if optimization_exists.is_some() {
                        let sql = format!(
                            "INSERT INTO {} AS existing (user_name,user_id,cube_id,task_id,memory_type,manifest,status) SELECT o.user_name,o.user_id,o.cube_id,o.task_id,(o.payload->>'content')::jsonb->>'memory_type',$4::jsonb,'cancelled' FROM {} o WHERE o.user_name=$1 AND o.user_id=$2 AND o.cube_id=$3 AND o.payload->>'label'='polardb_optimize' ON CONFLICT(user_name,user_id,cube_id,task_id) DO UPDATE SET status='cancelled' WHERE existing.status <> 'completed'",
                            self.optimization_table(),
                            self.outbox_table()
                        );
                        sqlx::query(&sql)
                            .bind(&self.tenant)
                            .bind(&self.scope.user_id)
                            .bind(&self.scope.mem_cube_id)
                            .bind(json!({"sources":[],"groups":[]}))
                            .execute(&mut *tx)
                            .await
                            .map_err(failure)?;
                    }
                    let sql = format!(
                        "INSERT INTO {} (user_name,user_id,cube_id,task_id,source_id) SELECT o.user_name,o.user_id,o.cube_id,o.task_id,(o.payload->>'content')::jsonb->>'id' FROM {} o WHERE o.user_name=$1 AND o.user_id=$2 AND o.cube_id=$3 AND o.payload->>'label'='polardb_organize' AND NOT EXISTS (SELECT 1 FROM {} p WHERE p.user_name=o.user_name AND p.user_id=o.user_id AND p.cube_id=o.cube_id AND p.task_id=o.task_id AND p.result IS NOT NULL) ON CONFLICT DO NOTHING",
                        self.cancellation_table(),
                        self.outbox_table(),
                        self.journal_table()
                    );
                    sqlx::query(&sql)
                        .bind(&self.tenant)
                        .bind(&self.scope.user_id)
                        .bind(&self.scope.mem_cube_id)
                        .execute(&mut *tx)
                        .await
                        .map_err(failure)?;
                    let sql = format!(
                        "UPDATE {} SET published=TRUE WHERE user_name=$1 AND user_id=$2 AND cube_id=$3",
                        self.outbox_table()
                    );
                    sqlx::query(&sql)
                        .bind(&self.tenant)
                        .bind(&self.scope.user_id)
                        .bind(&self.scope.mem_cube_id)
                        .execute(&mut *tx)
                        .await
                        .map_err(failure)?;
                }
            }
        }
        let sql = format!(
            "SELECT id FROM {} WHERE properties::text::jsonb @> $1::jsonb ORDER BY id FOR UPDATE",
            self.table()
        );
        sqlx::query(&sql)
            .bind(self.scope())
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
        // A separate statement sees edges committed before the endpoint locks
        // were acquired; the inherited AGE parent covers every edge label.
        let sql = format!(
            "DELETE FROM \"{}\".\"_ag_label_edge\" e USING {} n WHERE n.properties::text::jsonb @> $1::jsonb AND (e.start_id=n.id OR e.end_id=n.id)",
            self.graph,
            self.table()
        );
        sqlx::query(&sql)
            .bind(self.scope())
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
        let sql = format!(
            "DELETE FROM {} WHERE properties::text::jsonb @> $1::jsonb",
            self.table()
        );
        let count = sqlx::query(&sql)
            .bind(self.scope())
            .execute(&mut *tx)
            .await
            .map_err(failure)?
            .rows_affected();
        tx.commit().await.map_err(failure)?;
        Ok(count)
    }
    pub async fn delete_node(&self, id: &str) -> Result<bool, String> {
        self.delete_nodes(&[id.to_owned()])
            .await
            .map(|count| count > 0)
    }
    /// Soft-delete a scoped Cube, or purge only the specified deletion batch.
    async fn deletion_column_kind(
        &self,
        tx: &mut sqlx::PgConnection,
    ) -> Result<Option<String>, String> {
        // Catalog lookup does not require the optional column to exist. Values
        // never become SQL identifiers or type names.
        sqlx::query_scalar("SELECT t.typname::text FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_type t ON t.oid=a.atttypid WHERE a.attrelid=to_regclass($1) AND a.attname='deletetime' AND a.attnum>0 AND NOT a.attisdropped")
            .bind(self.table()).fetch_optional(tx).await.map_err(failure)
    }
    pub async fn delete_cube_memories(&self, record: &str, hard: bool) -> Result<u64, String> {
        deletion_record(record)?;
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        self.lock_scope(&mut tx).await?;
        if hard {
            let sql = format!(
                "SELECT properties::text::jsonb->>'id' AS id FROM {} WHERE properties::text::jsonb @> $1::jsonb AND properties::text::jsonb->>'delete_record_id'=$2 ORDER BY properties::text::jsonb->>'id' FOR UPDATE",
                self.table()
            );
            let rows = sqlx::query(&sql)
                .bind(self.scope())
                .bind(record)
                .fetch_all(&mut *tx)
                .await
                .map_err(failure)?;
            let mut count = 0;
            for row in rows {
                let id: String = row.try_get("id").map_err(failure)?;
                count += u64::from(self.delete_node_in(&mut tx, &id).await?);
            }
            tx.commit().await.map_err(failure)?;
            return Ok(count);
        }
        let patch = json!({"status":"deleted","delete_time":chrono::Utc::now().naive_utc().format("%Y-%m-%dT%H:%M:%S%.6f").to_string(),"delete_record_id":record});
        let column_kind = self.deletion_column_kind(&mut tx).await?;
        let assignment = deletion_column_assignment(column_kind.as_deref(), false)?;
        let sql = format!(
            "UPDATE {} SET properties=((properties::text::jsonb || $2::jsonb)::text)::ag_catalog.agtype{assignment} WHERE properties::text::jsonb @> $1::jsonb AND COALESCE(properties::text::jsonb->>'delete_time','')='' AND COALESCE(properties::text::jsonb->>'delete_record_id','')=''",
            self.table()
        );
        let count = sqlx::query(&sql)
            .bind(self.scope())
            .bind(patch)
            .execute(&mut *tx)
            .await
            .map_err(failure)?
            .rows_affected();
        tx.commit().await.map_err(failure)?;
        Ok(count)
    }
    pub async fn recover_cube_memories(&self, record: &str) -> Result<u64, String> {
        deletion_record(record)?;
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        self.lock_scope(&mut tx).await?;
        let column_kind = self.deletion_column_kind(&mut tx).await?;
        let assignment = deletion_column_assignment(column_kind.as_deref(), true)?;
        let sql = format!(
            "UPDATE {} SET properties=((properties::text::jsonb || $3::jsonb)::text)::ag_catalog.agtype{assignment} WHERE properties::text::jsonb @> $1::jsonb AND properties::text::jsonb->>'delete_record_id'=$2",
            self.table()
        );
        let count = sqlx::query(&sql)
            .bind(self.scope())
            .bind(record)
            .bind(json!({"status":"activated","delete_record_id":"","delete_time":""}))
            .execute(&mut *tx)
            .await
            .map_err(failure)?
            .rows_affected();
        tx.commit().await.map_err(failure)?;
        Ok(count)
    }
    pub async fn delete_nodes(&self, ids: &[String]) -> Result<usize, String> {
        let ids = deletion_ids(ids)?;
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        self.lock_scope(&mut tx).await?;
        let mut deleted = 0;
        for id in ids {
            deleted += usize::from(self.delete_node_in(&mut tx, id).await?);
        }
        tx.commit().await.map_err(failure)?;
        Ok(deleted)
    }
    pub async fn delete_nodes_by_params(
        &self,
        ids: &[String],
        files: &[String],
        filter: Option<&Value>,
    ) -> Result<usize, String> {
        let Some((condition, parameters)) = filtered_deletion_input(ids, files, filter)? else {
            return Ok(0);
        };
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        self.lock_scope(&mut tx).await?;
        let sql = format!(
            "SELECT p->>'id' AS id FROM (SELECT id AS graph_id,properties::text::jsonb AS p FROM {}) n WHERE p @> $1::jsonb AND (cardinality($2::text[])=0 OR p->>'id'=ANY($2::text[])) AND (cardinality($3::text[])=0 OR (CASE WHEN jsonb_typeof(p->'file_ids')='array' THEN p->'file_ids' ELSE '[]'::jsonb END) ?| $3::text[]) AND ({condition}) ORDER BY p->>'id' LIMIT 10001",
            self.table()
        );
        let mut query = sqlx::query(&sql).bind(self.scope()).bind(ids).bind(files);
        for parameter in parameters {
            query = query.bind(parameter);
        }
        let rows = query.fetch_all(&mut *tx).await.map_err(failure)?;
        if rows.len() > 10000 {
            return Err("PolarDB filtered deletion limit exceeded".into());
        }
        let mut count = 0;
        for row in rows {
            let id: String = row.try_get("id").map_err(failure)?;
            count += usize::from(self.delete_node_in(&mut tx, &id).await?);
        }
        tx.commit().await.map_err(failure)?;
        Ok(count)
    }
    async fn delete_node_in(&self, tx: &mut sqlx::PgConnection, id: &str) -> Result<bool, String> {
        // Coordinate with replacement writes and lock the endpoint against
        // add_edge's FOR SHARE. Edge cleanup must use a fresh statement after
        // this lock: an edge inserted by an earlier holder is then visible.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("{}:{id}", self.graph))
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
        let sql = format!(
            "SELECT id::text AS graph_id FROM {} WHERE properties::text::jsonb @> $1::jsonb AND properties::text::jsonb->>'id'=$2 FOR UPDATE",
            self.table()
        );
        let row = sqlx::query(&sql)
            .bind(self.scope())
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(failure)?;
        let Some(row) = row else {
            return Ok(false);
        };
        let graph_id: String = row.try_get("graph_id").map_err(failure)?;
        // AGE edge labels inherit from this parent. Omitting ONLY deliberately
        // cleans every edge label, including labels created outside our API.
        let sql = format!(
            "DELETE FROM \"{}\".\"_ag_label_edge\" WHERE start_id=$1::text::ag_catalog.graphid OR end_id=$1::text::ag_catalog.graphid",
            self.graph
        );
        sqlx::query(&sql)
            .bind(&graph_id)
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
        let sql = format!(
            "DELETE FROM {} WHERE properties::text::jsonb @> $1::jsonb AND properties::text::jsonb->>'id'=$2",
            self.table()
        );
        let removed = sqlx::query(&sql)
            .bind(self.scope())
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(failure)?
            .rows_affected()
            > 0;
        Ok(removed)
    }
    /// Operate on real AGE edge label tables. Both endpoints must be visible
    /// in the immutable Cube scope, independently of caller-supplied IDs.
    pub async fn add_edge(&self, source: &str, target: &str, label: &str) -> Result<bool, String> {
        let label = edge_label(label)?;
        let table = format!("\"{}\".\"{label}\"", self.graph);
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        self.lock_scope(&mut tx).await?;
        // Match import/delete lock ordering: endpoints before edge identity.
        let mut endpoints = vec![source, target];
        endpoints.sort_unstable();
        endpoints.dedup();
        for endpoint in endpoints {
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
                .bind(format!("{}:{endpoint}", self.graph))
                .execute(&mut *tx)
                .await
                .map_err(failure)?;
        }
        let key = json!([self.graph, source, target, label]).to_string();
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(key)
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
        let sql = format!(
            "WITH endpoints AS MATERIALIZED (SELECT id,properties::text::jsonb AS p FROM {} WHERE properties::text::jsonb @> $1::jsonb AND properties::text::jsonb->>'id'=ANY($2) FOR SHARE) INSERT INTO {table}(id,start_id,end_id,properties) SELECT ag_catalog._next_graph_id($3::name,$4::text),s.id,t.id,($1::jsonb::text)::ag_catalog.agtype FROM endpoints s CROSS JOIN endpoints t WHERE s.p->>'id'=$5 AND t.p->>'id'=$6 AND NOT EXISTS(SELECT 1 FROM {table} e WHERE e.start_id=s.id AND e.end_id=t.id)",
            self.table()
        );
        let affected = sqlx::query(&sql)
            .bind(self.scope())
            .bind(vec![source, target])
            .bind(&self.graph)
            .bind(label)
            .bind(source)
            .bind(target)
            .execute(&mut *tx)
            .await
            .map_err(failure)?
            .rows_affected();
        tx.commit().await.map_err(failure)?;
        Ok(affected > 0)
    }
    pub async fn delete_edge(
        &self,
        source: &str,
        target: &str,
        label: &str,
    ) -> Result<bool, String> {
        let label = edge_label(label)?;
        let sql = format!(
            "DELETE FROM \"{}\".\"{label}\" e USING {} s,{} t WHERE e.start_id=s.id AND e.end_id=t.id AND s.properties::text::jsonb @> $1::jsonb AND t.properties::text::jsonb @> $1::jsonb AND s.properties::text::jsonb->>'id'=$2 AND t.properties::text::jsonb->>'id'=$3",
            self.graph,
            self.table(),
            self.table()
        );
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        self.lock_scope(&mut tx).await?;
        let removed = sqlx::query(&sql)
            .bind(self.scope())
            .bind(source)
            .bind(target)
            .execute(&mut *tx)
            .await
            .map_err(failure)?
            .rows_affected()
            > 0;
        tx.commit().await.map_err(failure)?;
        Ok(removed)
    }
    pub async fn edge_exists(
        &self,
        source: &str,
        target: &str,
        label: &str,
    ) -> Result<bool, String> {
        organization_identity(source, target)?;
        let label = edge_label(label)?;
        let sql = format!(
            "SELECT EXISTS(SELECT 1 FROM \"{}\".\"{label}\" e JOIN {} s ON s.id=e.start_id JOIN {} t ON t.id=e.end_id WHERE s.properties::text::jsonb @> $1::jsonb AND t.properties::text::jsonb @> $1::jsonb AND s.properties::text::jsonb->>'id'=$2 AND t.properties::text::jsonb->>'id'=$3)",
            self.graph,
            self.table(),
            self.table()
        );
        sqlx::query_scalar(&sql)
            .bind(self.scope())
            .bind(source)
            .bind(target)
            .fetch_one(&self.connection.pool)
            .await
            .map_err(failure)
    }
    /// Upstream's executable candidate query selects PARENT-isolated active
    /// nodes (its docstring also mentions rules not implemented there).
    pub async fn optimization_candidates(
        &self,
        memory_type: &str,
        include_embedding: bool,
    ) -> Result<Vec<Value>, String> {
        organization_identity(memory_type, memory_type)?;
        let column = vector_column(self.dimension)?;
        let sql = format!(
            "WITH scoped AS MATERIALIZED (SELECT id,properties::text::jsonb AS p,{column} FROM {} WHERE properties::text::jsonb @> $1::jsonb AND COALESCE(properties::text::jsonb->>'delete_time','')='') SELECT {} FROM scoped n WHERE p->>'memory_type'=$2 AND p->>'status'='activated' AND NOT EXISTS(SELECT 1 FROM \"{}\".\"PARENT\" e JOIN scoped other ON (e.start_id=n.id AND e.end_id=other.id) OR (e.end_id=n.id AND e.start_id=other.id)) ORDER BY p->>'id' LIMIT 10001",
            self.table(),
            self.projection(),
            self.graph
        );
        let rows = sqlx::query(&sql)
            .bind(self.scope())
            .bind(memory_type)
            .fetch_all(&self.connection.pool)
            .await
            .map_err(failure)?;
        if rows.len() > 10000 {
            return Err("PolarDB optimization candidate limit exceeded".into());
        }
        rows.into_iter()
            .map(|row| {
                let mut node: Value = row.try_get("value").map_err(failure)?;
                if !include_embedding {
                    if let Some(fields) = node.get_mut("metadata").and_then(Value::as_object_mut) {
                        fields.remove("embedding");
                    }
                }
                Ok(node)
            })
            .collect()
    }
    pub async fn get_edges(&self, source: &str, label: &str) -> Result<Vec<Value>, String> {
        let label = edge_label(label)?;
        let sql = format!(
            "SELECT jsonb_build_object('source',s.properties::text::jsonb->'id','target',t.properties::text::jsonb->'id','type',$3::text) AS value FROM \"{}\".\"{label}\" e JOIN {} s ON s.id=e.start_id JOIN {} t ON t.id=e.end_id WHERE s.properties::text::jsonb @> $1::jsonb AND t.properties::text::jsonb @> $1::jsonb AND s.properties::text::jsonb->>'id'=$2 ORDER BY t.properties::text::jsonb->>'id'",
            self.graph,
            self.table(),
            self.table()
        );
        let rows = sqlx::query(&sql)
            .bind(self.scope())
            .bind(source)
            .bind(label)
            .fetch_all(&self.connection.pool)
            .await
            .map_err(failure)?;
        rows.into_iter()
            .map(|r| r.try_get("value").map_err(failure))
            .collect()
    }
    pub async fn get_children_with_embeddings(&self, id: &str) -> Result<Vec<Value>, String> {
        organization_identity(id, id)?;
        let column = vector_column(self.dimension)?;
        let sql = format!(
            "SELECT DISTINCT jsonb_build_object('id',t.properties::text::jsonb->'id','memory',t.properties::text::jsonb->'memory','embedding',COALESCE(t.{column}::text::jsonb,'[]'::jsonb)) AS value FROM \"{}\".\"PARENT\" e JOIN {} s ON s.id=e.start_id JOIN {} t ON t.id=e.end_id WHERE s.properties::text::jsonb @> $1::jsonb AND t.properties::text::jsonb @> $1::jsonb AND s.properties::text::jsonb->>'id'=$2 AND COALESCE(s.properties::text::jsonb->>'delete_time','')='' AND COALESCE(t.properties::text::jsonb->>'delete_time','')='' ORDER BY value LIMIT 10001",
            self.graph,
            self.table(),
            self.table()
        );
        let rows = sqlx::query(&sql)
            .bind(self.scope())
            .bind(id)
            .fetch_all(&self.connection.pool)
            .await
            .map_err(failure)?;
        if rows.len() > 10000 {
            return Err("PolarDB children result limit exceeded".into());
        }
        rows.into_iter()
            .map(|row| row.try_get("value").map_err(failure))
            .collect()
    }
    /// Breadth-first directed traversal over a repeatable-read snapshot. Each
    /// node is expanded once, so cycles cannot multiply paths exponentially.
    pub async fn get_subgraph(
        &self,
        center: &str,
        depth: usize,
        center_status: &str,
    ) -> Result<Value, String> {
        organization_identity(center, center)?;
        if !(1..=5).contains(&depth) {
            return Err("PolarDB subgraph depth must be 1..5".into());
        }
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
        let column = vector_column(self.dimension)?;
        let sql = format!(
            "SELECT {},graph_id FROM (SELECT id::text AS graph_id,properties::text::jsonb AS p,{column} FROM {}) n WHERE p @> $1::jsonb AND p->>'id'=$2 AND p->>'status'=$3 AND COALESCE(p->>'delete_time','')=''",
            self.projection(),
            self.table()
        );
        let core = sqlx::query(&sql)
            .bind(self.scope())
            .bind(center)
            .bind(center_status)
            .fetch_optional(&mut *tx)
            .await
            .map_err(failure)?;
        let Some(core) = core else {
            tx.commit().await.map_err(failure)?;
            return Ok(json!({"core_node":null,"neighbors":[],"edges":[]}));
        };
        let core_node: Value = core.try_get("value").map_err(failure)?;
        let graph_id: String = core.try_get("graph_id").map_err(failure)?;
        let mut traversal = SubgraphTraversal::new(center, graph_id.clone());
        let mut frontier = vec![graph_id];
        let sql = format!(
            "SELECT {},graph_id,edge FROM (SELECT t.id::text AS graph_id,t.properties::text::jsonb AS p,t.{column},jsonb_build_object('source',s.properties::text::jsonb->'id','target',t.properties::text::jsonb->'id','type',l.name::text) AS edge FROM \"{}\".\"_ag_label_edge\" e JOIN {} s ON s.id=e.start_id JOIN {} t ON t.id=e.end_id JOIN pg_class c ON c.oid=e.tableoid JOIN ag_catalog.ag_label l ON l.relation=c.oid WHERE s.id::text=ANY($2::text[]) AND s.properties::text::jsonb @> $1::jsonb AND t.properties::text::jsonb @> $1::jsonb AND COALESCE(s.properties::text::jsonb->>'delete_time','')='' AND COALESCE(t.properties::text::jsonb->>'delete_time','')='') n ORDER BY p->>'id',edge LIMIT 100001",
            self.projection(),
            self.graph,
            self.table(),
            self.table()
        );
        for _ in 0..depth {
            if frontier.is_empty() {
                break;
            }
            let rows = sqlx::query(&sql)
                .bind(self.scope())
                .bind(&frontier)
                .fetch_all(&mut *tx)
                .await
                .map_err(failure)?;
            if rows.len() > 100000 {
                return Err("PolarDB subgraph edge batch limit exceeded".into());
            }
            frontier.clear();
            for row in rows {
                if let Some(id) = traversal.accept(
                    row.try_get("graph_id").map_err(failure)?,
                    row.try_get("value").map_err(failure)?,
                    row.try_get("edge").map_err(failure)?,
                )? {
                    frontier.push(id);
                }
            }
        }
        tx.commit().await.map_err(failure)?;
        Ok(
            json!({"core_node":core_node,"neighbors":traversal.neighbors.into_values().collect::<Vec<_>>(),"edges":traversal.edges.into_values().collect::<Vec<_>>()}),
        )
    }
    /// Find the shortest directed path without traversing nodes outside the
    /// Cube. ANY uses AGE's inherited edge parent, covering all edge labels.
    pub async fn get_path(
        &self,
        source: &str,
        target: &str,
        max_depth: usize,
        label: &str,
    ) -> Result<Vec<String>, String> {
        if !(1..=16).contains(&max_depth) {
            return Err("PolarDB path depth must be between 1 and 16".into());
        }
        let label = if label == "ANY" {
            "_ag_label_edge"
        } else {
            edge_label(label)?
        };
        let sql = format!(
            "WITH RECURSIVE nodes AS MATERIALIZED (SELECT id,properties::text::jsonb->>'id' AS external_id FROM {} WHERE properties::text::jsonb @> $1::jsonb AND COALESCE(properties::text::jsonb->>'delete_time','')=''), edges AS MATERIALIZED (SELECT s.external_id AS source,t.external_id AS target FROM \"{}\".\"{label}\" e JOIN nodes s ON s.id=e.start_id JOIN nodes t ON t.id=e.end_id), paths(last,path) AS (SELECT external_id,ARRAY[external_id]::text[] FROM nodes WHERE external_id=$2 UNION ALL SELECT e.target,p.path||e.target FROM paths p JOIN edges e ON e.source=p.last WHERE cardinality(p.path)<$4+1 AND NOT e.target=ANY(p.path) AND p.last<>$3) SELECT path FROM paths WHERE last=$3 ORDER BY cardinality(path),path LIMIT 1",
            self.table(),
            self.graph
        );
        let row = sqlx::query(&sql)
            .bind(self.scope())
            .bind(source)
            .bind(target)
            .bind(max_depth as i32)
            .fetch_optional(&self.connection.pool)
            .await
            .map_err(failure)?;
        row.map(|row| row.try_get("path").map_err(failure))
            .transpose()
            .map(|path| path.unwrap_or_default())
    }
    /// Values are bound, including graph name and external ID. The AGE-specific
    /// graph-ID function is the same one used by the upstream PolarDB provider.
    pub async fn add_node(&self, id: &str, memory: &str, metadata: Value) -> Result<(), String> {
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        self.lock_scope(&mut tx).await?;
        self.add_node_in(&mut tx, id, memory, metadata).await?;
        tx.commit().await.map_err(failure)
    }
    async fn add_node_in(
        &self,
        tx: &mut sqlx::PgConnection,
        id: &str,
        memory: &str,
        metadata: Value,
    ) -> Result<(), String> {
        if id.is_empty() || id.contains('\0') {
            return Err("invalid PolarDB memory ID".into());
        }
        let mut props = metadata
            .as_object()
            .cloned()
            .ok_or("PolarDB metadata must be an object")?;
        let vector = embedding(
            &props.remove("embedding").unwrap_or(Value::Null),
            self.dimension,
        )?;
        props.insert("id".into(), json!(id));
        props.insert("memory".into(), json!(memory));
        for (k, v) in self.scope().as_object().expect("scope object") {
            props.insert(k.clone(), v.clone());
        }
        let now = chrono::Utc::now().to_rfc3339();
        props.entry("created_at").or_insert(json!(now));
        props.insert("updated_at".into(), json!(now));
        // Serialize conflicting writes to a graph ID, including cross-tenant
        // attempts. Never silently overwrite a row belonging to another scope.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("{}:{id}", self.graph))
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
        let sql = format!(
            "SELECT properties::text::jsonb @> $3::jsonb AS owned FROM {} WHERE id=ag_catalog._make_graph_id($1::name,'Memory'::name,$2::text::cstring)",
            self.table()
        );
        let existing = sqlx::query(&sql)
            .bind(&self.graph)
            .bind(id)
            .bind(self.scope())
            .fetch_optional(&mut *tx)
            .await
            .map_err(failure)?;
        if existing
            .as_ref()
            .is_some_and(|r| !r.get::<bool, _>("owned"))
        {
            return Err("PolarDB graph ID belongs to another scope".into());
        }
        let sql = format!(
            "DELETE FROM {} WHERE id=ag_catalog._make_graph_id($1::name,'Memory'::name,$2::text::cstring)",
            self.table()
        );
        sqlx::query(&sql)
            .bind(&self.graph)
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
        let sql = format!(
            "INSERT INTO {} (id,properties,{}) VALUES (ag_catalog._make_graph_id($1::name,'Memory'::name,$2::text::cstring),$3::text::ag_catalog.agtype,$4::text::vector({}))",
            self.table(),
            vector_column(self.dimension)?,
            self.dimension
        );
        sqlx::query(&sql)
            .bind(&self.graph)
            .bind(id)
            .bind(Value::Object(props).to_string())
            .bind(vector)
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
        Ok(())
    }
    pub async fn export_graph(&self) -> Result<Value, String> {
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
        let sql = format!(
            "SELECT {} FROM (SELECT properties::text::jsonb AS p,{} FROM {}) n WHERE p @> $1::jsonb ORDER BY p->>'id' LIMIT 10001",
            self.projection(),
            vector_column(self.dimension)?,
            self.table()
        );
        let nodes = sqlx::query(&sql)
            .bind(self.scope())
            .fetch_all(&mut *tx)
            .await
            .map_err(failure)?
            .into_iter()
            .map(|r| r.try_get::<Value, _>("value").map_err(failure))
            .collect::<Result<Vec<_>, _>>()?;
        if nodes.len() > 10000 {
            return Err("PolarDB export node limit exceeded".into());
        }
        let sql = format!(
            "SELECT jsonb_build_object('source',s.properties::text::jsonb->'id','target',t.properties::text::jsonb->'id','type',l.name::text) AS value FROM \"{}\".\"_ag_label_edge\" e JOIN {} s ON s.id=e.start_id JOIN {} t ON t.id=e.end_id JOIN pg_class c ON c.oid=e.tableoid JOIN ag_catalog.ag_label l ON l.relation=c.oid WHERE s.properties::text::jsonb @> $1::jsonb AND t.properties::text::jsonb @> $1::jsonb ORDER BY s.properties::text::jsonb->>'id',t.properties::text::jsonb->>'id',l.name LIMIT 100001",
            self.graph,
            self.table(),
            self.table()
        );
        let edges = sqlx::query(&sql)
            .bind(self.scope())
            .fetch_all(&mut *tx)
            .await
            .map_err(failure)?
            .into_iter()
            .map(|r| r.try_get::<Value, _>("value").map_err(failure))
            .collect::<Result<Vec<_>, _>>()?;
        if edges.len() > 100000 {
            return Err("PolarDB export edge limit exceeded".into());
        }
        tx.commit().await.map_err(failure)?;
        Ok(json!({"total_nodes":nodes.len(),"total_edges":edges.len(),"nodes":nodes,"edges":edges}))
    }
    /// Merge a snapshot atomically. Every imported edge must name a node in
    /// the snapshot, so a malformed snapshot cannot borrow unrelated records.
    pub async fn import_graph(&self, data: &Value) -> Result<Value, String> {
        self.import_graph_inner(data, None, None, None, &[]).await
    }
    /// Apply only newly derived nodes and edges, while revalidating every
    /// source snapshot under the same lock/transaction used for writes.
    pub async fn apply_derived_plan(
        &self,
        sources: &[Value],
        nodes: &[Value],
        edges: &[Value],
    ) -> Result<Value, String> {
        if sources.is_empty() {
            return Err("PolarDB derived plan requires source snapshots".into());
        }
        let all = sources.iter().chain(nodes).cloned().collect::<Vec<_>>();
        self.import_graph_inner(
            &json!({"nodes":all,"edges":edges}),
            None,
            Some(sources),
            None,
            &[],
        )
        .await
    }
    async fn import_graph_inner(
        &self,
        data: &Value,
        retention: Option<(&str, usize)>,
        sources: Option<&[Value]>,
        journal: Option<(&str, &str, &Value)>,
        tasks: &[Value],
    ) -> Result<Value, String> {
        validate_organization_tasks(tasks, &self.scope.user_id, &self.scope.mem_cube_id)?;
        let Snapshot { nodes, edges, ids } = snapshot(data, self.dimension, &self.scope())?;
        let mut tx = self.connection.pool.begin().await.map_err(failure)?;
        self.lock_scope(&mut tx).await?;
        if let Some((task, source, expected)) = journal {
            self.check_organization_cancellation(&mut tx, task, source)
                .await?;
            let sql = format!(
                "SELECT source_id,plan,result,optimization_task,optimization_group FROM {} WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND task_id=$4 FOR UPDATE",
                self.journal_table()
            );
            let row = sqlx::query(&sql)
                .bind(&self.tenant)
                .bind(&self.scope.user_id)
                .bind(&self.scope.mem_cube_id)
                .bind(task)
                .fetch_one(&mut *tx)
                .await
                .map_err(failure)?;
            if row.get::<String, _>("source_id") != source
                || row.get::<Value, _>("plan") != *expected
            {
                return Err("PolarDB organization plan identity changed".into());
            }
            if let Some(receipt) = row.try_get::<Option<Value>, _>("result").map_err(failure)? {
                tx.commit().await.map_err(failure)?;
                return Ok(receipt);
            }
            if let Some(root) = row.get::<Option<String>, _>("optimization_task") {
                let index = row
                    .get::<Option<i64>, _>("optimization_group")
                    .ok_or("missing optimizer group binding")?;
                let index =
                    usize::try_from(index).map_err(|_| "invalid optimizer group binding")?;
                if task != format!("{root}:cluster:{index}") {
                    return Err("optimizer child task identity mismatch".into());
                }
                self.check_optimization_group(&mut tx, &root, index, expected)
                    .await?;
            }
        }
        // Deterministic ordering coordinates concurrent overlapping imports.
        for id in &ids {
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
                .bind(format!("{}:{id}", self.graph))
                .execute(&mut *tx)
                .await
                .map_err(failure)?;
        }
        if let Some(sources) = sources {
            for source in sources {
                let sql = format!(
                    "SELECT {} FROM (SELECT properties::text::jsonb AS p,{} FROM {} WHERE properties::text::jsonb @> $1::jsonb AND properties::text::jsonb->>'id'=$2 FOR UPDATE) n",
                    self.projection(),
                    vector_column(self.dimension)?,
                    self.table()
                );
                let row = sqlx::query(&sql)
                    .bind(self.scope())
                    .bind(source["id"].as_str().ok_or("invalid PolarDB source ID")?)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(failure)?;
                let current: Option<Value> = row
                    .map(|row| row.try_get("value").map_err(failure))
                    .transpose()?;
                if current.as_ref() != Some(source)
                    || source["metadata"]["delete_time"]
                        .as_str()
                        .is_some_and(|s| !s.is_empty())
                {
                    return Err(
                        "PolarDB derived plan source changed, deleted or outside scope".into(),
                    );
                }
            }
        }
        for node in nodes {
            if let Some(sources) = sources {
                if sources.iter().any(|source| source["id"] == node["id"]) {
                    continue;
                }
                let sql = format!(
                    "SELECT EXISTS(SELECT 1 FROM {} WHERE id=ag_catalog._make_graph_id($1::name,'Memory'::name,$2::text::cstring))",
                    self.table()
                );
                let exists: bool = sqlx::query_scalar(&sql)
                    .bind(&self.graph)
                    .bind(node["id"].as_str().unwrap())
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(failure)?;
                if exists {
                    return Err("PolarDB derived node ID already exists".into());
                }
            }
            self.add_node_in(
                &mut tx,
                node["id"].as_str().unwrap(),
                node["memory"].as_str().unwrap(),
                node["metadata"].clone(),
            )
            .await?;
        }
        for edge in edges {
            let label = edge_label(edge["type"].as_str().unwrap())?;
            let sql = format!(
                "INSERT INTO \"{}\".\"{label}\"(id,start_id,end_id,properties) SELECT ag_catalog._next_graph_id($1::name,$2::text),s.id,t.id,($3::jsonb::text)::ag_catalog.agtype FROM {} s,{} t WHERE s.properties::text::jsonb @> $3::jsonb AND t.properties::text::jsonb @> $3::jsonb AND s.properties::text::jsonb->>'id'=$4 AND t.properties::text::jsonb->>'id'=$5 AND NOT EXISTS(SELECT 1 FROM \"{}\".\"{label}\" e WHERE e.start_id=s.id AND e.end_id=t.id)",
                self.graph,
                self.table(),
                self.table(),
                self.graph
            );
            // Use the same edge fence as add_edge for idempotent concurrent writes.
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
                .bind(json!([self.graph, edge["source"], edge["target"], label]).to_string())
                .execute(&mut *tx)
                .await
                .map_err(failure)?;
            sqlx::query(&sql)
                .bind(&self.graph)
                .bind(label)
                .bind(self.scope())
                .bind(edge["source"].as_str().unwrap())
                .bind(edge["target"].as_str().unwrap())
                .execute(&mut *tx)
                .await
                .map_err(failure)?;
        }
        let removed = if let Some((memory_type, keep)) = retention {
            self.retain_in(&mut tx, memory_type, keep).await?
        } else {
            0
        };
        let outbox_sql = format!(
            "INSERT INTO {} AS existing (user_name,user_id,cube_id,task_id,payload) VALUES ($1,$2,$3,$4,$5) ON CONFLICT(user_name,user_id,cube_id,task_id) DO UPDATE SET task_id=existing.task_id WHERE existing.payload=EXCLUDED.payload",
            self.outbox_table()
        );
        for task in tasks {
            if task["label"] == "polardb_optimize" {
                // validate_organization_tasks has checked this exact payload
                // before any writes. Keep the complete payload conflict check
                // below in the same transaction as registration and nodes.
                let content: Value = serde_json::from_str(task["content"].as_str().unwrap())
                    .map_err(|_| "invalid PolarDB optimizer outbox content")?;
                let status = self
                    .register_optimization_task_in(
                        &mut tx,
                        task["item_id"].as_str().unwrap(),
                        content["memory_type"].as_str().unwrap(),
                    )
                    .await?;
                if status == "cancelled" {
                    return Err("PolarDB optimization task cancelled".into());
                }
            }
            let count = sqlx::query(&outbox_sql)
                .bind(&self.tenant)
                .bind(&self.scope.user_id)
                .bind(&self.scope.mem_cube_id)
                .bind(task["item_id"].as_str().unwrap())
                .bind(task)
                .execute(&mut *tx)
                .await
                .map_err(failure)?
                .rows_affected();
            if count != 1 {
                return Err("PolarDB outbox task ID conflict".into());
            }
        }
        let mut result = json!({"nodes":nodes.len()-sources.map_or(0,<[Value]>::len),"edges":edges.len(),"removed":removed});
        if let Some((task, source, plan)) = journal {
            result =
                json!({"task_id":task,"source_id":source,"result":plan["result"],"commit":result});
            let sql = format!(
                "UPDATE {} SET result=$5 WHERE user_name=$1 AND user_id=$2 AND cube_id=$3 AND task_id=$4",
                self.journal_table()
            );
            sqlx::query(&sql)
                .bind(&self.tenant)
                .bind(&self.scope.user_id)
                .bind(&self.scope.mem_cube_id)
                .bind(task)
                .bind(&result)
                .execute(&mut *tx)
                .await
                .map_err(failure)?;
        }
        tx.commit().await.map_err(failure)?;
        Ok(result)
    }
    pub async fn search_by_embedding(
        &self,
        vector: &Value,
        limit: usize,
    ) -> Result<Vec<Value>, String> {
        self.search_by_embedding_filtered(vector, limit, None, None)
            .await
    }
    pub async fn search_by_embedding_filtered(
        &self,
        vector: &Value,
        limit: usize,
        memory_type: Option<&str>,
        status: Option<&str>,
    ) -> Result<Vec<Value>, String> {
        self.search_by_embedding_with_filter(vector, limit, memory_type, status, None)
            .await
    }
    pub async fn search_by_embedding_with_filter(
        &self,
        vector: &Value,
        limit: usize,
        memory_type: Option<&str>,
        status: Option<&str>,
        filter: Option<&Value>,
    ) -> Result<Vec<Value>, String> {
        if !(1..=10000).contains(&limit) {
            return Err("invalid PolarDB search limit".into());
        }
        let vector = embedding(vector, self.dimension)?.ok_or("query embedding is required")?;
        let column = vector_column(self.dimension)?;
        let (condition, parameters) = crate::memos_polardb_filter::compile(filter, 5)?;
        let sql = format!(
            "SELECT {},1-({column}<=>$2::text::vector({})) AS score FROM (SELECT properties::text::jsonb AS p,{column} FROM {}) n WHERE p @> $1::jsonb AND {column} IS NOT NULL AND COALESCE(p->>'delete_time','')='' AND ($4::text IS NULL OR p->>'memory_type'=$4) AND ($5::text IS NULL OR p->>'status'=$5) AND ({condition}) ORDER BY {column}<=>$2::text::vector({}) LIMIT $3",
            self.projection(),
            self.dimension,
            self.table(),
            self.dimension
        );
        let mut query = sqlx::query(&sql)
            .bind(self.scope())
            .bind(vector)
            .bind(limit as i64)
            .bind(memory_type)
            .bind(status);
        for parameter in parameters {
            query = query.bind(parameter);
        }
        let rows = query
            .fetch_all(&self.connection.pool)
            .await
            .map_err(failure)?;
        rows.into_iter()
            .map(|r| {
                let mut value: Value = r.try_get("value").map_err(failure)?;
                let score: f64 = r.try_get("score").map_err(failure)?;
                value["score"] = json!(score);
                Ok(value)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn optimizer_group_requires_exact_original_partition_sources() {
        use super::*;
        let a = json!({"id":"a","memory":"original","metadata":{"x":1}});
        let b = json!({"id":"b","memory":"b","metadata":{}});
        let manifest = json!({"sources":[a,b],"groups":[["a","b"]]});
        assert!(validate_optimization_group(&manifest, 0, &json!({"sources":[b,a]})).is_ok());
        assert!(validate_optimization_group(&manifest, 1, &json!({"sources":[a,b]})).is_err());
        assert!(validate_optimization_group(&manifest, 0, &json!({"sources":[a,a]})).is_err());
        let mut changed = a.clone();
        changed["metadata"]["x"] = json!(2);
        assert!(
            validate_optimization_group(&manifest, 0, &json!({"sources":[changed,b]})).is_err()
        );
        assert!(validate_optimization_group(&manifest, 0, &json!({"sources":[a]})).is_err());
    }
    #[test]
    fn optimization_manifest_rejects_overlapping_foreign_and_invalid_groups() {
        use super::*;
        let scope = json!({"user_name":"tenant","user_id":"u","mem_cube_id":"c"});
        let source = json!({"id":"a","memory":"a","metadata":{"memory_type":"LongTermMemory","status":"activated"}});
        let valid = json!({"sources":[source],"groups":[["a"]]});
        assert!(optimization_manifest(&valid, "LongTermMemory", 768, &scope).is_ok());
        assert!(
            optimization_manifest(
                &json!({"sources":[],"groups":[]}),
                "LongTermMemory",
                768,
                &scope
            )
            .is_ok()
        );
        for groups in [
            json!([["a"], ["a"]]),
            json!([["foreign"]]),
            json!([[]]),
            json!(["a"]),
        ] {
            let mut invalid = valid.clone();
            invalid["groups"] = groups;
            assert!(optimization_manifest(&invalid, "LongTermMemory", 768, &scope).is_err());
        }
        assert!(optimization_manifest(&valid, "WorkingMemory", 768, &scope).is_err());
        let mut foreign = valid.clone();
        foreign["sources"][0]["metadata"]["user_id"] = json!("foreign");
        assert!(optimization_manifest(&foreign, "LongTermMemory", 768, &scope).is_err());
        let mut inactive = valid.clone();
        inactive["sources"][0]["metadata"]["status"] = json!("archived");
        assert!(optimization_manifest(&inactive, "LongTermMemory", 768, &scope).is_err());
    }
    #[test]
    fn subgraph_accumulator_handles_diamonds_cycles_and_parallel_labels() {
        use super::*;
        let mut graph = SubgraphTraversal::new("root", "1".into());
        let node = |id: &str| json!({"id":id,"memory":id,"metadata":{}});
        let edge = |s: &str, t: &str, label: &str| json!({"source":s,"target":t,"type":label});
        assert_eq!(
            graph
                .accept("2".into(), node("a"), edge("root", "a", "PARENT"))
                .unwrap(),
            Some("2".into())
        );
        assert!(
            graph
                .accept("2".into(), node("a"), edge("root", "a", "PARENT"))
                .unwrap()
                .is_none()
        );
        assert!(
            graph
                .accept("2".into(), node("a"), edge("root", "a", "FOLLOWS"))
                .unwrap()
                .is_none()
        );
        assert!(
            graph
                .accept("1".into(), node("root"), edge("a", "root", "PARENT"))
                .unwrap()
                .is_none()
        );
        assert_eq!(
            graph
                .accept("3".into(), node("b"), edge("root", "b", "PARENT"))
                .unwrap(),
            Some("3".into())
        );
        assert!(
            graph
                .accept("2".into(), node("a"), edge("b", "a", "PARENT"))
                .unwrap()
                .is_none()
        );
        assert_eq!(graph.neighbors.len(), 2);
        assert!(!graph.neighbors.contains_key("root"));
        assert_eq!(graph.edges.len(), 5);
        assert!(
            graph
                .accept("4".into(), node("c"), edge("a", "other", "PARENT"))
                .is_err()
        );
    }
    #[test]
    fn grouping_preflight_preserves_bound_names_and_rejects_ambiguous_groups() {
        use super::*;
        assert_eq!(
            grouping_fields(&["memory_type".into(), "x'); DROP TABLE Memory; --".into()]).unwrap(),
            json!(["memory_type", "x'); DROP TABLE Memory; --"])
        );
        for fields in [
            vec![],
            vec!["count".into()],
            vec!["".into()],
            vec!["a".into(), "a".into()],
            vec!["a\0".into()],
            (0..17).map(|i| i.to_string()).collect(),
        ] {
            assert!(grouping_fields(&fields).is_err());
        }
    }
    #[test]
    fn outbox_preflight_rejects_confused_identity_and_invalid_tasks() {
        use super::*;
        let valid = json!({"item_id":"t","label":"polardb_organize","user_id":"u","mem_cube_id":"workspace","session_id":"s",
            "content":json!({"id":"source","cube_id":"cube","slot":"text_mem","top_k":8,"target_binding":"target"}).to_string()});
        assert!(validate_organization_tasks(&[valid.clone()], "u", "cube").is_ok());
        assert!(validate_organization_tasks(&[valid.clone(), valid.clone()], "u", "cube").is_err());
        assert!(validate_organization_tasks(&[valid.clone()], "foreign", "cube").is_err());
        assert!(validate_organization_tasks(&[valid.clone()], "u", "foreign").is_err());
        let mut optimize = valid.clone();
        optimize["label"] = json!("polardb_optimize");
        let mut content = json!({"cube_id":"cube","slot":"text","memory_type":"LongTermMemory","candidate_limit":10000,"target_binding":"target"});
        optimize["content"] = json!(content.to_string());
        assert!(validate_organization_tasks(&[optimize.clone()], "u", "cube").is_ok());
        for (key, value) in [
            ("memory_type", json!("WorkingMemory")),
            ("candidate_limit", json!(19)),
            ("candidate_limit", json!(10001)),
        ] {
            let mut bad_content = content.clone();
            bad_content[key] = value;
            optimize["content"] = json!(bad_content.to_string());
            assert!(validate_organization_tasks(&[optimize.clone()], "u", "cube").is_err());
        }
        content["memory_type"] = json!("UserMemory");
        optimize["content"] = json!(content.to_string());
        assert!(validate_organization_tasks(&[optimize], "u", "cube").is_ok());
        for (key, value) in [
            ("item_id", json!("")),
            ("label", json!("postgres_organize")),
            ("content", json!("invalid")),
            ("session_id", json!(null)),
        ] {
            let mut bad = valid.clone();
            bad[key] = value;
            assert!(validate_organization_tasks(&[bad], "u", "cube").is_err());
        }
    }
    #[test]
    fn keyword_projection_matches_requested_existing_safe_fields() {
        use super::*;
        let properties = json!({"id":"a","memory":"test","tags":["x"],"confidence":0.7});
        assert_eq!(keyword_result(&properties, &[]), json!({"id":"a"}));
        let fields = [
            "id",
            "memory",
            "tags",
            "confidence",
            "missing",
            "memory;DROP",
            "1bad",
            "",
        ]
        .map(String::from);
        assert_eq!(keyword_result(&properties, &fields), properties);
    }
    #[test]
    fn fulltext_inputs_preserve_tsquery_and_reject_column_injection() {
        use super::*;
        assert_eq!(
            fulltext_input(
                &["中文".into(), "rust:*".into()],
                "properties_tsvector_zh",
                "jiebacfg"
            )
            .unwrap(),
            "中文 | rust:*"
        );
        for column in ["v; DROP TABLE x", "v\"", "v.x", "1vector", ""] {
            assert!(fulltext_input(&[], column, "simple").is_err());
        }
        assert!(fulltext_input(&["bad\0word".into()], "vector", "simple").is_err());
        assert!(fulltext_input(&vec!["word".into(); 1001], "vector", "simple").is_err());
        assert!(fulltext_input(&[], "vector", "").is_err());
    }
    #[test]
    fn deletion_batch_requires_a_stable_nonempty_record() {
        use super::*;
        assert!(deletion_record("batch-20261017").is_ok());
        assert!(deletion_record("'").is_ok()); // Bound as data, never SQL.
        for record in ["", "  ", "batch\0other"] {
            assert!(deletion_record(record).is_err());
        }
        assert!(deletion_record(&"x".repeat(4097)).is_err());
    }
    #[test]
    fn filtered_deletion_never_treats_empty_selectors_as_clear() {
        use super::*;
        assert!(filtered_deletion_input(&[], &[], None).unwrap().is_none());
        assert!(
            filtered_deletion_input(&[], &[], Some(&json!({})))
                .unwrap()
                .is_none()
        );
        assert!(
            filtered_deletion_input(&[], &[], Some(&json!({"and":[]})))
                .unwrap()
                .is_none()
        );
        let (sql, values) =
            filtered_deletion_input(&[], &[], Some(&json!({"memory":"';DROP TABLE x"})))
                .unwrap()
                .unwrap();
        assert!(!sql.contains("DROP"));
        assert!(!values.is_empty());
        assert!(
            filtered_deletion_input(&["a".into()], &[], None)
                .unwrap()
                .is_some()
        );
        assert!(
            filtered_deletion_input(&[], &["file".into()], None)
                .unwrap()
                .is_some()
        );
        assert!(filtered_deletion_input(&["".into()], &[], None).is_err());
    }
    #[test]
    fn legacy_tags_decode_once_and_preserve_duplicate_query_overlap() {
        use super::*;
        let tags = vec!["中文".into(), "rust".into(), "rust".into()];
        assert_eq!(legacy_tag_overlap(&json!("[\"中文\",\"rust\"]"), &tags), 3);
        assert_eq!(legacy_tag_overlap(&json!(["rust", "rust"]), &tags), 2);
        assert_eq!(legacy_tag_overlap(&json!("{\"rust\":true}"), &tags), 2);
        for invalid in [
            json!("[invalid"),
            json!("rust"),
            json!("null"),
            json!("123"),
            Value::Null,
        ] {
            assert_eq!(legacy_tag_overlap(&invalid, &tags), 0);
        }
    }
    #[test]
    fn optional_deletion_column_uses_explicit_utc_and_never_interpolates_types() {
        use super::*;
        assert_eq!(deletion_column_assignment(None, false).unwrap(), "");
        assert!(
            deletion_column_assignment(Some("timestamptz"), false)
                .unwrap()
                .contains("AT TIME ZONE 'UTC'")
        );
        for kind in ["timestamp", "timestamptz", "text", "varchar", "bpchar"] {
            assert!(deletion_column_assignment(Some(kind), false).is_ok());
            assert_eq!(
                deletion_column_assignment(Some(kind), true).unwrap(),
                ",deletetime=NULL"
            );
        }
        assert!(deletion_column_assignment(Some("int8"), false).is_err());
        assert!(deletion_column_assignment(Some("text;DROP TABLE x"), false).is_err());
    }
    #[test]
    fn metadata_filters_reject_ambiguous_or_unsafe_operator_types() {
        use super::*;
        assert!(
            validate_metadata_filters(&json!([
                {"field":"tags","op":"contains","value":"a"},
                {"field":"count","op":">=","value":2},
                {"field":"memory","op":"like","value":"%_'"},
                {"field":"status","op":"in","value":["activated"]}
            ]))
            .is_ok()
        );
        for invalid in [
            json!({}),
            json!([{"field":"x","op":"in","value":1}]),
            json!([{"field":"x","op":"like","value":false}]),
            json!([{"field":"x","op":"; DROP TABLE","value":1}]),
            json!([{"field":"x","op":null,"value":1}]),
            json!([{"field":"x","value":1,"user_name":"foreign"}]),
            json!([{"field":"x","op":">","value":[]}]),
        ] {
            assert!(validate_metadata_filters(&invalid).is_err(), "{invalid}");
        }
    }
    use super::*;
    #[test]
    fn organization_task_identity_rejects_empty_and_invalid_anchors() {
        assert!(organization_identity("task", "source").is_ok());
        for (task, source) in [("", "s"), ("t", ""), ("t\0", "s"), ("t", "s\0")] {
            assert!(organization_identity(task, source).is_err());
        }
        assert!(organization_identity(&"x".repeat(4097), "s").is_err());
        assert!(organization_identity("t", &"x".repeat(4097)).is_err());
    }
    #[test]
    fn deletion_preflight_validates_the_whole_batch_and_orders_unique_ids() {
        let ids = vec!["b".to_owned(), "a".to_owned(), "b".to_owned()];
        assert_eq!(
            deletion_ids(&ids).unwrap().into_iter().collect::<Vec<_>>(),
            vec!["a", "b"]
        );
        assert!(deletion_ids(&[]).is_err());
        assert!(deletion_ids(&["valid".into(), "".into()]).is_err());
        assert!(deletion_ids(&["valid".into(), "bad\0id".into()]).is_err());
        assert!(deletion_ids(&vec!["x".into(); 10001]).is_err());
    }
    #[test]
    fn snapshot_preflight_rejects_partial_graphs_and_foreign_ownership() {
        let scope = json!({"user_name":"t","user_id":"u","mem_cube_id":"c"});
        let node = |id: &str| json!({"id":id,"memory":"m","metadata":{"embedding":vec![0.1;768]}});
        let valid = json!({"nodes":[node("b"),node("a")],"edges":[{"source":"a","target":"b","type":"FOLLOWS"}]});
        let parsed = snapshot(&valid, 768, &scope).unwrap();
        assert_eq!(parsed.ids.into_iter().collect::<Vec<_>>(), vec!["a", "b"]);
        let mut invalid = valid.clone();
        invalid["nodes"][1]["id"] = json!("b");
        assert!(snapshot(&invalid, 768, &scope).is_err());
        let mut invalid = valid.clone();
        invalid["edges"][0]["target"] = json!("missing");
        assert!(snapshot(&invalid, 768, &scope).is_err());
        let mut invalid = valid.clone();
        invalid["nodes"][0]["metadata"]["user_id"] = json!("other");
        assert!(snapshot(&invalid, 768, &scope).is_err());
        let mut invalid = valid.clone();
        invalid["nodes"][0]["metadata"]["embedding"] = json!([1.0]);
        assert!(snapshot(&invalid, 768, &scope).is_err());
        let mut invalid = valid.clone();
        invalid["edges"][0]["type"] = json!("FOLLOWS\";--");
        assert!(snapshot(&invalid, 768, &scope).is_err());
        assert!(snapshot(&json!({"nodes":null,"edges":[]}), 768, &scope).is_err());
    }
    #[test]
    fn updates_cannot_rebind_node_identity_or_scope() {
        let scope = json!({"user_name":"tenant","user_id":"u","mem_cube_id":"c"});
        for field in [
            json!({"id":"other"}),
            json!({"graph_id":"other"}),
            json!({"user_name":"other"}),
            json!({"user_id":null}),
            json!({"mem_cube_id":"other"}),
            json!({"memory":42}),
        ] {
            assert!(update_fields(field, &scope).is_err());
        }
        let (patch, vector) = update_fields(
            json!({"user_name":"tenant","memory":"new","embedding":null,"custom":{"x":1}}),
            &scope,
        )
        .unwrap();
        assert_eq!(vector, Some(Value::Null));
        assert_eq!(patch["memory"], "new");
        assert_eq!(patch["custom"]["x"], 1);
        assert!(patch.get("user_name").is_none());
        assert!(patch["updated_at"].is_string());
        assert!(update_fields(json!([]), &scope).is_err());
    }
    #[test]
    fn edge_labels_are_closed_identifiers() {
        for label in EDGE_TYPES {
            assert_eq!(edge_label(label).unwrap(), label);
        }
        for label in ["ANY", "FOLLOWS\"; DROP TABLE memories;--", "", "follows"] {
            assert!(edge_label(label).is_err());
        }
    }
    #[test]
    fn upstream_vector_columns_and_validation() {
        assert_eq!(vector_column(1024).unwrap(), "embedding");
        assert_eq!(vector_column(768).unwrap(), "embedding_768");
        assert_eq!(vector_column(3072).unwrap(), "embedding_3072");
        assert!(vector_column(2).is_err());
        assert!(embedding(&json!([1, 2]), 768).is_err());
        assert!(embedding(&json!(["1"]), 1).is_err());
        assert!(embedding(&Value::Null, 1024).unwrap().is_none());
        assert!(embedding(&json!(vec![0.1; 768]), 768).unwrap().is_some());
    }
}
