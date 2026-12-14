//! Native Neo4j Query API v2 transport. Bolt URIs are never rewritten to HTTP.
#[cfg(test)]
#[path = "memos_neo4j_acceptance.rs"]
mod acceptance;
#[path = "memos_neo4j_dream.rs"]
mod dream;
#[path = "memos_neo4j_feedback.rs"]
mod feedback;
use poem_sandbox::NetworkGuard;
use serde_json::{Map, Value, json};
use std::{collections::HashSet, io::Read, time::Duration};

pub struct Neo4jHttp {
    endpoint: reqwest::Url,
    user: String,
    password: String,
    guard: NetworkGuard,
    timeout: Duration,
}

/// Operations for a logically isolated MemOS Neo4j tenant.
pub struct TenantGraph {
    client: Neo4jHttp,
    tenant: String,
}
#[derive(Default)]
pub struct VectorResultOptions {
    pub threshold: Option<f64>,
    pub return_fields: Vec<String>,
}
#[derive(Default)]
pub struct GraphExportOptions {
    pub page: Option<usize>,
    pub page_size: Option<usize>,
    pub memory_type: Vec<String>,
    pub status: Option<Vec<String>>,
    pub filter: Option<Value>,
    pub include_embedding: bool,
}
/// Database-wide schema operation, separate from tenant-scoped data writes.
pub struct VectorIndexConfig {
    pub label: String,
    pub property: String,
    pub dimensions: usize,
    pub name: String,
}
impl Default for VectorIndexConfig {
    fn default() -> Self {
        Self {
            label: "Memory".into(),
            property: "embedding".into(),
            dimensions: 1536,
            name: "memory_vector_index".into(),
        }
    }
}
pub fn index_statements(config: &VectorIndexConfig) -> Result<Vec<String>, String> {
    if config.dimensions == 0 || config.dimensions > 65536 {
        return Err("invalid Neo4j vector index dimensions".into());
    }
    let mut statements = vec![format!(
        "CREATE VECTOR INDEX {} IF NOT EXISTS FOR (n:{}) ON (n.{}) OPTIONS {{indexConfig: {{`vector.dimensions`: {}, `vector.similarity_function`: 'cosine'}}}}",
        identifier(&config.name)?,
        identifier(&config.label)?,
        identifier(&config.property)?,
        config.dimensions
    )];
    for (name, property) in [
        ("memory_type_index", "memory_type"),
        ("memory_created_at_index", "created_at"),
        ("memory_updated_at_index", "updated_at"),
        ("memory_user_name_index", "user_name"),
    ] {
        statements.push(format!(
            "CREATE INDEX `{name}` IF NOT EXISTS FOR (n:Memory) ON (n.`{property}`)"
        ));
    }
    Ok(statements)
}
impl Neo4jHttp {
    /// Each DDL statement commits independently. A failure is returned immediately;
    /// successful earlier indexes remain and the complete operation can be retried.
    pub fn create_index(&self, config: &VectorIndexConfig) -> Result<(), String> {
        let statements = index_statements(config)?;
        for statement in statements {
            self.query(&statement, &Map::new(), false)?;
        }
        Ok(())
    }
}
impl TenantGraph {
    /// Retrieve the immutable model output chosen for a durable organization task.
    /// Receipts use a separate label and are never exposed as memory search hits.
    pub fn organization_plan(&self, task: &str, source: &str) -> Result<Option<Value>, String> {
        validate_id(task)?;
        validate_id(source)?;
        let rows = self.client.query(
            "MATCH (r:MemOSOrganizationTask {id:$task,user_name:$tenant,source_id:$source}) RETURN r.plan AS plan",
            &json!({"task":task,"tenant":self.tenant,"source":source}).as_object().unwrap(), true,
        )?;
        if rows.len() > 1 {
            return Err("duplicate organization task receipts".into());
        }
        rows.first()
            .map(|row| {
                serde_json::from_str(
                    row["plan"]
                        .as_str()
                        .ok_or("invalid organization plan receipt")?,
                )
                .map_err(|_| "invalid organization plan JSON".into())
            })
            .transpose()
    }

    /// Choose one plan before any memory mutation. The source-node write lock
    /// serializes concurrent attempts for that source without requiring global DDL.
    /// Retries must apply the returned plan, which may differ from their proposal.
    pub fn reserve_organization_plan(
        &self,
        task: &str,
        source: &str,
        plan: &Value,
    ) -> Result<Value, String> {
        validate_id(task)?;
        validate_id(source)?;
        let plan = serde_json::to_string(plan).map_err(|e| e.to_string())?;
        if plan.len() > 8 * 1024 * 1024 {
            return Err("organization plan too large".into());
        }
        let rows = self.client.query(
            "MATCH (s:Memory {id:$source,user_name:$tenant}) SET s.id=s.id WITH s MERGE (r:MemOSOrganizationTask {id:$task,user_name:$tenant,source_id:$source}) ON CREATE SET r.plan=$plan, r.created_at=datetime() RETURN r.plan AS plan",
            &json!({"task":task,"tenant":self.tenant,"source":source,"plan":plan}).as_object().unwrap(), false,
        )?;
        if rows.len() != 1 {
            return Err("organization source missing or receipt ambiguous".into());
        }
        serde_json::from_str(
            rows[0]["plan"]
                .as_str()
                .ok_or("invalid organization plan receipt")?,
        )
        .map_err(|_| "invalid organization plan JSON".into())
    }
    fn parsed_tenant_node(
        &self,
        node: &Map<String, Value>,
        embedding: bool,
    ) -> Result<Value, String> {
        if node.get("user_name").and_then(Value::as_str) != Some(self.tenant.as_str()) {
            return Err("graph node tenant mismatch".into());
        }
        parse_node(node, embedding)
    }
    pub fn get_neighbors_by_tag(
        &self,
        tags: &[String],
        exclude: &[String],
        top_k: usize,
        min_overlap: usize,
    ) -> Result<Vec<Value>, String> {
        self.get_neighbors_by_tag_scoped(tags, exclude, top_k, min_overlap, &Map::new())
    }
    pub fn get_neighbors_by_tag_scoped(
        &self,
        tags: &[String],
        exclude: &[String],
        top_k: usize,
        min_overlap: usize,
        scope: &Map<String, Value>,
    ) -> Result<Vec<Value>, String> {
        if tags.len() > 10000 || exclude.len() > 10000 || top_k > 10000 {
            return Err("graph neighbor query exceeds limit".into());
        }
        let mut parameters = json!({"tenant":self.tenant,"tags":tags,"exclude_ids":exclude,"top_k":top_k,"min_overlap":min_overlap}).as_object().unwrap().clone();
        let mut predicates = vec!["n.user_name = $tenant".into()];
        if !scope.is_empty() {
            query_predicates(
                &mut predicates,
                &mut parameters,
                None,
                None,
                None,
                Some(&Value::Object(scope.clone())),
            )?;
        }
        let statement = format!(
            "MATCH (n:Memory) WHERE {} AND NOT n.id IN $exclude_ids AND n.status = 'activated' AND n.type <> 'reasoning' AND n.memory_type <> 'WorkingMemory' WITH n, [tag IN n.tags WHERE tag IN $tags] AS overlap_tags WHERE size(overlap_tags) >= $min_overlap RETURN properties(n) AS node ORDER BY size(overlap_tags) DESC LIMIT $top_k",
            predicates.join(" AND ")
        );
        let rows = self.client.query(&statement, &parameters, true)?;
        rows.into_iter()
            .map(|row| {
                self.parsed_tenant_node(
                    row.get("node")
                        .and_then(Value::as_object)
                        .ok_or("graph neighbor properties missing")?,
                    true,
                )
            })
            .collect()
    }
    pub fn get_children_with_embeddings(&self, id: &str) -> Result<Vec<Value>, String> {
        self.get_children_scoped(id, &Map::new())
    }
    pub fn get_children_scoped(
        &self,
        id: &str,
        scope: &Map<String, Value>,
    ) -> Result<Vec<Value>, String> {
        validate_id(id)?;
        let rows=self.client.query("MATCH (p:Memory)-[:PARENT]->(c:Memory) WHERE p.id = $id AND p.user_name = $tenant AND c.user_name = $tenant AND all(k IN keys($cube_scope) WHERE p[k]=$cube_scope[k] AND c[k]=$cube_scope[k]) RETURN c.id AS id, c.embedding AS embedding, c.memory AS memory",json!({"tenant":self.tenant,"id":id,"cube_scope":scope}).as_object().unwrap(),true)?;
        rows.into_iter()
            .map(|row| {
                let id = row
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("child ID missing")?;
                validate_id(id)?;
                if !row.get("memory").is_some_and(Value::is_string) {
                    return Err("child memory missing".into());
                }
                Ok(Value::Object(row))
            })
            .collect()
    }
    pub fn get_structure_optimization_candidates(&self, scope: &str) -> Result<Vec<Value>, String> {
        self.get_structure_optimization_candidates_scoped(scope, &Map::new())
            .map(|rows| {
                rows.into_iter()
                    .map(|mut row| {
                        row.as_object_mut().unwrap().remove("_source_snapshot");
                        row
                    })
                    .collect()
            })
    }
    /// Internal organization read: each parsed result carries an out-of-band
    /// `_source_snapshot`; remove it before deserializing TextualMemoryItem.
    pub fn get_structure_optimization_candidates_scoped(
        &self,
        scope: &str,
        filter: &Map<String, Value>,
    ) -> Result<Vec<Value>, String> {
        let mut parameters = json!({"tenant":self.tenant,"scope":scope})
            .as_object()
            .unwrap()
            .clone();
        let mut clauses = vec![
            "n.user_name = $tenant".into(),
            "n.memory_type = $scope".into(),
            "n.status = 'activated'".into(),
            "NOT EXISTS { MATCH (n)-[:PARENT]-(other:Memory) WHERE other.user_name = $tenant }"
                .into(),
        ];
        if !filter.is_empty() {
            query_predicates(
                &mut clauses,
                &mut parameters,
                None,
                None,
                None,
                Some(&Value::Object(filter.clone())),
            )?;
        }
        let rows = self.client.query(
            &format!(
                "MATCH (n:Memory) WHERE {} RETURN properties(n) AS node",
                clauses.join(" AND ")
            ),
            &parameters,
            true,
        )?;
        rows.into_iter()
            .map(|row| {
                let raw = row
                    .get("node")
                    .and_then(Value::as_object)
                    .ok_or("structure candidate missing")?;
                if filter
                    .iter()
                    .any(|(key, value)| raw.get(key) != Some(value))
                {
                    return Err("structure candidate outside requested scope".into());
                }
                let mut parsed = self.parsed_tenant_node(raw, true)?;
                parsed["_source_snapshot"] = Value::Object(raw.clone());
                Ok(parsed)
            })
            .collect()
    }
    pub fn get_subgraph(
        &self,
        id: &str,
        depth: usize,
        status: Option<&str>,
    ) -> Result<Value, String> {
        self.get_subgraph_scoped(id, depth, status, &Map::new())
    }
    pub fn get_subgraph_scoped(
        &self,
        id: &str,
        depth: usize,
        status: Option<&str>,
        scope: &Map<String, Value>,
    ) -> Result<Value, String> {
        validate_id(id)?;
        if !(1..=8).contains(&depth) {
            return Err("graph depth must be between 1 and 8".into());
        }
        let mut parameters = json!({"tenant":self.tenant,"id":id,"cube_scope":scope})
            .as_object()
            .unwrap()
            .clone();
        let status = if let Some(status) = status.filter(|s| !s.is_empty()) {
            parameters.insert("status".into(), json!(status));
            " AND center.status = $status"
        } else {
            ""
        };
        let query = format!(
            "MATCH (center:Memory) WHERE center.id = $id AND center.user_name = $tenant AND all(k IN keys($cube_scope) WHERE center[k]=$cube_scope[k]){status} OPTIONAL MATCH path=(center)-[*1..{depth}]-(neighbor:Memory) WHERE ALL(node IN nodes(path) WHERE node.user_name = $tenant AND all(k IN keys($cube_scope) WHERE node[k]=$cube_scope[k])) RETURN properties(center) AS core, collect(DISTINCT properties(neighbor)) AS neighbors, collect(DISTINCT [r IN relationships(path) | {{type: type(r), source: startNode(r).id, target: endNode(r).id}}]) AS rels"
        );
        let rows = self.client.query(&query, &parameters, true)?;
        let Some(row) = rows.first() else {
            return Ok(json!({"core_node":null,"neighbors":[],"edges":[]}));
        };
        let Some(core) = row.get("core").and_then(Value::as_object) else {
            return Ok(json!({"core_node":null,"neighbors":[],"edges":[]}));
        };
        if scope.iter().any(|(k, v)| core.get(k) != Some(v)) {
            return Err("subgraph center outside Cube scope".into());
        }
        let core = self.parsed_tenant_node(core, true)?;
        let mut neighbors = Vec::new();
        for node in row
            .get("neighbors")
            .and_then(Value::as_array)
            .ok_or("subgraph neighbors missing")?
        {
            if node.is_null() {
                continue;
            }
            if scope.iter().any(|(k, v)| node.get(k) != Some(v)) {
                return Err("subgraph neighbor outside Cube scope".into());
            }
            neighbors.push(
                self.parsed_tenant_node(node.as_object().ok_or("invalid subgraph node")?, true)?,
            );
        }
        let mut edges = Vec::new();
        for chain in row
            .get("rels")
            .and_then(Value::as_array)
            .ok_or("subgraph relationships missing")?
        {
            for edge in chain
                .as_array()
                .ok_or("invalid subgraph relationship chain")?
            {
                for key in ["source", "target", "type"] {
                    edge[key].as_str().ok_or("invalid subgraph edge")?;
                }
                edges.push(edge.clone());
            }
        }
        Ok(json!({"core_node":core,"neighbors":neighbors,"edges":edges}))
    }
    pub fn export_graph(&self, options: &GraphExportOptions) -> Result<Value, String> {
        let mut parameters = json!({"tenant":self.tenant}).as_object().unwrap().clone();
        let mut clauses = vec!["n.user_name = $tenant".to_owned()];
        if !options.memory_type.is_empty() {
            clauses.push("n.memory_type IN $export_types".into());
            parameters.insert("export_types".into(), json!(options.memory_type));
        }
        match &options.status {
            None => clauses.push("n.status <> 'deleted'".into()),
            Some(status) if !status.is_empty() => {
                clauses.push("n.status IN $export_status".into());
                parameters.insert("export_status".into(), json!(status));
            }
            _ => {}
        }
        query_predicates(
            &mut clauses,
            &mut parameters,
            None,
            None,
            None,
            options.filter.as_ref(),
        )?;
        let alias = |text: &str, name: &str| {
            text.split('`')
                .enumerate()
                .map(|(i, part)| {
                    if i % 2 == 0 {
                        part.replace("n.", &format!("{name}."))
                    } else {
                        part.to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join("`")
        };
        let node = format!("MATCH (n:Memory) WHERE {}", clauses.join(" AND "));
        let edge = format!(
            "MATCH (a:Memory)-[r]->(b:Memory) WHERE ({}) AND ({})",
            clauses
                .iter()
                .map(|clause| alias(clause, "a"))
                .collect::<Vec<_>>()
                .join(" AND "),
            clauses
                .iter()
                .map(|clause| alias(clause, "b"))
                .collect::<Vec<_>>()
                .join(" AND ")
        );
        let count = |statement: &str| -> Result<u64, String> {
            let rows = self.client.query(statement, &parameters, true)?;
            if rows.len() != 1 {
                return Err("graph export count missing".into());
            }
            rows[0]
                .get("count")
                .and_then(Value::as_u64)
                .ok_or_else(|| "invalid graph export count".into())
        };
        let total_nodes = count(&format!("{node} RETURN count(n) AS count"))?;
        let total_edges = count(&format!("{edge} RETURN count(r) AS count"))?;
        let pagination = if let (Some(page), Some(size)) = (options.page, options.page_size) {
            let size = if size == 0 { 10 } else { size };
            let skip = page
                .max(1)
                .checked_sub(1)
                .and_then(|page| page.checked_mul(size))
                .and_then(|value| i64::try_from(value).ok())
                .ok_or("graph export offset overflow")?;
            let size = i64::try_from(size).map_err(|_| "graph export page size overflow")?;
            parameters.insert("skip".into(), json!(skip));
            parameters.insert("limit".into(), json!(size));
            " SKIP $skip LIMIT $limit"
        } else {
            ""
        };
        let rows=self.client.query(&format!("{node} RETURN properties(n) AS node ORDER BY n.created_at DESC, n.id DESC{pagination}"),&parameters,true)?;
        let mut nodes = Vec::new();
        for row in rows {
            let mut properties = row
                .get("node")
                .and_then(Value::as_object)
                .cloned()
                .ok_or("graph export node missing")?;
            if properties.get("user_name").and_then(Value::as_str) != Some(self.tenant.as_str()) {
                return Err("graph export tenant mismatch".into());
            }
            if !options.include_embedding {
                for field in [
                    "embedding",
                    "embedding_1024",
                    "embedding_3072",
                    "embedding_768",
                ] {
                    properties.remove(field);
                }
            }
            nodes.push(parse_node(&properties, options.include_embedding)?);
        }
        let rows=self.client.query(&format!("{edge} RETURN a.id AS source, b.id AS target, type(r) AS type ORDER BY a.created_at DESC, b.created_at DESC, a.id DESC, b.id DESC{pagination}"),&parameters,true)?;
        let mut edges = Vec::new();
        for row in rows {
            for field in ["source", "target", "type"] {
                row.get(field)
                    .and_then(Value::as_str)
                    .ok_or("graph export edge field missing")?;
            }
            edges.push(Value::Object(row));
        }
        Ok(json!({"nodes":nodes,"edges":edges,"total_nodes":total_nodes,"total_edges":total_edges}))
    }
    pub fn import_graph(&self, data: &Value) -> Result<Value, String> {
        self.import_graph_scoped(data, &Map::new())
    }
    pub fn import_graph_scoped(
        &self,
        data: &Value,
        scope: &Map<String, Value>,
    ) -> Result<Value, String> {
        let object = data.as_object().ok_or("graph import must be an object")?;
        let empty = vec![];
        let nodes = match object.get("nodes") {
            None => &empty,
            Some(nodes) => nodes.as_array().ok_or("graph nodes must be a list")?,
        };
        let edges = match object.get("edges") {
            None => &empty,
            Some(edges) => edges.as_array().ok_or("graph edges must be a list")?,
        };
        if nodes.len() > 10000 || edges.len() > 100000 {
            return Err("graph import exceeds resource limit".into());
        }
        let now = chrono::Utc::now()
            .naive_utc()
            .format("%Y-%m-%dT%H:%M:%S%.6f")
            .to_string();
        let mut prepared = Vec::new();
        let mut seen = HashSet::new();
        for node in nodes {
            let id = node["id"].as_str().ok_or("graph import ID missing")?;
            validate_id(id)?;
            if !seen.insert(id) {
                return Err("duplicate graph import node ID".into());
            }
            let memory = node["memory"]
                .as_str()
                .ok_or("graph import memory missing")?;
            let mut metadata = node
                .get("metadata")
                .map(|value| {
                    value
                        .as_object()
                        .cloned()
                        .ok_or("graph import metadata must be an object")
                })
                .transpose()?
                .unwrap_or_default();
            for (key, value) in scope {
                if metadata.get(key).is_some_and(|incoming| incoming != value) {
                    return Err("graph import cannot override Cube scope".into());
                }
                metadata.insert(key.clone(), value.clone());
            }
            metadata.insert("user_name".into(), json!(self.tenant));
            metadata.entry("created_at").or_insert(json!(now));
            metadata.entry("updated_at").or_insert(json!(now));
            if let Some(Value::Array(vector)) = metadata.get_mut("embedding") {
                for coordinate in vector {
                    let number = match &*coordinate {
                        Value::String(s) => s.parse::<f64>().ok(),
                        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
                        value => value.as_f64(),
                    }
                    .filter(|v| v.is_finite())
                    .ok_or("invalid graph import embedding")?;
                    *coordinate = json!(number);
                }
            }
            serialize_sources(&mut metadata)?;
            let created = metadata.remove("created_at").unwrap();
            let updated = metadata.remove("updated_at").unwrap();
            metadata.remove("id");
            metadata.remove("memory");
            prepared.push(json!({"id":id,"memory":memory,"metadata":metadata,"created_at":created,"updated_at":updated}));
        }
        let mut relationships = std::collections::BTreeMap::<String, Vec<Value>>::new();
        for edge in edges {
            let source = edge["source"].as_str().ok_or("graph edge source missing")?;
            let target = edge["target"].as_str().ok_or("graph edge target missing")?;
            validate_id(source)?;
            validate_id(target)?;
            let kind = edge["type"].as_str().ok_or("graph edge type missing")?;
            identifier(kind)?;
            relationships
                .entry(kind.into())
                .or_default()
                .push(json!({"source":source,"target":target}));
        }
        let mut written = 0;
        for chunk in prepared.chunks(100) {
            if scope.is_empty() {
                written+=self.changed("UNWIND $nodes AS node MERGE (n:Memory {id: node.id, user_name: $tenant}) SET n.memory = node.memory, n.created_at = datetime(node.created_at), n.updated_at = datetime(node.updated_at), n += node.metadata RETURN count(*) AS changed",json!({"nodes":chunk,"tenant":self.tenant}))?;
            } else {
                let scope_pattern = scope
                    .keys()
                    .map(|key| identifier(key).map(|key| format!(", {key}: $cube_scope.{key}")))
                    .collect::<Result<Vec<_>, _>>()?
                    .join("");
                let count=self.changed(&format!("WITH $nodes AS batch WHERE none(node IN batch WHERE EXISTS {{MATCH (existing:Memory {{id:node.id,user_name:$tenant}}) WHERE any(k IN keys($cube_scope) WHERE existing[k] IS NULL OR existing[k]<>$cube_scope[k])}}) UNWIND batch AS node MERGE (n:Memory {{id:node.id,user_name:$tenant{scope_pattern}}}) SET n.memory=node.memory,n.created_at=datetime(node.created_at),n.updated_at=datetime(node.updated_at),n += node.metadata RETURN count(*) AS changed"),json!({"nodes":chunk,"tenant":self.tenant,"cube_scope":scope}))?;
                if count != chunk.len() as u64 {
                    return Err("graph import rejected: existing ID belongs to another Cube".into());
                }
                written += count;
            }
        }
        let mut linked = 0;
        for (kind, edges) in relationships {
            for chunk in edges.chunks(1000) {
                linked+=self.changed(&format!("UNWIND $edges AS edge MATCH (a:Memory {{id: edge.source, user_name: $tenant}}), (b:Memory {{id: edge.target, user_name: $tenant}}) WHERE all(k IN keys($cube_scope) WHERE a[k]=$cube_scope[k] AND b[k]=$cube_scope[k]) MERGE (a)-[:{}]->(b) RETURN count(*) AS changed",identifier(&kind)?),json!({"edges":chunk,"tenant":self.tenant,"cube_scope":scope}))?;
            }
        }
        Ok(json!({"nodes":written,"edges":linked}))
    }
    pub fn clear(&self) -> Result<u64, String> {
        self.changed("CALL { MATCH (r:MemOSOrganizationTask) WHERE r.user_name=$tenant DETACH DELETE r RETURN count(*) AS receipts } WITH receipts MATCH (n:Memory) WHERE n.user_name = $tenant DETACH DELETE n RETURN count(*) AS changed",json!({"tenant":self.tenant}))
    }
    pub fn delete_nodes(&self, ids: &[String]) -> Result<u64, String> {
        if ids.is_empty() {
            return Ok(0);
        }
        if ids.len() > 10000 {
            return Err("too many Neo4j delete IDs".into());
        }
        for id in ids {
            validate_id(id)?;
        }
        self.changed("CALL { MATCH (r:MemOSOrganizationTask) WHERE r.user_name=$tenant AND r.source_id IN $ids DETACH DELETE r RETURN count(*) AS receipts } WITH receipts MATCH (n:Memory) WHERE n.user_name = $tenant AND n.id IN $ids DETACH DELETE n RETURN count(*) AS changed",json!({"tenant":self.tenant,"ids":ids}))
    }
    /// Match ownership in the mutation transaction, not just a prior read.
    pub fn delete_nodes_scoped(
        &self,
        ids: &[String],
        scope: &Map<String, Value>,
    ) -> Result<u64, String> {
        if ids.is_empty() {
            return Ok(0);
        }
        if ids.len() > 10000 || scope.is_empty() {
            return Err("invalid scoped graph deletion".into());
        }
        for id in ids {
            validate_id(id)?;
        }
        let mut parameters = json!({"tenant":self.tenant,"ids":ids})
            .as_object()
            .unwrap()
            .clone();
        let mut clauses = vec!["n.user_name = $tenant".into(), "n.id IN $ids".into()];
        query_predicates(
            &mut clauses,
            &mut parameters,
            None,
            None,
            None,
            Some(&Value::Object(scope.clone())),
        )?;
        self.changed(&format!("MATCH (n:Memory) WHERE {} WITH collect(n) AS nodes CALL {{ WITH nodes MATCH (r:MemOSOrganizationTask) WHERE r.user_name=$tenant AND r.source_id IN [n IN nodes | n.id] DETACH DELETE r RETURN count(*) AS receipts }} WITH nodes UNWIND nodes AS n DETACH DELETE n RETURN count(*) AS changed",clauses.join(" AND ")),parameters.into())
    }
    pub fn get_edges(&self, id: &str, kind: &str, direction: &str) -> Result<Vec<Value>, String> {
        self.get_edges_scoped(id, kind, direction, &Map::new())
    }
    pub fn get_edges_scoped(
        &self,
        id: &str,
        kind: &str,
        direction: &str,
        scope: &Map<String, Value>,
    ) -> Result<Vec<Value>, String> {
        let query = edge_query(id, kind, direction)?.replacen(" RETURN "," AND all(k IN keys($cube_scope) WHERE a[k]=$cube_scope[k] AND b[k]=$cube_scope[k]) RETURN ",1);
        self.client
            .query(
                &query,
                json!({"id":id,"tenant":self.tenant,"cube_scope":scope})
                    .as_object()
                    .unwrap(),
                true,
            )?
            .into_iter()
            .map(|row| {
                let from = row
                    .get("from_id")
                    .and_then(Value::as_str)
                    .ok_or("Neo4j edge source missing")?;
                let to = row
                    .get("to_id")
                    .and_then(Value::as_str)
                    .ok_or("Neo4j edge target missing")?;
                let kind = row
                    .get("type")
                    .and_then(Value::as_str)
                    .ok_or("Neo4j edge type missing")?;
                validate_id(from)?;
                validate_id(to)?;
                Ok(json!({"from":from,"to":to,"type":kind}))
            })
            .collect()
    }
    pub fn get_all_memory_items(
        &self,
        scope: &str,
        status: Option<&str>,
        filter: Option<&Value>,
        include_embedding: bool,
    ) -> Result<Vec<Value>, String> {
        if !matches!(
            scope,
            "WorkingMemory" | "LongTermMemory" | "UserMemory" | "OuterMemory"
        ) {
            return Err("unsupported Neo4j memory item scope".into());
        }
        let mut parameters = json!({"tenant":self.tenant}).as_object().unwrap().clone();
        let mut clauses = vec!["n.user_name = $tenant".to_owned()];
        query_predicates(
            &mut clauses,
            &mut parameters,
            Some(scope),
            status,
            None,
            filter,
        )?;
        let query = format!(
            "MATCH (n:Memory) WHERE {} RETURN properties(n) AS node",
            clauses.join(" AND ")
        );
        self.client
            .query(&query, &parameters, true)?
            .into_iter()
            .map(|row| {
                let node = row
                    .get("node")
                    .and_then(Value::as_object)
                    .ok_or("Neo4j node properties missing")?;
                if node.get("user_name").and_then(Value::as_str) != Some(self.tenant.as_str())
                    || node.get("memory_type").and_then(Value::as_str) != Some(scope)
                    || status.filter(|s| !s.is_empty()).is_some_and(|status| {
                        node.get("status").and_then(Value::as_str) != Some(status)
                    })
                {
                    return Err("Neo4j returned node outside requested scope".into());
                }
                let mut node = node.clone();
                if !include_embedding {
                    for field in [
                        "embedding",
                        "embedding_1024",
                        "embedding_3072",
                        "embedding_768",
                    ] {
                        node.remove(field);
                    }
                }
                parse_node(&node, include_embedding)
            })
            .collect()
    }
    /// Return IDs for one tenant and an optional exact property scope. This
    /// deliberately excludes payloads so callers can safely diff retention
    /// cleanup without loading embeddings or memory text.
    pub fn get_memory_ids_scoped(
        &self,
        memory_type: &str,
        scope: &Map<String, Value>,
    ) -> Result<Vec<String>, String> {
        if !matches!(
            memory_type,
            "WorkingMemory" | "LongTermMemory" | "UserMemory" | "OuterMemory"
        ) {
            return Err("unsupported Neo4j memory item scope".into());
        }
        let mut parameters = json!({"tenant":self.tenant,"memory_type":memory_type})
            .as_object()
            .unwrap()
            .clone();
        let mut predicates = vec![
            "n.user_name=$tenant".to_owned(),
            "n.memory_type=$memory_type".to_owned(),
        ];
        for (index, (key, value)) in scope.iter().enumerate() {
            let parameter = format!("cube_scope_{index}");
            predicates.push(format!("n.{}=${parameter}", identifier(key)?));
            parameters.insert(parameter, value.clone());
        }
        self.client
            .query(
                &format!(
                    "MATCH (n:Memory) WHERE {} RETURN n.id AS id",
                    predicates.join(" AND ")
                ),
                &parameters,
                true,
            )?
            .into_iter()
            .map(|row| {
                let id = row
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("Neo4j memory ID missing")?;
                validate_id(id)?;
                Ok(id.to_owned())
            })
            .collect()
    }
    pub fn get_memory_count_scoped(
        &self,
        kind: &str,
        scope: &Map<String, Value>,
    ) -> Result<u64, String> {
        let rows=self.client.query("MATCH (n:Memory) WHERE n.user_name=$tenant AND n.memory_type=$kind AND all(k IN keys($cube_scope) WHERE n[k]=$cube_scope[k]) RETURN count(n) AS count",json!({"tenant":self.tenant,"kind":kind,"cube_scope":scope}).as_object().unwrap(),true)?;
        if rows.len() != 1 {
            return Err("memory count missing".into());
        }
        rows[0]["count"]
            .as_u64()
            .ok_or_else(|| "memory count invalid".into())
    }
    pub fn clear_scoped(&self, scope: &Map<String, Value>) -> Result<u64, String> {
        if scope.is_empty() {
            return self.clear();
        }
        self.changed("MATCH (n:Memory) WHERE n.user_name=$tenant AND all(k IN keys($cube_scope) WHERE n[k]=$cube_scope[k]) DETACH DELETE n RETURN count(*) AS changed",json!({"tenant":self.tenant,"cube_scope":scope}))
    }
    pub fn get_memory_count(&self, memory_type: &str) -> Result<u64, String> {
        let rows=self.client.query("MATCH (n:Memory) WHERE n.user_name = $tenant AND n.memory_type = $memory_type RETURN count(n) AS count",json!({"tenant":self.tenant,"memory_type":memory_type}).as_object().unwrap(),true)?;
        if rows.len() != 1 {
            return Err("Neo4j memory count missing".into());
        }
        rows[0]
            .get("count")
            .and_then(Value::as_u64)
            .ok_or_else(|| "invalid Neo4j memory count".into())
    }
    /// Return whether this tenant has at least one memory in `scope`.
    /// This mirrors the upstream `node_not_exist` helper (which returns a
    /// boolean despite its historical name) without exposing other tenants.
    pub fn node_not_exist(&self, scope: &str) -> Result<bool, String> {
        let rows = self.client.query(
            "MATCH (n:Memory) WHERE n.user_name=$tenant AND n.memory_type=$scope RETURN n.id AS id LIMIT 1",
            json!({"tenant":self.tenant,"scope":scope}).as_object().unwrap(),
            true,
        )?;
        Ok(rows.is_empty())
    }
    /// Map requested memory IDs to their owning cube/tenant. Missing IDs are
    /// retained with a null value, matching Python's result contract.
    pub fn get_user_names_by_memory_ids(&self, ids: &[String]) -> Result<Value, String> {
        if ids.is_empty() {
            return Ok(json!({}));
        }
        let rows = self.client.query(
            "MATCH (n:Memory) WHERE n.id IN $memory_ids RETURN n.id AS memory_id, n.user_name AS user_name",
            json!({"memory_ids":ids}).as_object().unwrap(), true)?;
        let mut out = Map::new();
        for id in ids {
            out.insert(id.clone(), Value::Null);
        }
        for row in rows {
            let id = row
                .get("memory_id")
                .and_then(Value::as_str)
                .ok_or("Neo4j memory ID missing")?;
            if ids.iter().any(|wanted| wanted == id) {
                out.insert(
                    id.to_owned(),
                    row.get("user_name").cloned().unwrap_or(Value::Null),
                );
            }
        }
        Ok(Value::Object(out))
    }
    /// Check whether any memory belongs to the supplied cube/tenant.
    pub fn exist_user_name(&self, tenant: &str) -> Result<Value, String> {
        if tenant.is_empty() {
            return Ok(json!({"":false}));
        }
        let rows = self.client.query(
            "MATCH (n:Memory) WHERE n.user_name=$user_name RETURN count(n) AS count",
            json!({"user_name":tenant}).as_object().unwrap(),
            true,
        )?;
        let count = rows
            .first()
            .and_then(|r| r.get("count"))
            .and_then(Value::as_u64)
            .ok_or("invalid Neo4j user count")?;
        Ok(json!({tenant: count > 0}))
    }
    /// A single tenant-scoped query selects and deletes older nodes. Equal update
    /// timestamps retain database ordering, matching the upstream ORDER BY rule.
    pub fn remove_oldest_memory(
        &self,
        memory_type: &str,
        keep_latest: usize,
    ) -> Result<u64, String> {
        self.remove_oldest_memory_scoped(memory_type, keep_latest, &Map::new())
    }
    pub fn remove_oldest_memory_scoped(
        &self,
        memory_type: &str,
        keep_latest: usize,
        scope: &Map<String, Value>,
    ) -> Result<u64, String> {
        let keep_latest =
            i64::try_from(keep_latest).map_err(|_| "invalid Neo4j retention count")?;
        let mut parameters =
            json!({"tenant":self.tenant,"memory_type":memory_type,"keep_latest":keep_latest})
                .as_object()
                .unwrap()
                .clone();
        let mut predicates = vec![
            "n.user_name = $tenant".into(),
            "n.memory_type = $memory_type".into(),
        ];
        if !scope.is_empty() {
            query_predicates(
                &mut predicates,
                &mut parameters,
                None,
                None,
                None,
                Some(&Value::Object(scope.clone())),
            )?;
        }
        self.changed(&format!("MATCH (n:Memory) WHERE {} WITH n ORDER BY n.updated_at DESC SKIP $keep_latest DETACH DELETE n RETURN count(*) AS changed", predicates.join(" AND ")), Value::Object(parameters))
    }
    pub fn search_by_embedding(
        &self,
        vector: &[f64],
        top_k: usize,
        scope: Option<&str>,
        status: Option<&str>,
        priority: Option<&Value>,
        filter: Option<&Value>,
    ) -> Result<Vec<Value>, String> {
        self.search_by_embedding_with_options(
            vector,
            top_k,
            scope,
            status,
            priority,
            filter,
            &VectorResultOptions::default(),
        )
    }
    pub fn search_by_embedding_with_options(
        &self,
        vector: &[f64],
        top_k: usize,
        scope: Option<&str>,
        status: Option<&str>,
        priority: Option<&Value>,
        filter: Option<&Value>,
        options: &VectorResultOptions,
    ) -> Result<Vec<Value>, String> {
        let (mut query, parameters) =
            vector_query(&self.tenant, vector, top_k, scope, status, priority, filter)?;
        let fields = vector_return_fields(&mut query, options)?;
        let rows = self.client.query(&query, &parameters, true)?;
        let hits: Vec<Value> = rows
            .into_iter()
            .map(|row| {
                let id = row
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("Neo4j vector ID missing")?;
                validate_id(id)?;
                let score = row
                    .get("score")
                    .and_then(Value::as_f64)
                    .filter(|s| s.is_finite())
                    .ok_or("Neo4j vector score missing")?;
                let mut result = json!({"id":id,"score":score});
                for field in &fields {
                    if let Some(value) = row.get(field) {
                        result[field] = value.clone();
                    }
                }
                Ok(result)
            })
            .collect::<Result<_, String>>()?;
        // Upstream applies the threshold after top-k retrieval, not before LIMIT.
        Ok(hits
            .into_iter()
            .filter(|hit| {
                options
                    .threshold
                    .is_none_or(|threshold| hit["score"].as_f64().unwrap() >= threshold)
            })
            .collect())
    }
    pub fn add_node(
        &self,
        id: &str,
        memory: &str,
        metadata: &Map<String, Value>,
    ) -> Result<bool, String> {
        let now = chrono::Utc::now()
            .naive_utc()
            .format("%Y-%m-%dT%H:%M:%S%.6f")
            .to_string();
        let node = prepare_node(id, memory, metadata, &self.tenant, &now, true)?;
        self.changed("WITH $node AS node MERGE (n:Memory {id: node.id, user_name: $tenant}) SET n.memory = node.memory, n.created_at = datetime(node.created_at), n.updated_at = datetime(node.updated_at), n += node.metadata RETURN count(*) AS changed",json!({"node":node,"tenant":self.tenant})).map(|count|count>0)
    }
    /// Prepare all nodes before one implicit UNWIND transaction. Invalid nodes are
    /// reported instead of silently discarded as in the upstream batch helper.
    pub fn add_nodes_batch(&self, nodes: &[Value]) -> Result<u64, String> {
        self.add_nodes_batch_scoped(nodes, &Map::new())
    }
    pub fn add_nodes_batch_scoped(
        &self,
        nodes: &[Value],
        scope: &Map<String, Value>,
    ) -> Result<u64, String> {
        if nodes.is_empty() {
            return Ok(0);
        }
        if nodes.len() > 10000 {
            return Err("too many Neo4j batch nodes".into());
        }
        let now = chrono::Utc::now()
            .naive_utc()
            .format("%Y-%m-%dT%H:%M:%S%.6f")
            .to_string();
        let mut ids = HashSet::new();
        let mut prepared = Vec::new();
        for node in nodes {
            let id = node["id"].as_str().ok_or("Neo4j batch ID must be text")?;
            if !ids.insert(id) {
                return Err("duplicate Neo4j batch node ID".into());
            }
            let memory = node["memory"]
                .as_str()
                .ok_or("Neo4j batch memory must be text")?;
            let empty = Map::new();
            let metadata = match node.get("metadata") {
                None => &empty,
                Some(value) => value
                    .as_object()
                    .ok_or("Neo4j batch metadata must be an object")?,
            };
            if scope.iter().any(|(k, v)| metadata.get(k) != Some(v)) {
                return Err("batch node outside immutable Cube scope".into());
            }
            prepared.push(prepare_node(
                id,
                memory,
                metadata,
                &self.tenant,
                &now,
                false,
            )?);
        }
        if scope.is_empty() {
            return self.changed("UNWIND $nodes AS node MERGE (n:Memory {id: node.id, user_name: $tenant}) SET n.memory = node.memory, n.created_at = datetime(node.created_at), n.updated_at = datetime(node.updated_at), n += node.metadata RETURN count(*) AS changed",json!({"nodes":prepared,"tenant":self.tenant}));
        }
        let scope_pattern = scope
            .keys()
            .map(|key| identifier(key).map(|key| format!(", {key}: $cube_scope.{key}")))
            .collect::<Result<Vec<_>, _>>()?
            .join("");
        let changed=self.changed(&format!("WITH $nodes AS batch WHERE none(node IN batch WHERE EXISTS {{MATCH (existing:Memory {{id:node.id,user_name:$tenant}}) WHERE any(k IN keys($cube_scope) WHERE existing[k] IS NULL OR existing[k]<>$cube_scope[k])}}) UNWIND batch AS node MERGE (n:Memory {{id:node.id,user_name:$tenant{scope_pattern}}}) SET n.memory=node.memory,n.created_at=datetime(node.created_at),n.updated_at=datetime(node.updated_at),n += node.metadata RETURN count(*) AS changed"),json!({"nodes":prepared,"tenant":self.tenant,"cube_scope":scope}))?;
        if changed != nodes.len() as u64 {
            return Err("batch rejected: existing ID belongs to another Cube".into());
        }
        Ok(changed)
    }
    /// Validate complete source snapshots and commit nodes/relations in one write transaction.
    /// A source write lock is acquired before comparison, preventing model-wait races.
    pub fn apply_derived_plan(
        &self,
        nodes: &[Value],
        edges: &[(String, String, String)],
        sources: &[Value],
    ) -> Result<(u64, u64), String> {
        if sources.is_empty()
            || sources.len() > 10000
            || nodes.len() > 10000
            || edges.len() > 100000
        {
            return Err("invalid derived plan size".into());
        }
        let mut source_ids = HashSet::new();
        for source in sources {
            let id = source["id"].as_str().ok_or("source snapshot ID missing")?;
            validate_id(id)?;
            if source["user_name"] != self.tenant || !source_ids.insert(id.to_owned()) {
                return Err("invalid source snapshot ownership or duplicate".into());
            }
        }
        for key in ["user_id", "mem_cube_id"] {
            if sources
                .iter()
                .any(|source| source.get(key) != sources[0].get(key))
            {
                return Err("derived plan crosses Cube scope".into());
            }
        }
        let now = chrono::Utc::now()
            .naive_utc()
            .format("%Y-%m-%dT%H:%M:%S%.6f")
            .to_string();
        let mut allowed = source_ids.clone();
        let mut prepared = Vec::new();
        for node in nodes {
            let id = node["id"].as_str().ok_or("derived node ID missing")?;
            validate_id(id)?;
            if !allowed.insert(id.to_owned()) {
                return Err("derived node ID collides with source or another derived node".into());
            }
            let mut metadata = node["metadata"]
                .as_object()
                .ok_or("derived metadata missing")?
                .clone();
            for key in ["user_id", "mem_cube_id"] {
                if let Some(value) = sources[0].get(key) {
                    if sources.iter().any(|source| source.get(key) != Some(value))
                        || metadata.get(key).is_some_and(|v| v != value)
                    {
                        return Err("derived plan crosses Cube scope".into());
                    }
                    metadata.insert(key.into(), value.clone());
                } else if metadata.contains_key(key) {
                    return Err("derived plan introduces an unrelated Cube scope".into());
                }
            }
            prepared.push(prepare_node(
                id,
                node["memory"].as_str().ok_or("derived memory missing")?,
                &metadata,
                &self.tenant,
                &now,
                false,
            )?);
        }
        let mut links = Vec::new();
        for (source, target, kind) in edges {
            if !allowed.contains(source)
                || !allowed.contains(target)
                || !matches!(kind.as_str(), "PARENT" | "RELATED" | "FOLLOWING")
            {
                return Err("derived edge outside source plan".into());
            }
            links.push(json!({"source":source,"target":target,"kind":kind}));
        }
        // Native dates are returned as ISO strings by Query API. Only these two
        // properties are stored as temporal values by prepare_node.
        use sha2::{Digest, Sha256};
        let receipt = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&json!([self.tenant, nodes, edges, sources]))
                    .map_err(|e| e.to_string())?
            )
        );
        let statement = "UNWIND $sources AS expected MATCH (n:Memory {id:expected.id,user_name:$tenant}) WITH expected,n ORDER BY n.id SET n.id=n.id WITH collect({expected:expected,node:n}) AS checked WHERE size(checked)=size($sources) AND all(pair IN checked WHERE size(keys(pair.node))=size(keys(pair.expected)) AND all(k IN keys(pair.expected) WHERE CASE WHEN k IN ['created_at','updated_at'] THEN toString(pair.node[k])=toString(datetime(pair.expected[k])) ELSE pair.node[k]=pair.expected[k] END)) AND none(node IN $nodes WHERE EXISTS {MATCH (existing:Memory {id:node.id,user_name:$tenant})}) FOREACH (node IN $nodes | CREATE (derived:Memory) SET derived=node.metadata, derived.id=node.id, derived.user_name=$tenant, derived.memory=node.memory, derived.created_at=datetime(node.created_at), derived.updated_at=datetime(node.updated_at)) WITH checked CALL { UNWIND $edges AS edge MATCH (a:Memory {id:edge.source,user_name:$tenant}),(b:Memory {id:edge.target,user_name:$tenant}) FOREACH (_ IN CASE WHEN edge.kind='PARENT' THEN [1] ELSE [] END | MERGE (a)-[:PARENT]->(b)) FOREACH (_ IN CASE WHEN edge.kind='RELATED' THEN [1] ELSE [] END | MERGE (a)-[:RELATED]->(b)) FOREACH (_ IN CASE WHEN edge.kind='FOLLOWING' THEN [1] ELSE [] END | MERGE (a)-[:FOLLOWING]->(b)) RETURN count(*) AS linked } WITH linked MERGE (receipt:MemOSDerivedPlan {id:$receipt,user_name:$tenant}) SET receipt.written=size($nodes), receipt.linked=linked, receipt.source_ids=[source IN $sources | source.id] RETURN size($nodes) AS written, linked";
        let rows = self.client.query(
            statement,
            json!({"tenant":self.tenant,"sources":sources,"nodes":prepared,"edges":links,"receipt":receipt})
                .as_object()
                .unwrap(),
            false,
        )?;
        if rows.is_empty() {
            // A lost ACK can replay a committed immutable plan. A receipt is
            // written in the same transaction, so it cannot bless a partial write.
            let committed=self.client.query("MATCH (r:MemOSDerivedPlan {id:$receipt,user_name:$tenant}) RETURN r.written AS written,r.linked AS linked",json!({"receipt":receipt,"tenant":self.tenant}).as_object().unwrap(),true)?;
            if committed.len() == 1
                && committed[0]["written"].as_u64() == Some(nodes.len() as u64)
                && committed[0]["linked"].as_u64() == Some(edges.len() as u64)
            {
                return Ok((nodes.len() as u64, edges.len() as u64));
            }
        }
        if rows.len() != 1 {
            return Err(
                "derived plan rejected: a source changed or disappeared, or derived ID exists"
                    .into(),
            );
        }
        let written = rows[0]["written"]
            .as_u64()
            .ok_or("derived write count missing")?;
        let linked = rows[0]["linked"]
            .as_u64()
            .ok_or("derived link count missing")?;
        if written != nodes.len() as u64 || linked != edges.len() as u64 {
            return Err("derived transaction count mismatch".into());
        }
        Ok((written, linked))
    }
    fn changed(&self, statement: &str, parameters: Value) -> Result<u64, String> {
        let rows = self.client.query(
            statement,
            parameters
                .as_object()
                .ok_or("invalid Neo4j write parameters")?,
            false,
        )?;
        if rows.len() != 1 {
            return Err("Neo4j mutation count missing".into());
        }
        rows[0]
            .get("changed")
            .and_then(Value::as_u64)
            .ok_or_else(|| "invalid Neo4j mutation count".into())
    }
    pub fn update_node(&self, id: &str, fields: &Map<String, Value>) -> Result<bool, String> {
        self.update_node_scoped(id, fields, &Map::new())
    }
    pub fn update_node_scoped(
        &self,
        id: &str,
        fields: &Map<String, Value>,
        scope: &Map<String, Value>,
    ) -> Result<bool, String> {
        validate_id(id)?;
        if scope
            .iter()
            .any(|(key, value)| fields.get(key).is_some_and(|incoming| incoming != value))
        {
            return Err("Neo4j update cannot change immutable record scope".into());
        }
        if fields
            .get("id")
            .is_some_and(|value| value.as_str() != Some(id))
            || fields
                .get("user_name")
                .is_some_and(|value| value.as_str() != Some(self.tenant.as_str()))
        {
            return Err("Neo4j update cannot change node identity or tenant".into());
        }
        let mut fields = fields.clone();
        fields.remove("id");
        fields.remove("user_name");
        let mut parameters = json!({"id":id,"tenant":self.tenant})
            .as_object()
            .unwrap()
            .clone();
        let mut clauses = Vec::new();
        for name in ["created_at", "updated_at"] {
            if let Some(value) = fields.remove(name) {
                if !value.is_string() && !value.is_null() {
                    return Err("invalid Neo4j datetime value".into());
                }
                clauses.push(format!("n.{name} = datetime(${name})"));
                parameters.insert(name.into(), value);
            }
        }
        clauses.push("n += $fields".into());
        parameters.insert("fields".into(), fields.into());
        let mut predicates = vec!["n.user_name = $tenant".into()];
        if !scope.is_empty() {
            query_predicates(
                &mut predicates,
                &mut parameters,
                None,
                None,
                None,
                Some(&Value::Object(scope.clone())),
            )?;
        }
        let statement = format!(
            "MATCH (n:Memory {{id: $id}}) WHERE {} SET {} RETURN count(*) AS changed",
            predicates.join(" AND "),
            clauses.join(", ")
        );
        self.changed(&statement, parameters.into())
            .map(|count| count > 0)
    }
    pub fn delete_node(&self, id: &str) -> Result<bool, String> {
        self.delete_nodes(&[id.to_owned()]).map(|count| count > 0)
    }
    pub fn add_edge(&self, source: &str, target: &str, kind: &str) -> Result<bool, String> {
        self.mutate_edge(source, target, kind, false)
    }
    pub fn delete_edge(&self, source: &str, target: &str, kind: &str) -> Result<bool, String> {
        self.mutate_edge(source, target, kind, true)
    }
    pub fn mutate_edge_scoped(
        &self,
        source: &str,
        target: &str,
        kind: &str,
        delete: bool,
        scope: &Map<String, Value>,
    ) -> Result<bool, String> {
        validate_id(source)?;
        validate_id(target)?;
        let kind = identifier(kind)?;
        let prefix = if delete {
            format!("MATCH (a:Memory {{id:$source}})-[r:{kind}]->(b:Memory {{id:$target}})")
        } else {
            "MATCH (a:Memory {id:$source}),(b:Memory {id:$target})".into()
        };
        let mutation = if delete {
            "DELETE r".into()
        } else {
            format!("MERGE (a)-[:{kind}]->(b)")
        };
        self.changed(&format!("{prefix} WHERE a.user_name=$tenant AND b.user_name=$tenant AND all(k IN keys($cube_scope) WHERE a[k]=$cube_scope[k] AND b[k]=$cube_scope[k]) {mutation} RETURN count(*) AS changed"),json!({"tenant":self.tenant,"source":source,"target":target,"cube_scope":scope})).map(|n|n>0)
    }
    fn mutate_edge(
        &self,
        source: &str,
        target: &str,
        kind: &str,
        delete: bool,
    ) -> Result<bool, String> {
        validate_id(source)?;
        validate_id(target)?;
        let kind = identifier(kind)?;
        let statement = if delete {
            format!(
                "MATCH (a:Memory {{id: $source}})-[r:{kind}]->(b:Memory {{id: $target}}) WHERE a.user_name = $tenant AND b.user_name = $tenant DELETE r RETURN count(*) AS changed"
            )
        } else {
            format!(
                "MATCH (a:Memory {{id: $source}}), (b:Memory {{id: $target}}) WHERE a.user_name = $tenant AND b.user_name = $tenant MERGE (a)-[r:{kind}]->(b) RETURN count(*) AS changed"
            )
        };
        self.changed(
            &statement,
            json!({"source":source,"target":target,"tenant":self.tenant}),
        )
        .map(|count| count > 0)
    }
    pub fn new(client: Neo4jHttp, tenant: String) -> Result<Self, String> {
        if tenant.trim().is_empty() || tenant.chars().any(char::is_control) {
            return Err("invalid Neo4j tenant".into());
        }
        Ok(Self { client, tenant })
    }
    pub fn tenant(&self) -> &str {
        &self.tenant
    }
    pub fn ids_by_metadata(
        &self,
        filters: &[Value],
        status: Option<&str>,
    ) -> Result<Vec<String>, String> {
        let (statement, parameters) = metadata_query(&self.tenant, filters, status)?;
        self.client
            .query(&statement, &parameters, true)?
            .into_iter()
            .map(|row| {
                row.get("id")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .ok_or_else(|| "Neo4j node ID missing".into())
            })
            .collect()
    }
    pub fn get_nodes(&self, ids: &[String], include_embedding: bool) -> Result<Vec<Value>, String> {
        self.get_nodes_scoped(ids, include_embedding, &Map::new())
    }
    pub fn get_nodes_scoped(
        &self,
        ids: &[String],
        include_embedding: bool,
        scope: &Map<String, Value>,
    ) -> Result<Vec<Value>, String> {
        self.get_nodes_scoped_internal(ids, include_embedding, scope, false)
    }
    /// Returns raw properties alongside each parsed input, captured by the same read.
    pub fn get_nodes_with_snapshots(
        &self,
        ids: &[String],
        scope: &Map<String, Value>,
    ) -> Result<Vec<Value>, String> {
        self.get_nodes_scoped_internal(ids, true, scope, true)
    }
    fn get_nodes_scoped_internal(
        &self,
        ids: &[String],
        include_embedding: bool,
        scope: &Map<String, Value>,
        snapshot: bool,
    ) -> Result<Vec<Value>, String> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        if ids.len() > 10000
            || ids
                .iter()
                .any(|id| id.is_empty() || id.chars().any(char::is_control))
        {
            return Err("invalid Neo4j node IDs".into());
        }
        let mut parameters = json!({"tenant":self.tenant,"ids":ids})
            .as_object()
            .unwrap()
            .clone();
        let mut clauses = vec!["n.user_name = $tenant".into(), "n.id IN $ids".into()];
        if !scope.is_empty() {
            query_predicates(
                &mut clauses,
                &mut parameters,
                None,
                None,
                None,
                Some(&Value::Object(scope.clone())),
            )?;
        }
        let rows = self.client.query(
            &format!(
                "MATCH (n:Memory) WHERE {} RETURN properties(n) AS node",
                clauses.join(" AND ")
            ),
            &parameters,
            true,
        )?;
        let wanted = ids.iter().map(String::as_str).collect::<HashSet<_>>();
        let mut output = Vec::new();
        for row in rows {
            let properties = row
                .get("node")
                .and_then(Value::as_object)
                .ok_or("Neo4j node properties missing")?;
            if properties.get("user_name").and_then(Value::as_str) != Some(self.tenant.as_str())
                || scope
                    .iter()
                    .any(|(key, value)| properties.get(key) != Some(value))
                || !properties
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| wanted.contains(id))
            {
                return Err("Neo4j returned node outside requested scope".into());
            }
            let mut parsed = parse_node(properties, include_embedding)?;
            if snapshot {
                parsed["_source_snapshot"] = Value::Object(properties.clone());
            }
            output.push(parsed);
        }
        Ok(output)
    }
}
/// Prepare the original single/batch Neo4j metadata pipeline with a fixed clock.
pub fn prepare_node(
    id: &str,
    memory: &str,
    metadata: &Map<String, Value>,
    tenant: &str,
    now: &str,
    single: bool,
) -> Result<Value, String> {
    validate_id(id)?;
    let mut metadata = metadata.clone();
    metadata.insert("user_name".into(), tenant.into());
    metadata.entry("created_at").or_insert(now.into());
    metadata.entry("updated_at").or_insert(now.into());
    if let Some(Value::Array(embedding)) = metadata.get_mut("embedding") {
        for value in embedding {
            let number = match &*value {
                Value::String(s) => s.parse::<f64>().ok(),
                Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
                value => value.as_f64(),
            }
            .filter(|n| n.is_finite())
            .ok_or("invalid Neo4j embedding coordinate")?;
            *value = json!(number);
        }
    }
    serialize_sources(&mut metadata)?;
    if metadata.get("info").is_some_and(Value::is_object) {
        let info = metadata.remove("info").unwrap();
        for (key, value) in info.as_object().unwrap() {
            metadata.entry(key.clone()).or_insert(value.clone());
        }
    }
    if single {
        for value in metadata.values_mut() {
            *value = sanitize_value(value);
        }
    }
    metadata.entry("delete_time").or_insert(json!(""));
    metadata.entry("delete_record_id").or_insert(json!(""));
    let created = metadata.remove("created_at").unwrap();
    let updated = metadata.remove("updated_at").unwrap();
    serialize_sources(&mut metadata)?;
    // Canonical identity must not be replaced by metadata or flattened info.
    metadata.remove("id");
    metadata.remove("memory");
    metadata.insert("user_name".into(), tenant.into());
    Ok(
        json!({"id":id,"memory":memory,"created_at":created,"updated_at":updated,"metadata":metadata}),
    )
}
fn serialize_sources(metadata: &mut Map<String, Value>) -> Result<(), String> {
    if let Some(value) = metadata.get_mut("sources") {
        if value.is_null() || value.as_array().is_some_and(Vec::is_empty) {
            return Ok(());
        }
        for source in value
            .as_array_mut()
            .ok_or("Neo4j sources must be an array")?
        {
            *source = python_json(source, true, false).into();
        }
    }
    Ok(())
}
fn python_scalar(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        Value::Bool(b) => {
            if *b {
                "True".into()
            } else {
                "False".into()
            }
        }
        Value::Number(number) => python_number(number),
        _ => value.to_string(),
    }
}
fn python_number(number: &serde_json::Number) -> String {
    if !number.is_f64() {
        return number.to_string();
    }
    let text = format!("{:?}", number.as_f64().unwrap());
    if let Some((mantissa, exponent)) = text.split_once('e') {
        let exponent: i32 = exponent.parse().unwrap();
        format!("{mantissa}e{exponent:+03}")
    } else {
        text
    }
}
fn sanitize_value(value: &Value) -> Value {
    match value {
        Value::Object(_) => python_json(value, false, true).into(),
        Value::Array(values) if values.iter().any(|v| v.is_object() || v.is_array()) => values
            .iter()
            .map(|v| {
                if v.is_object() || v.is_array() {
                    python_json(v, false, false).into()
                } else {
                    python_scalar(v).into()
                }
            })
            .collect::<Vec<Value>>()
            .into(),
        _ => value.clone(),
    }
}
fn python_json(value: &Value, ascii: bool, sort: bool) -> String {
    match value {
        Value::String(s) => {
            let encoded = serde_json::to_string(s).unwrap();
            if !ascii {
                return encoded;
            }
            let mut output = String::new();
            for c in encoded.chars() {
                if c.is_ascii() {
                    output.push(c);
                } else {
                    for word in c.encode_utf16(&mut [0; 2]) {
                        output.push_str(&format!("\\u{word:04x}"));
                    }
                }
            }
            output
        }
        Value::Array(values) => format!(
            "[{}]",
            values
                .iter()
                .map(|v| python_json(v, ascii, sort))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Object(values) => {
            let mut keys = values.keys().collect::<Vec<_>>();
            if sort {
                keys.sort();
            }
            format!(
                "{{{}}}",
                keys.into_iter()
                    .map(|key| format!(
                        "{}: {}",
                        python_json(&json!(key), ascii, sort),
                        python_json(&values[key], ascii, sort)
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
        Value::Number(number) => python_number(number),
        _ => value.to_string(),
    }
}
fn vector_return_fields(
    query: &mut String,
    options: &VectorResultOptions,
) -> Result<Vec<String>, String> {
    if options.threshold.is_some_and(|t| !t.is_finite()) || options.return_fields.len() > 1000 {
        return Err("invalid Neo4j vector result options".into());
    }
    let mut fields = Vec::new();
    for field in &options.return_fields {
        // Same ASCII property-name grammar as BaseGraphDB._validate_return_fields.
        let mut bytes = field.bytes();
        let valid = bytes
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
            && bytes.all(|c| c.is_ascii_alphanumeric() || c == b'_');
        if valid && field != "id" && field != "score" && !fields.contains(field) {
            fields.push(field.clone());
        }
    }
    if !fields.is_empty() {
        let projection = fields
            .iter()
            .map(|f| format!("n.`{f}` AS `{f}`"))
            .collect::<Vec<_>>()
            .join(", ");
        *query = query.replacen(
            "RETURN n.id AS id, score ORDER BY",
            &format!("RETURN n.id AS id, score, {projection} ORDER BY"),
            1,
        );
    }
    Ok(fields)
}
pub fn vector_query(
    tenant: &str,
    vector: &[f64],
    top_k: usize,
    scope: Option<&str>,
    status: Option<&str>,
    priority: Option<&Value>,
    filter: Option<&Value>,
) -> Result<(String, Map<String, Value>), String> {
    if vector.is_empty()
        || vector.len() > 65536
        || vector.iter().any(|v| !v.is_finite())
        || top_k > 10000
    {
        return Err("invalid Neo4j vector query".into());
    }
    let mut parameters = json!({"tenant":tenant,"embedding":vector,"top_k":top_k})
        .as_object()
        .unwrap()
        .clone();
    let mut clauses = vec![
        "n.user_name = $tenant".to_owned(),
        "n.embedding IS NOT NULL".into(),
    ];
    query_predicates(
        &mut clauses,
        &mut parameters,
        scope,
        status,
        priority,
        filter,
    )?;
    Ok((
        format!(
            "MATCH (n:Memory) WHERE {} WITH n, vector.similarity.cosine(n.embedding, $embedding) AS score RETURN n.id AS id, score ORDER BY score DESC LIMIT $top_k",
            clauses.join(" AND ")
        ),
        parameters,
    ))
}
fn query_predicates(
    clauses: &mut Vec<String>,
    parameters: &mut Map<String, Value>,
    scope: Option<&str>,
    status: Option<&str>,
    priority: Option<&Value>,
    filter: Option<&Value>,
) -> Result<(), String> {
    for (name, value) in [("memory_type", scope), ("status", status)] {
        if let Some(value) = value.filter(|v| !v.is_empty()) {
            clauses.push(format!("n.{name} = ${name}"));
            parameters.insert(name.into(), value.into());
        }
    }
    if let Some(priority) = priority.filter(|v| !v.is_null()) {
        for (key, value) in priority
            .as_object()
            .ok_or("Neo4j priority must be an object")?
        {
            let parameter = format!("priority{}", parameters.len());
            clauses.push(format!("n.{} = ${parameter}", identifier(key)?));
            parameters.insert(parameter, value.clone());
        }
    }
    if let Some(filter) = filter.filter(|v| !v.is_null()) {
        let expression = compile_vector_filter(filter, parameters, 0)?;
        if !expression.is_empty() {
            clauses.push(expression);
        }
    }
    Ok(())
}
/// Keep nested immutable owner/Cube constraints outside user-supplied disjunctions.
fn compile_vector_filter(
    filter: &Value,
    parameters: &mut Map<String, Value>,
    depth: usize,
) -> Result<String, String> {
    if depth > 16 {
        return Err("Neo4j filter nesting exceeds limit".into());
    }
    let object = filter.as_object().ok_or("Neo4j filter must be an object")?;
    if object.len() > 128 {
        return Err("Neo4j filter has too many fields".into());
    }
    let mut parts = Vec::new();
    for (key, value) in object {
        if matches!(key.as_str(), "and" | "or") {
            let children = value
                .as_array()
                .filter(|children| children.len() <= 128)
                .ok_or("Neo4j logical filter must be a bounded list")?;
            if children.is_empty() {
                parts.push(if key == "and" { "true" } else { "false" }.into());
                continue;
            }
            let mut groups = Vec::new();
            for child in children {
                let expression = compile_vector_filter(child, parameters, depth + 1)?;
                groups.push(if expression.is_empty() {
                    "true".into()
                } else {
                    format!("({expression})")
                });
            }
            parts.push(format!(
                "({})",
                groups.join(if key == "and" { " AND " } else { " OR " })
            ));
            continue;
        }
        let field = format!("n.{}", identifier(key)?);
        let operators = if let Some(ops) = value.as_object() {
            ops.iter()
                .map(|(op, value)| (op.as_str(), value))
                .collect::<Vec<_>>()
        } else {
            vec![("eq", value)]
        };
        if operators.is_empty() {
            return Err("Neo4j filter comparison must not be empty".into());
        }
        for (op, value) in operators {
            let parameter = format!("filter{}", parameters.len());
            let rhs = format!("${parameter}");
            let expression = match op {
                "eq" => format!("{field} = {rhs}"),
                "gt" | "lt" | "gte" | "lte" => {
                    let operator = match op {
                        "gt" => ">",
                        "lt" => "<",
                        "gte" => ">=",
                        _ => "<=",
                    };
                    if key.ends_with("_at") {
                        format!("datetime({field}) {operator} datetime({rhs})")
                    } else {
                        format!("{field} {operator} {rhs}")
                    }
                }
                "contains" => format!("{rhs} IN {field}"),
                "in" if value.is_array() => format!("{field} IN {rhs}"),
                "like" => format!("{field} CONTAINS {rhs}"),
                _ => return Err("unsupported Neo4j vector filter operator".into()),
            };
            parameters.insert(parameter, value.clone());
            parts.push(expression);
        }
    }
    Ok(parts.join(" AND "))
}
pub fn edge_query(id: &str, kind: &str, direction: &str) -> Result<String, String> {
    validate_id(id)?;
    let kind = if kind == "ANY" {
        String::new()
    } else {
        format!(":{}", identifier(kind)?)
    };
    let (pattern, condition) = match direction {
        "OUTGOING" => (format!("(a:Memory)-[r{kind}]->(b:Memory)"), "a.id = $id"),
        "INCOMING" => (format!("(a:Memory)<-[r{kind}]-(b:Memory)"), "a.id = $id"),
        "ANY" => (
            format!("(a:Memory)-[r{kind}]-(b:Memory)"),
            "(a.id = $id OR b.id = $id)",
        ),
        _ => return Err("invalid Neo4j edge direction".into()),
    };
    Ok(format!(
        "MATCH {pattern} WHERE {condition} AND a.user_name = $tenant AND b.user_name = $tenant RETURN a.id AS from_id, b.id AS to_id, type(r) AS type"
    ))
}
fn validate_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > 4096 || id.chars().any(char::is_control) {
        Err("invalid Neo4j node ID".into())
    } else {
        Ok(())
    }
}
fn identifier(value: &str) -> Result<String, String> {
    if value.is_empty() || value.len() > 1024 || value.chars().any(char::is_control) {
        return Err("invalid Neo4j identifier".into());
    }
    Ok(format!("`{}`", value.replace('`', "``")))
}
pub fn metadata_query(
    tenant: &str,
    filters: &[Value],
    status: Option<&str>,
) -> Result<(String, Map<String, Value>), String> {
    if filters.len() > 1000 {
        return Err("too many Neo4j metadata filters".into());
    }
    let mut clauses = vec!["n.user_name = $tenant".to_owned()];
    let mut parameters = json!({"tenant":tenant}).as_object().unwrap().clone();
    if let Some(status) = status {
        clauses.push("n.status = $status".into());
        parameters.insert("status".into(), status.into());
    }
    for (i, filter) in filters.iter().enumerate() {
        let field = filter["field"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control))
            .ok_or("invalid Neo4j metadata field")?;
        let field = format!("n.`{}`", field.replace('`', "``"));
        let parameter = format!("value{i}");
        let value = filter.get("value").ok_or("Neo4j metadata value missing")?;
        let op = match filter.get("op") {
            None => "=",
            Some(Value::String(op)) => op.as_str(),
            _ => return Err("invalid Neo4j metadata operator".into()),
        };
        let clause = match op {
            "=" => format!("{field} = ${parameter}"),
            "in" | "contains" if !value.is_array() => {
                return Err("Neo4j membership value must be an array".into());
            }
            "in" => format!("{field} IN ${parameter}"),
            "contains" => format!("ANY(x IN ${parameter} WHERE x IN {field})"),
            "starts_with" => format!("{field} STARTS WITH ${parameter}"),
            "ends_with" => format!("{field} ENDS WITH ${parameter}"),
            op @ (">" | ">=" | "<" | "<=") => format!("{field} {op} ${parameter}"),
            _ => return Err("unsupported Neo4j metadata operator".into()),
        };
        parameters.insert(parameter, value.clone());
        clauses.push(clause);
    }
    Ok((
        format!(
            "MATCH (n:Memory) WHERE {} RETURN n.id AS id",
            clauses.join(" AND ")
        ),
        parameters,
    ))
}
pub fn parse_node(
    properties: &Map<String, Value>,
    include_embedding: bool,
) -> Result<Value, String> {
    let mut node = properties.clone();
    let id = node.remove("id").ok_or("Neo4j node ID missing")?;
    let memory = node.remove("memory").unwrap_or(json!(""));
    node.remove("user_name");
    if !include_embedding {
        node.remove("embedding");
    }
    if let Some(sources) = node.get_mut("sources").and_then(Value::as_array_mut) {
        for source in sources {
            let Some(text) = source
                .as_str()
                .filter(|s| s.starts_with('{') && s.ends_with('}'))
            else {
                break;
            };
            *source = serde_json::from_str(text).map_err(|_| "invalid Neo4j serialized source")?;
        }
    }
    Ok(json!({"id":id,"memory":memory,"metadata":node}))
}
impl Neo4jHttp {
    pub fn new(
        endpoint: &str,
        database: &str,
        user: String,
        password: String,
        guard: NetworkGuard,
        timeout: Duration,
    ) -> Result<Self, String> {
        let mut endpoint =
            reqwest::Url::parse(endpoint).map_err(|_| "invalid Neo4j HTTP endpoint")?;
        if !matches!(endpoint.scheme(), "http" | "https")
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
            || database.is_empty()
            || database.chars().any(char::is_control)
            || user.is_empty()
            || timeout.is_zero()
        {
            return Err("invalid Neo4j HTTP configuration".into());
        }
        endpoint
            .path_segments_mut()
            .map_err(|_| "invalid Neo4j base URL")?
            .pop_if_empty()
            .push("db")
            .push(database)
            .push("query")
            .push("v2");
        guard
            .check_url(endpoint.as_str())
            .map_err(|e| e.to_string())?;
        Ok(Self {
            endpoint,
            user,
            password,
            guard,
            timeout,
        })
    }
    pub fn query(
        &self,
        statement: &str,
        parameters: &Map<String, Value>,
        read_only: bool,
    ) -> Result<Vec<Map<String, Value>>, String> {
        if statement.trim().is_empty() || statement.len() > 1024 * 1024 {
            return Err("invalid Neo4j statement length".into());
        }
        self.guard
            .check_url(self.endpoint.as_str())
            .map_err(|e| e.to_string())?;
        let mut builder = reqwest::blocking::Client::builder()
            .timeout(self.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy();
        if let Some(proxy) = self.guard.proxy_for(self.endpoint.as_str()) {
            builder = builder.proxy(reqwest::Proxy::all(proxy).map_err(|_| "invalid Neo4j proxy")?);
        }
        let client = builder
            .build()
            .map_err(|_| "Neo4j HTTP initialization failed")?;
        let response=client.post(self.endpoint.clone()).basic_auth(&self.user,Some(&self.password)).header("Accept","application/json").json(&json!({"statement":statement,"parameters":parameters,"accessMode":if read_only{"Read"}else{"Write"}})).send().map_err(|_|"Neo4j HTTP request failed")?;
        if !response.status().is_success() {
            return Err(format!(
                "Neo4j returned HTTP {}",
                response.status().as_u16()
            ));
        }
        const MAX_BODY: u64 = 16 * 1024 * 1024;
        if response.content_length().is_some_and(|n| n > MAX_BODY) {
            return Err("Neo4j response exceeds limit".into());
        }
        let mut bytes = Vec::new();
        response
            .take(MAX_BODY + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "Neo4j response read failed")?;
        if bytes.len() as u64 > MAX_BODY {
            return Err("Neo4j response exceeds limit".into());
        }
        let body: Value =
            serde_json::from_slice(&bytes).map_err(|_| "invalid Neo4j response JSON")?;
        #[cfg(test)]
        if body["errors"]
            .as_array()
            .is_some_and(|errors| !errors.is_empty())
        {
            eprintln!("Neo4j test query errors: {}", body["errors"]);
        }
        decode(&body)
    }
}
pub fn decode(body: &Value) -> Result<Vec<Map<String, Value>>, String> {
    if let Some(errors) = body.get("errors") {
        if !errors
            .as_array()
            .ok_or("invalid Neo4j error envelope")?
            .is_empty()
        {
            return Err("Neo4j query failed".into());
        }
    }
    let fields = body["data"]["fields"]
        .as_array()
        .ok_or("Neo4j result fields missing")?;
    let names = fields
        .iter()
        .map(|value| value.as_str().ok_or("invalid Neo4j result field"))
        .collect::<Result<Vec<_>, _>>()?;
    if names.iter().collect::<HashSet<_>>().len() != names.len() {
        return Err("duplicate Neo4j result fields".into());
    }
    body["data"]["values"]
        .as_array()
        .ok_or("Neo4j result rows missing")?
        .iter()
        .map(|value| {
            let row = value.as_array().ok_or("invalid Neo4j result row")?;
            if row.len() != names.len() {
                return Err("Neo4j result column count mismatch".into());
            }
            Ok(names
                .iter()
                .zip(row)
                .map(|(name, value)| ((*name).into(), value.clone()))
                .collect())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cube_reads_mutations_and_batch_upserts_bind_fixed_scope_in_database_queries() {
        let scope = json!({"user_id":"alice","mem_cube_id":"one"});
        for operation in [
            "children", "edges", "subgraph", "count", "clear", "link", "batch",
        ] {
            let response = match operation {
                "count" => json!({"data":{"fields":["count"],"values":[[0]]}}),
                "clear" | "link" | "batch" => json!({"data":{"fields":["changed"],"values":[[0]]}}),
                _ => json!({"data":{"fields":[],"values":[]}}),
            };
            let (endpoint, server) = crate::memos_qdrant::tests::server(response);
            let graph = TenantGraph::new(
                Neo4jHttp::new(
                    &endpoint,
                    "neo4j",
                    "u".into(),
                    "p".into(),
                    NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                        .with_loopback_for_tests(),
                    Duration::from_secs(3),
                )
                .unwrap(),
                "tenant".into(),
            )
            .unwrap();
            let scope = scope.as_object().unwrap();
            match operation {
                "children" => {
                    graph.get_children_scoped("id", scope).unwrap();
                }
                "edges" => {
                    graph.get_edges_scoped("id", "ANY", "ANY", scope).unwrap();
                }
                "subgraph" => {
                    graph.get_subgraph_scoped("id", 3, None, scope).unwrap();
                }
                "count" => {
                    graph
                        .get_memory_count_scoped("LongTermMemory", scope)
                        .unwrap();
                }
                "clear" => {
                    graph.clear_scoped(scope).unwrap();
                }
                "link" => {
                    graph
                        .mutate_edge_scoped("a", "b", "RELATED", false, scope)
                        .unwrap();
                }
                "batch" => {
                    assert!(graph.add_nodes_batch_scoped(&[json!({"id":"new","memory":"value","metadata":{"user_id":"alice","mem_cube_id":"one"}})],scope).unwrap_err().contains("another Cube"));
                }
                _ => unreachable!(),
            }
            let raw = server.join().unwrap();
            let body: Value = serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert_eq!(
                body["parameters"]["cube_scope"],
                json!(scope),
                "{operation}"
            );
            let statement = body["statement"].as_str().unwrap();
            assert!(statement.contains("$cube_scope"));
            match operation {
                "children" => {
                    assert!(statement.contains("p[k]=$cube_scope[k] AND c[k]=$cube_scope[k]"))
                }
                "edges" | "link" => {
                    assert!(statement.contains("a[k]=$cube_scope[k] AND b[k]=$cube_scope[k]"))
                }
                "subgraph" => assert!(statement.contains("node[k]=$cube_scope[k]")),
                "batch" => {
                    assert!(
                        statement.contains("existing[k] IS NULL OR existing[k]<>$cube_scope[k]")
                    );
                    assert!(statement.contains("`mem_cube_id`: $cube_scope.`mem_cube_id`"));
                }
                _ => {}
            }
        }
    }
    #[test]
    fn derived_plans_reject_cross_cube_inputs_before_any_network_write() {
        let graph = TenantGraph::new(
            Neo4jHttp::new(
                "http://127.0.0.1:9",
                "neo4j",
                "u".into(),
                "p".into(),
                NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                    .with_loopback_for_tests(),
                Duration::from_millis(100),
            )
            .unwrap(),
            "tenant".into(),
        )
        .unwrap();
        let source = json!({"id":"a","user_name":"tenant","mem_cube_id":"one"});
        let other = json!({"id":"b","user_name":"tenant","mem_cube_id":"two"});
        let node = json!({"id":"new","memory":"derived","metadata":{}});
        assert!(
            graph
                .apply_derived_plan(&[node.clone()], &[], &[source.clone(), other])
                .unwrap_err()
                .contains("crosses Cube")
        );
        let spoofed = json!({"id":"new","memory":"derived","metadata":{"mem_cube_id":"two"}});
        assert!(
            graph
                .apply_derived_plan(&[spoofed], &[], &[source.clone()])
                .unwrap_err()
                .contains("crosses Cube")
        );
        assert!(
            graph
                .apply_derived_plan(
                    &[node],
                    &[("new".into(), "foreign".into(), "RELATED".into())],
                    &[source]
                )
                .unwrap_err()
                .contains("outside source")
        );
    }
    #[test]
    fn derived_plan_is_one_guarded_write_and_retries_require_atomic_receipt() {
        use std::io::{Read, Write};
        for mode in ["unchanged", "changed", "deleted", "committed_retry"] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let endpoint = format!("http://{}", listener.local_addr().unwrap());
            let snapshot = json!({"id":"source","user_name":"tenant","memory":"original","memory_type":"LongTermMemory","user_id":"u","mem_cube_id":"c","created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z"});
            let raw = snapshot.clone();
            let server = std::thread::spawn(move || {
                let mut requests = vec![];
                for index in 0..if mode == "unchanged" { 2 } else { 3 } {
                    let (mut socket, _) = listener.accept().unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    let mut bytes = vec![];
                    let request = loop {
                        let mut buffer = [0; 4096];
                        let count = socket.read(&mut buffer).unwrap();
                        assert!(count > 0);
                        bytes.extend_from_slice(&buffer[..count]);
                        if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                            let headers = String::from_utf8_lossy(&bytes[..end]);
                            let size = headers
                                .lines()
                                .find_map(|l| {
                                    l.to_ascii_lowercase()
                                        .strip_prefix("content-length:")
                                        .map(|v| v.trim().parse::<usize>().unwrap())
                                })
                                .unwrap();
                            if bytes.len() >= end + 4 + size {
                                break serde_json::from_slice::<Value>(
                                    &bytes[end + 4..end + 4 + size],
                                )
                                .unwrap();
                            }
                        }
                    };
                    let body = if index == 0 {
                        json!({"data":{"fields":["node"],"values":[[raw]]}})
                    } else if (index == 1 && mode == "unchanged")
                        || (index == 2 && mode == "committed_retry")
                    {
                        json!({"data":{"fields":["written","linked"],"values":[[1,1]]}})
                    } else {
                        json!({"data":{"fields":[],"values":[]}})
                    }
                    .to_string();
                    write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
                    requests.push(request);
                }
                requests
            });
            let graph = TenantGraph::new(
                Neo4jHttp::new(
                    &endpoint,
                    "neo4j",
                    "u".into(),
                    "p".into(),
                    NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                        .with_loopback_for_tests(),
                    Duration::from_secs(5),
                )
                .unwrap(),
                "tenant".into(),
            )
            .unwrap();
            let captured = graph
                .get_nodes_with_snapshots(&["source".into()], &Map::new())
                .unwrap();
            assert_eq!(captured[0]["memory"], "original");
            assert_eq!(captured[0]["_source_snapshot"], snapshot);
            // The fixture simulates a changed/deleted source after model work by
            // returning no row from the conditional mutation. It does not run Cypher.
            let result=graph.apply_derived_plan(&[json!({"id":"derived","memory":"model derivation","metadata":{"memory_type":"LongTermMemory"}})],&[("derived".into(),"source".into(),"PARENT".into())],&[snapshot]);
            assert_eq!(
                result.is_ok(),
                matches!(mode, "unchanged" | "committed_retry"),
                "{mode}"
            );
            let requests = server.join().unwrap();
            let write = &requests[1];
            let statement = write["statement"].as_str().unwrap();
            assert_eq!(write["accessMode"], "Write");
            assert!(
                statement.find("SET n.id=n.id").unwrap()
                    < statement.find("size(keys(pair.node))").unwrap()
            );
            assert!(
                statement.find("size(keys(pair.node))").unwrap()
                    < statement.find("CREATE (derived:Memory)").unwrap()
            );
            assert!(statement.contains("size(checked)=size($sources)"));
            assert!(statement.contains("MERGE (a)-[:PARENT]->(b)"));
            assert!(statement.contains("MERGE (receipt:MemOSDerivedPlan"));
            assert_eq!(write["parameters"]["sources"][0]["memory"], "original");
            assert_eq!(
                write["parameters"]["nodes"][0]["metadata"]["mem_cube_id"],
                "c"
            );
            if requests.len() == 3 {
                assert_eq!(requests[2]["accessMode"], "Read");
                assert_eq!(
                    requests[2]["parameters"]["receipt"],
                    write["parameters"]["receipt"]
                );
            }
        }
    }
    #[test]
    fn cube_tag_neighbors_apply_scope_before_ranking_and_limit() {
        let (endpoint, server) =
            crate::memos_qdrant::tests::server(json!({"data":{"fields":["node"],"values":[]}}));
        let client = Neo4jHttp::new(
            &endpoint,
            "neo4j",
            "u".into(),
            "p".into(),
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
            Duration::from_secs(3),
        )
        .unwrap();
        let graph = TenantGraph::new(client, "shared".into()).unwrap();
        graph
            .get_neighbors_by_tag_scoped(
                &["orchid".into()],
                &[],
                3,
                1,
                json!({"user_id":"alice","mem_cube_id":"one"})
                    .as_object()
                    .unwrap(),
            )
            .unwrap();
        let request = server.join().unwrap();
        let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        let selection = body["statement"]
            .as_str()
            .unwrap()
            .split("WITH n,")
            .next()
            .unwrap();
        assert!(selection.contains("user_id") && selection.contains("mem_cube_id"));
        assert_eq!(body["parameters"]["top_k"], 3);
        assert!(body["parameters"].to_string().contains("alice"));
    }
    #[test]
    fn cube_retention_selects_and_deletes_in_one_scoped_query() {
        let (endpoint, server) = crate::memos_qdrant::tests::server(
            json!({"data":{"fields":["changed"],"values":[[2]]}}),
        );
        let client = Neo4jHttp::new(
            &endpoint,
            "neo4j",
            "u".into(),
            "p".into(),
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
            Duration::from_secs(3),
        )
        .unwrap();
        let graph = TenantGraph::new(client, "shared-tenant".into()).unwrap();
        let scope = json!({"user_id":"alice","mem_cube_id":"one"});
        assert_eq!(
            graph
                .remove_oldest_memory_scoped("WorkingMemory", 20, scope.as_object().unwrap())
                .unwrap(),
            2
        );
        let request = server.join().unwrap();
        let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        let statement = body["statement"].as_str().unwrap();
        let (selection, _) = statement.split_once("WITH n ORDER BY").unwrap();
        assert!(
            selection.contains("user_id") && selection.contains("mem_cube_id"),
            "{statement}"
        );
        assert!(statement.contains("SKIP $keep_latest DETACH DELETE n"));
        assert_eq!(body["parameters"]["keep_latest"], 20);
        assert_eq!(body["parameters"]["tenant"], "shared-tenant");
        for value in ["alice", "one"] {
            assert!(body["parameters"].to_string().contains(value));
        }
        assert_eq!(body["accessMode"], "Write");
    }
    #[test]
    fn edge_reads_keep_both_endpoints_in_tenant_scope() {
        let query = edge_query("raw", "SUMMARY", "OUTGOING").unwrap();
        assert!(query.contains("(a:Memory)-[r:`SUMMARY`]->(b:Memory)"));
        assert!(query.contains("a.id = $id AND a.user_name = $tenant AND b.user_name = $tenant"));
        let incoming = edge_query("raw", "ANY", "INCOMING").unwrap();
        assert!(incoming.contains("(a:Memory)<-[r]-(b:Memory)"));
        let any = edge_query("raw", "REL`ATE", "ANY").unwrap();
        assert!(any.contains("[r:`REL``ATE`]"));
        assert!(any.contains("WHERE (a.id = $id OR b.id = $id) AND a.user_name"));
        assert!(edge_query("raw", "SUMMARY", "invalid").is_err());
        assert!(edge_query("", "SUMMARY", "OUTGOING").is_err());
    }
    #[test]
    fn index_creation_stops_and_reports_query_api_schema_failure() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for index in 0..2 {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                let request = loop {
                    let mut chunk = [0; 4096];
                    let count = socket.read(&mut chunk).unwrap();
                    assert!(count > 0);
                    bytes.extend_from_slice(&chunk[..count]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&bytes[..end]);
                        let length: usize = headers
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse().unwrap())
                            })
                            .unwrap();
                        if bytes.len() >= end + 4 + length {
                            break serde_json::from_slice::<Value>(
                                &bytes[end + 4..end + 4 + length],
                            )
                            .unwrap();
                        }
                    }
                };
                assert_eq!(request["accessMode"], "Write");
                assert_eq!(request["parameters"], json!({}));
                assert!(
                    request["statement"]
                        .as_str()
                        .unwrap()
                        .starts_with(if index == 0 {
                            "CREATE VECTOR INDEX"
                        } else {
                            "CREATE INDEX `memory_type_index`"
                        })
                );
                let body=if index==0 {json!({"data":{"fields":[],"values":[]}})}else{json!({"errors":[{"code":"Neo.ClientError.Security.Forbidden","message":"private server detail"}]})}.to_string();
                write!(
                    socket,
                    "HTTP/1.1 202 Accepted\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .unwrap();
            }
        });
        let client = Neo4jHttp::new(
            &format!("http://{address}"),
            "neo4j",
            "user".into(),
            "password".into(),
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(
            client
                .create_index(&VectorIndexConfig::default())
                .unwrap_err(),
            "Neo4j query failed"
        );
        server.join().unwrap();
    }
    #[test]
    fn index_initialization_matches_upstream_schema_and_rejects_invalid_config() {
        let statements = index_statements(&VectorIndexConfig::default()).unwrap();
        assert_eq!(statements.len(), 5);
        assert_eq!(
            statements[0],
            "CREATE VECTOR INDEX `memory_vector_index` IF NOT EXISTS FOR (n:`Memory`) ON (n.`embedding`) OPTIONS {indexConfig: {`vector.dimensions`: 1536, `vector.similarity_function`: 'cosine'}}"
        );
        for statement in &statements {
            assert!(statement.contains("IF NOT EXISTS"));
        }
        assert!(statements[4].contains("n.`user_name`"));
        let config = VectorIndexConfig {
            name: "custom`index".into(),
            label: "Custom`Label".into(),
            property: "vector`field".into(),
            dimensions: 768,
        };
        let custom = index_statements(&config).unwrap();
        assert!(custom[0].contains("`custom``index`"));
        assert!(custom[0].contains("n:`Custom``Label`"));
        assert!(custom[0].contains("n.`vector``field`"));
        assert!(custom[0].contains("`: 768"));
        assert!(
            index_statements(&VectorIndexConfig {
                dimensions: 0,
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            index_statements(&VectorIndexConfig {
                name: "\n".into(),
                ..Default::default()
            })
            .is_err()
        );
    }
    #[test]
    fn vector_filters_match_upstream_generated_queries() {
        fn normalize(expression: &str, parameters: &Map<String, Value>) -> String {
            let mut expression = expression.to_owned();
            let mut keys = parameters.keys().collect::<Vec<_>>();
            keys.sort_by_key(|key| std::cmp::Reverse(key.len()));
            for key in keys {
                expression = expression.replace(&format!("${key}"), &parameters[key].to_string());
            }
            expression
                .replace("node.", "n.")
                .chars()
                .filter(|c| !c.is_whitespace() && !matches!(c, '`' | '(' | ')'))
                .collect()
        }
        let reference: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-neo4j-vector-reference.json"
        ))
        .unwrap();
        for case in reference["cases"].as_array().unwrap() {
            let priority = (!case["priority"].is_null()).then_some(&case["priority"]);
            let (query, parameters) = vector_query(
                "tenant",
                &[0.2, 0.8],
                5,
                case["scope"].as_str(),
                Some("activated"),
                priority,
                Some(&case["filter"]),
            )
            .unwrap();
            assert_eq!(parameters["tenant"], case["parameters"]["user_name"]);
            assert_eq!(parameters["embedding"], case["parameters"]["embedding"]);
            assert_eq!(parameters["top_k"], case["parameters"]["top_k"]);
            if case["scope"].is_string() {
                assert_eq!(parameters["memory_type"], case["parameters"]["scope"]);
            }
            let marker = if priority.is_some() {
                format!(
                    "n.`session_id` = ${}",
                    parameters
                        .keys()
                        .find(|key| key.starts_with("priority"))
                        .unwrap()
                )
            } else {
                "n.status = $status".into()
            };
            let tail = query
                .split_once(&marker)
                .unwrap()
                .1
                .split_once(" WITH n,")
                .unwrap()
                .0
                .trim_start_matches(" AND ");
            let expected = case["conditions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect::<Vec<_>>()
                .join(" AND ");
            assert_eq!(
                normalize(tail, &parameters),
                normalize(&expected, case["filter_parameters"].as_object().unwrap()),
                "case {case}"
            );
        }
    }
    #[test]
    fn vector_projection_and_threshold_use_actual_query_api_response() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            let request = loop {
                let mut chunk = [0; 4096];
                let count = socket.read(&mut chunk).unwrap();
                assert!(count > 0);
                bytes.extend_from_slice(&chunk[..count]);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&bytes[..end]);
                    let length: usize = headers
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse().unwrap())
                        })
                        .unwrap();
                    if bytes.len() >= end + 4 + length {
                        break serde_json::from_slice::<Value>(&bytes[end + 4..end + 4 + length])
                            .unwrap();
                    }
                }
            };
            let body=json!({"data":{"fields":["id","score","memory","memory_type"],"values":[["one",0.9,"retained","LongTermMemory"],["two",0.2,"discarded","LongTermMemory"]]}}).to_string();
            write!(
                socket,
                "HTTP/1.1 202 Accepted\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
            .unwrap();
            request
        });
        let client = Neo4jHttp::new(
            &format!("http://{address}"),
            "neo4j",
            "user".into(),
            "password".into(),
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
            Duration::from_secs(5),
        )
        .unwrap();
        let graph = TenantGraph::new(client, "tenant".into()).unwrap();
        let options = VectorResultOptions {
            threshold: Some(0.5),
            return_fields: vec![
                "memory".into(),
                "memory_type".into(),
                "memory".into(),
                "id".into(),
                "score".into(),
                "bad) RETURN 1".into(),
            ],
        };
        let hits = graph
            .search_by_embedding_with_options(
                &[1.0, 0.0],
                2,
                Some("LongTermMemory"),
                Some("activated"),
                None,
                None,
                &options,
            )
            .unwrap();
        assert_eq!(
            hits,
            json!([{"id":"one","score":0.9,"memory":"retained","memory_type":"LongTermMemory"}])
                .as_array()
                .unwrap()
                .clone()
        );
        let request = server.join().unwrap();
        let query = request["statement"].as_str().unwrap();
        assert_eq!(request["accessMode"], "Read");
        assert!(
            query.contains(
                "score, n.`memory` AS `memory`, n.`memory_type` AS `memory_type` ORDER BY"
            )
        );
        assert!(!query.contains("bad)"));
        assert_eq!(request["parameters"]["top_k"], 2);
        let mut query = String::new();
        assert!(
            vector_return_fields(
                &mut query,
                &VectorResultOptions {
                    threshold: Some(f64::NAN),
                    return_fields: vec![]
                }
            )
            .is_err()
        );
    }
    #[test]
    fn vector_queries_prefilter_tenant_and_bind_complex_conditions() {
        let filter = json!({"or":[{"created_at":{"gte":"2026-01-01"},"tags":{"contains":"rust"}},{"id":{"in":["one","two"]},"memory":{"like":"needle"}}]});
        let priority = json!({"strange`key":"untrusted ' text"});
        let (query, parameters) = vector_query(
            "tenant",
            &[0.2, 0.8],
            5,
            Some("LongTermMemory"),
            Some("activated"),
            Some(&priority),
            Some(&filter),
        )
        .unwrap();
        assert!(query.starts_with("MATCH (n:Memory) WHERE n.user_name = $tenant"));
        assert!(query.contains("n.`strange``key` = $priority"));
        assert!(query.contains("datetime(n.`created_at`) >= datetime($filter"));
        assert!(query.contains(" IN n.`tags`"));
        assert!(query.contains("n.`id` IN $filter"));
        assert!(query.contains(" OR "));
        assert!(!query.contains("untrusted"));
        assert_eq!(parameters["tenant"], "tenant");
        assert_eq!(parameters["memory_type"], "LongTermMemory");
        assert_eq!(parameters["status"], "activated");
        assert_eq!(parameters["embedding"], json!([0.2, 0.8]));
        assert!(query.ends_with("ORDER BY score DESC LIMIT $top_k"));
        for invalid in [
            json!({"id":{"in":"one"}}),
            json!({"or":{}}),
            json!({"id":{"unknown":1}}),
        ] {
            assert!(vector_query("tenant", &[1.0], 5, None, None, None, Some(&invalid)).is_err());
        }
        assert!(vector_query("tenant", &[f64::NAN], 5, None, None, None, None).is_err());
        assert!(vector_query("tenant", &[], 5, None, None, None, None).is_err());
    }
    #[test]
    fn vector_filters_keep_nested_owner_scope_and_disjunction_as_separate_predicates() {
        let filter = json!({"and":[{"user_id":"alice","mem_cube_id":"destination"},
            {"id":{"in":["allowed"]}},
            {"or":[{"tags":{"contains":"orchid"}},{"key":"garden"}]}]});
        let (query, parameters) =
            vector_query("tenant", &[1.0, 0.0], 5, None, None, None, Some(&filter)).unwrap();
        assert!(query.contains("n.`user_id` = $filter"));
        assert!(query.contains("n.`mem_cube_id` = $filter"));
        assert!(query.contains("n.`id` IN $filter"));
        assert!(query.contains(" OR ") && query.contains(" AND "));
        assert!(!query.contains("n.`or`") && !query.contains("n.`and`"));
        assert!(parameters.values().any(|value| value == "alice"));
        assert!(parameters.values().any(|value| value == "destination"));
        let mut nested = json!({"key":"garden"});
        for _ in 0..18 {
            nested = json!({"and":[nested]});
        }
        assert!(vector_query("tenant", &[1.0, 0.0], 5, None, None, None, Some(&nested)).is_err());
    }
    #[test]
    fn node_preparation_matches_actual_upstream_methods() {
        let reference: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-neo4j-node-reference.json"
        ))
        .unwrap();
        for case in reference["cases"].as_array().unwrap() {
            let expected = &case["expected"];
            let actual = prepare_node(
                expected["id"].as_str().unwrap(),
                expected["memory"].as_str().unwrap(),
                case["metadata"].as_object().unwrap(),
                "tenant",
                reference["now"].as_str().unwrap(),
                case["single"].as_bool().unwrap(),
            )
            .unwrap();
            assert_eq!(&actual, expected, "case: {case}");
        }
    }
    #[test]
    fn creation_normalizes_metadata_without_overwriting_canonical_identity() {
        let metadata = json!({"id":"forged","memory":"forged","user_name":"other",
            "key":"outer","embedding":["1.5",true,2],
            "info":{"key":"inner","extra":{"z":1,"a":"中文"}},
            "sources":[{"text":"中文😀"}],"mixed":[{"x":1},null,true]});
        let node = prepare_node(
            "one",
            "canonical",
            metadata.as_object().unwrap(),
            "tenant",
            "2026-10-16T00:00:00",
            true,
        )
        .unwrap();
        assert_eq!(node["id"], "one");
        assert_eq!(node["memory"], "canonical");
        let meta = &node["metadata"];
        assert!(meta.get("id").is_none());
        assert!(meta.get("memory").is_none());
        assert_eq!(meta["user_name"], "tenant");
        assert_eq!(meta["key"], "outer");
        assert!(meta.get("info").is_none());
        assert_eq!(meta["embedding"], json!([1.5, 1.0, 2.0]));
        assert_eq!(meta["extra"], "{\"a\": \"中文\", \"z\": 1}");
        assert_eq!(meta["mixed"], json!(["{\"x\": 1}", "None", "True"]));
        let first: String = serde_json::from_str(meta["sources"][0].as_str().unwrap()).unwrap();
        assert_eq!(first, "{\"text\": \"\\u4e2d\\u6587\\ud83d\\ude00\"}");
        assert_eq!(node["created_at"], "2026-10-16T00:00:00");
        assert_eq!(meta["delete_record_id"], "");
        let batch = prepare_node(
            "one",
            "canonical",
            metadata.as_object().unwrap(),
            "tenant",
            "now",
            false,
        )
        .unwrap();
        assert!(batch["metadata"]["extra"].is_object());
        assert!(prepare_node("", "", &Map::new(), "tenant", "now", true).is_err());
        assert!(
            prepare_node(
                "one",
                "",
                json!({"embedding":["NaN"]}).as_object().unwrap(),
                "tenant",
                "now",
                true
            )
            .is_err()
        );
    }

    #[test]
    fn invalid_batch_is_rejected_before_any_network_write() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let client = Neo4jHttp::new(
            &format!("http://{}", listener.local_addr().unwrap()),
            "neo4j",
            "user".into(),
            "pass".into(),
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
            Duration::from_secs(1),
        )
        .unwrap();
        let graph = TenantGraph::new(client, "tenant".into()).unwrap();
        assert_eq!(graph.add_nodes_batch(&[]).unwrap(), 0);
        for nodes in [
            json!([{"id":"one","memory":"ok"},{"id":"two","memory":null}]),
            json!([{"id":"one","memory":"a"},{"id":"one","memory":"b"}]),
            json!([{"id":"one","memory":"ok","metadata":{"embedding":[null]}}]),
        ] {
            assert!(graph.add_nodes_batch(nodes.as_array().unwrap()).is_err());
        }
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    #[test]
    fn mutations_bind_tenant_and_http_200_errors_do_not_report_success() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for index in 0..10 {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                loop {
                    let mut chunk = [0u8; 4096];
                    let n = socket.read(&mut chunk).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&chunk[..n]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&bytes[..end]);
                        let length = headers
                            .lines()
                            .find_map(|line| {
                                line.to_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|n| n.trim().parse::<usize>().ok())
                            })
                            .unwrap();
                        if bytes.len() >= end + 4 + length {
                            requests.push(
                                serde_json::from_slice::<Value>(&bytes[end + 4..end + 4 + length])
                                    .unwrap(),
                            );
                            break;
                        }
                    }
                }
                let body=if index==4{json!({"errors":[{"code":"Neo.ClientError.Statement.TypeError","message":"do not expose server detail"}]})}else if index==9{json!({"data":{"fields":["node"],"values":[[{"id":"working","memory":"remember","memory_type":"WorkingMemory","status":"activated","user_name":"tenant","embedding":[1.0],"embedding_768":[2.0]}]]}})}else{json!({"data":{"fields":[if index==7{"count"}else{"changed"}],"values":[[if index==1{0}else{1}]]}})}.to_string();
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
            }
            requests
        });
        let client = Neo4jHttp::new(
            &format!("http://{address}"),
            "neo4j",
            "user".into(),
            "password".into(),
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
            Duration::from_secs(5),
        )
        .unwrap();
        let graph = TenantGraph::new(client, "tenant".into()).unwrap();
        assert!(
            graph
                .update_node("one", json!({"user_name":"other"}).as_object().unwrap())
                .is_err()
        );
        assert!(
            graph
                .update_node(
                    "one",
                    json!({"memory":"new","updated_at":"2026-10-16T00:00:00"})
                        .as_object()
                        .unwrap()
                )
                .unwrap()
        );
        assert!(!graph.delete_node("missing").unwrap());
        assert!(graph.add_edge("one", "two", "REL`ATE").unwrap());
        assert!(graph.delete_edge("one", "two", "PARENT").unwrap());
        assert_eq!(
            graph
                .update_node("one", json!({"memory":"invalid"}).as_object().unwrap())
                .unwrap_err(),
            "Neo4j query failed"
        );
        assert!(graph.add_node("new", "created", &Map::new()).unwrap());
        assert_eq!(
            graph
                .add_nodes_batch(&[
                    json!({"id":"batch-a","memory":"first"}),
                    json!({"id":"batch-b","memory":"second","metadata":{"key":"tag"}})
                ])
                .unwrap(),
            1
        );
        assert_eq!(graph.get_memory_count("WorkingMemory").unwrap(), 1);
        assert_eq!(
            graph
                .remove_oldest_memory("WorkingMemory' DETACH DELETE n", 0)
                .unwrap(),
            1
        );
        let working = graph
            .get_all_memory_items(
                "WorkingMemory",
                Some("activated"),
                Some(&json!({"or":[{"session_id":"one"},{"session_id":"two"}]})),
                false,
            )
            .unwrap();
        assert_eq!(working[0]["memory"], "remember");
        assert!(working[0]["metadata"].get("embedding").is_none());
        assert!(working[0]["metadata"].get("embedding_768").is_none());
        assert!(working[0]["metadata"].get("user_name").is_none());
        let requests = server.join().unwrap();
        assert!(requests[9]["statement"].as_str().unwrap().contains(" OR "));
        assert_eq!(requests[9]["parameters"]["memory_type"], "WorkingMemory");
        assert_eq!(requests[7]["accessMode"], "Read");
        assert_eq!(requests[7]["parameters"]["memory_type"], "WorkingMemory");
        assert_eq!(requests[8]["parameters"]["keep_latest"], 0);
        assert_eq!(
            requests[8]["parameters"]["memory_type"],
            "WorkingMemory' DETACH DELETE n"
        );
        let prune = requests[8]["statement"].as_str().unwrap();
        assert!(prune.contains("WHERE n.user_name = $tenant AND n.memory_type = $memory_type"));
        assert!(prune.contains("ORDER BY n.updated_at DESC SKIP $keep_latest DETACH DELETE n"));
        assert!(!prune.contains("WorkingMemory'"));
        assert!(
            requests[5]["statement"]
                .as_str()
                .unwrap()
                .contains("MERGE (n:Memory {id: node.id, user_name: $tenant})")
        );
        assert_eq!(requests[5]["parameters"]["node"]["memory"], "created");
        assert!(
            requests[6]["statement"]
                .as_str()
                .unwrap()
                .starts_with("UNWIND $nodes")
        );
        assert_eq!(
            requests[6]["parameters"]["nodes"].as_array().unwrap().len(),
            2
        );
        assert_eq!(
            requests[6]["parameters"]["nodes"][1]["metadata"]["user_name"],
            "tenant"
        );
        for (index, request) in requests.iter().enumerate() {
            assert_eq!(
                request["accessMode"],
                if matches!(index, 7 | 9) {
                    "Read"
                } else {
                    "Write"
                }
            );
            assert_eq!(request["parameters"]["tenant"], "tenant");
            assert!(request["statement"].as_str().unwrap().contains("$tenant"));
        }
        assert_eq!(
            requests[0]["parameters"]["updated_at"],
            "2026-10-16T00:00:00"
        );
        assert!(
            requests[0]["parameters"]["fields"]
                .get("updated_at")
                .is_none()
        );
        assert!(
            requests[2]["statement"]
                .as_str()
                .unwrap()
                .contains("[r:`REL``ATE`]")
        );
        assert!(
            requests[2]["statement"]
                .as_str()
                .unwrap()
                .contains("a.user_name = $tenant AND b.user_name = $tenant")
        );
    }
    #[test]
    fn metadata_values_are_bound_and_node_sources_are_decoded() {
        let (query, parameters) = metadata_query(
            "tenant",
            &[
                json!({"field":"key","op":"in","value":["x' OR true"]}),
                json!({"field":"tags","op":"contains","value":["garden"]}),
                json!({"field":"odd`field","op":">=","value":2}),
            ],
            Some("activated"),
        )
        .unwrap();
        assert!(query.contains("n.user_name = $tenant"));
        assert!(query.contains("n.`odd``field` >= $value2"));
        assert!(!query.contains("x' OR true"));
        assert_eq!(parameters["value0"], json!(["x' OR true"]));
        assert!(
            metadata_query(
                "tenant",
                &[json!({"field":"key","op":null,"value":1})],
                None
            )
            .is_err()
        );
        let node=parse_node(json!({"id":"one","memory":"fact","user_name":"tenant","embedding":[1.0],"sources":["{\"content\":\"source\"}",{"content":"already parsed"},"{\"content\":\"not decoded after stop\"}"]}).as_object().unwrap(),false).unwrap();
        assert!(node["metadata"].get("user_name").is_none());
        assert!(node["metadata"].get("embedding").is_none());
        assert_eq!(node["metadata"]["sources"][0]["content"], "source");
        assert!(node["metadata"]["sources"][2].is_string());
    }
    #[test]
    fn logical_failures_and_malformed_rows_are_not_success() {
        for body in [
            json!({"errors":[{"code":"Neo.ClientError.Statement.SyntaxError"}]}),
            json!({"data":{"fields":["id"],"values":[[]]}}),
            json!({"data":{"fields":["id","id"],"values":[]}}),
            json!({"errors":{},"data":{"fields":[],"values":[]}}),
        ] {
            assert!(decode(&body).is_err());
        }
        assert!(
            decode(&json!({"data":{"fields":[],"values":[]}}))
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn actual_http_query_preserves_parameters_auth_and_rows() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            loop {
                let mut chunk = [0u8; 4096];
                let n = socket.read(&mut chunk).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let header = String::from_utf8_lossy(&bytes[..end]);
                    let length = header
                        .lines()
                        .find_map(|line| {
                            line.to_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|n| n.trim().parse::<usize>().ok())
                        })
                        .unwrap();
                    if bytes.len() >= end + 4 + length {
                        assert!(header.starts_with("POST /prefix/db/neo4j/query/v2 "));
                        assert!(header.to_lowercase().contains("authorization: basic "));
                        let body: Value =
                            serde_json::from_slice(&bytes[end + 4..end + 4 + length]).unwrap();
                        assert_eq!(body["parameters"]["owner"], "tenant'");
                        assert_eq!(body["accessMode"], "Read");
                        break;
                    }
                }
            }
            let body=json!({"data":{"fields":["id","properties"],"values":[["one",{"key":"orchid"}]]},"bookmarks":["bookmark"]}).to_string();
            write!(socket,"HTTP/1.1 202 Accepted\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
        });
        let guard =
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests();
        let client = Neo4jHttp::new(
            &format!("http://{address}/prefix"),
            "neo4j",
            "user".into(),
            "password".into(),
            guard,
            Duration::from_secs(5),
        )
        .unwrap();
        let rows = client
            .query(
                "RETURN $owner AS id",
                json!({"owner":"tenant'"}).as_object().unwrap(),
                true,
            )
            .unwrap();
        server.join().unwrap();
        assert_eq!(rows[0]["id"], "one");
        assert!(
            Neo4jHttp::new(
                "bolt://localhost:7687",
                "neo4j",
                "user".into(),
                String::new(),
                NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll),
                Duration::from_secs(5)
            )
            .is_err()
        );
    }
}
