//! Immutable Dream plans and atomic remote graph write-back.
use super::*;

fn validate_scope(scope: &Map<String, Value>) -> Result<(), String> {
    if scope.len() != 2
        || ["user_id", "mem_cube_id"].iter().any(|key| {
            scope
                .get(*key)
                .and_then(Value::as_str)
                .is_none_or(|value| value.trim().is_empty())
        })
    {
        return Err("Dream requires an exact user/Cube scope".into());
    }
    Ok(())
}

/// Normalize only timestamps and trusted ownership. A node whose ID occurs in
/// sources updates that exact source; other nodes are immutable new records.
/// Thus one plan covers creates, content updates, merged-source status changes,
/// archive status changes, Context rows and DreamDiary rows in one transaction.
fn normalize_plan(tenant: &str, scope: &Map<String, Value>, plan: &Value) -> Result<Value, String> {
    validate_scope(scope)?;
    let sources = plan["sources"]
        .as_array()
        .ok_or("Dream source snapshots missing")?;
    let nodes = plan["nodes"]
        .as_array()
        .ok_or("Dream write nodes missing")?;
    if sources.len() > 10000 || nodes.len() > 10000 {
        return Err("invalid Dream plan size".into());
    }
    let mut source_ids = HashSet::new();
    for source in sources {
        let id = source["id"].as_str().ok_or("Dream source ID missing")?;
        validate_id(id)?;
        if !source_ids.insert(id)
            || source["user_name"] != tenant
            || scope
                .iter()
                .any(|(key, value)| source.get(key) != Some(value))
        {
            return Err("Dream source snapshot scope mismatch or duplicate".into());
        }
    }
    let now = chrono::Utc::now()
        .naive_utc()
        .format("%Y-%m-%dT%H:%M:%S%.6f")
        .to_string();
    let mut normalized = plan.clone();
    let mut seen = HashSet::new();
    for node in normalized["nodes"].as_array_mut().unwrap() {
        let id = node["id"]
            .as_str()
            .ok_or("Dream write ID missing")?
            .to_owned();
        validate_id(&id)?;
        if !seen.insert(id.clone()) || !node["memory"].is_string() {
            return Err("duplicate Dream write or missing content".into());
        }
        let metadata = node["metadata"]
            .as_object_mut()
            .ok_or("Dream write metadata missing")?;
        for (key, value) in scope {
            if metadata.get(key).is_some_and(|actual| actual != value) {
                return Err("Dream write changes Cube ownership".into());
            }
            metadata.insert(key.clone(), value.clone());
        }
        if metadata
            .get("user_name")
            .is_some_and(|value| value != tenant)
        {
            return Err("Dream write changes tenant".into());
        }
        metadata.insert("user_name".into(), tenant.into());
        let prior = sources.iter().find(|source| source["id"] == id);
        let created = prior
            .and_then(|source| source.get("created_at"))
            .cloned()
            .unwrap_or_else(|| Value::String(now.clone()));
        if let Some(previous) = prior.and_then(|source| source.get("created_at")) {
            if metadata
                .get("created_at")
                .is_some_and(|actual| actual != previous)
            {
                return Err("Dream update changes creation time".into());
            }
        }
        metadata.entry("created_at").or_insert(created);
        metadata.entry("updated_at").or_insert(now.clone().into());
        // Reuse production graph value preparation before any remote write.
        prepare_node(
            &id,
            node["memory"].as_str().unwrap(),
            &node["metadata"].as_object().unwrap(),
            tenant,
            &now,
            true,
        )?;
    }
    if serde_json::to_vec(&normalized)
        .map_err(|error| error.to_string())?
        .len()
        > 8 * 1024 * 1024
    {
        return Err("Dream plan exceeds 8 MiB".into());
    }
    Ok(normalized)
}

impl TenantGraph {
    /// Required once before reserving any task. The unique persistent control
    /// node serializes first-task creation even when the Cube has no memories.
    pub fn initialize_dream_store(&self) -> Result<(), String> {
        self.client.query("CREATE CONSTRAINT memos_dream_cube_identity IF NOT EXISTS FOR (gate:MemOSDreamCube) REQUIRE (gate.user_name,gate.user_id,gate.mem_cube_id) IS UNIQUE", &Map::new(), false)?;
        self.client.query("CREATE CONSTRAINT memos_feedback_memory_identity IF NOT EXISTS FOR (m:Memory) REQUIRE (m.user_name,m.id) IS UNIQUE", &Map::new(), false)?;
        Ok(())
    }

    pub fn dream_snapshot(&self, scope: &Map<String, Value>) -> Result<Vec<Value>, String> {
        validate_scope(scope)?;
        let rows = self.client.query("MATCH (n:Memory {user_name:$tenant,user_id:$cube_scope.user_id,mem_cube_id:$cube_scope.mem_cube_id}) WHERE coalesce(n.delete_time,'')='' RETURN properties(n) AS node ORDER BY n.id LIMIT 10001",json!({"tenant":self.tenant,"cube_scope":scope}).as_object().unwrap(),true)?;
        if rows.len() > 10000 {
            return Err("Dream snapshot exceeds 10000 memories".into());
        }
        rows.into_iter()
            .map(|row| {
                let raw = row["node"]
                    .as_object()
                    .ok_or("Dream graph properties missing")?;
                if scope.iter().any(|(key, value)| raw.get(key) != Some(value)) {
                    return Err("Dream snapshot outside Cube scope".into());
                }
                let mut parsed = self.parsed_tenant_node(raw, true)?;
                parsed["_source_snapshot"] = Value::Object(raw.clone());
                Ok(parsed)
            })
            .collect()
    }
    /// Read the selected immutable remote plan after a process restart. Plans
    /// remain after commit so a lost local ACK can recover the same remote task.
    pub fn dream_plan(
        &self,
        task: &str,
        scope: &Map<String, Value>,
    ) -> Result<Option<Value>, String> {
        validate_id(task)?;
        validate_scope(scope)?;
        let rows = self.client.query(
            "MATCH (r:MemOSDreamTask {task_id:$task,user_name:$tenant,user_id:$cube_scope.user_id,mem_cube_id:$cube_scope.mem_cube_id}) WHERE r.plan IS NOT NULL RETURN r.plan AS plan",
            json!({"task":task,"tenant":self.tenant,"cube_scope":scope}).as_object().unwrap(), true,
        )?;
        if rows.len() > 1 {
            return Err("ambiguous Dream task plan".into());
        }
        rows.first()
            .map(|row| {
                serde_json::from_str(row["plan"].as_str().ok_or("invalid Dream plan receipt")?)
                    .map_err(|error| error.to_string())
            })
            .transpose()
    }

    /// First persisted plan wins, including after a lost HTTP response. The
    /// constrained persistent Cube gate serializes disjoint source selections
    /// and first-task creation independently of the number of existing memories.
    pub fn reserve_dream_plan(
        &self,
        task: &str,
        scope: &Map<String, Value>,
        proposed: &Value,
    ) -> Result<Value, String> {
        validate_id(task)?;
        let plan = normalize_plan(&self.tenant, scope, proposed)?;
        self.initialize_dream_store()?;
        let rows = self.client.query(
            "MERGE (gate:MemOSDreamCube {user_name:$tenant,user_id:$cube_scope.user_id,mem_cube_id:$cube_scope.mem_cube_id}) SET gate.serial=coalesce(gate.serial,0)+1 WITH gate MERGE (r:MemOSDreamTask {task_id:$task,user_name:$tenant,user_id:$cube_scope.user_id,mem_cube_id:$cube_scope.mem_cube_id}) ON CREATE SET r.plan=$plan,r.state='prepared',r.created_at=datetime() RETURN r.plan AS plan",
            json!({"task":task,"tenant":self.tenant,"cube_scope":scope,"plan":plan.to_string()}).as_object().unwrap(), false,
        )?;
        if rows.len() != 1 {
            return Err("Dream plan rejected: missing Cube or ambiguous task".into());
        }
        serde_json::from_str(
            rows[0]["plan"]
                .as_str()
                .ok_or("invalid Dream plan receipt")?,
        )
        .map_err(|error| error.to_string())
    }

    /// Execute the exact previously reserved plan. Source properties, new ID
    /// collisions, every create/update and the receipt share one transaction.
    /// Replaying a committed task returns its original receipt without applying
    /// mutations again, even when those mutations changed the source snapshots.
    pub fn apply_dream_plan(
        &self,
        task: &str,
        scope: &Map<String, Value>,
        plan: &Value,
    ) -> Result<Value, String> {
        validate_id(task)?;
        let normalized = normalize_plan(&self.tenant, scope, plan)?;
        if &normalized != plan {
            return Err("Dream commit requires the normalized reserved plan".into());
        }
        let sources = plan["sources"].as_array().unwrap();
        let source_ids = sources
            .iter()
            .map(|source| source["id"].as_str().unwrap())
            .collect::<HashSet<_>>();
        let mut writes = Vec::new();
        let mut creates = Vec::new();
        for node in plan["nodes"].as_array().unwrap() {
            let id = node["id"].as_str().unwrap();
            if !source_ids.contains(id) {
                creates.push(id);
            }
            writes.push(prepare_node(
                id,
                node["memory"].as_str().unwrap(),
                node["metadata"].as_object().unwrap(),
                &self.tenant,
                "",
                true,
            )?);
        }
        let receipt = json!({"task_id":task,"written_nodes":writes.len(),"hook_results":plan["hook_results"],"results":plan["results"],"plan":plan}).to_string();
        let parameters = json!({"task":task,"tenant":self.tenant,"cube_scope":scope,"plan":plan.to_string(),"sources":sources,"nodes":writes,"create_ids":creates,"receipt":receipt});
        let statement = "MATCH (gate:MemOSDreamCube {user_name:$tenant,user_id:$cube_scope.user_id,mem_cube_id:$cube_scope.mem_cube_id}) SET gate.serial=coalesce(gate.serial,0)+1 WITH gate MATCH (guard:Memory {user_name:$tenant}) WHERE all(k IN keys($cube_scope) WHERE guard[k]=$cube_scope[k]) WITH guard ORDER BY guard.id SET guard.id=guard.id WITH count(guard) AS locked MATCH (r:MemOSDreamTask {task_id:$task,user_name:$tenant,user_id:$cube_scope.user_id,mem_cube_id:$cube_scope.mem_cube_id}) WHERE r.plan=$plan CALL { WITH r WITH r WHERE r.state='committed' RETURN r.receipt AS receipt UNION WITH r WITH r WHERE r.state='prepared' CALL { WITH r UNWIND $sources AS expected MATCH (n:Memory {id:expected.id,user_name:$tenant}) WHERE all(k IN keys($cube_scope) WHERE n[k]=$cube_scope[k]) WITH expected,n ORDER BY n.id SET n.id=n.id RETURN collect({expected:expected,node:n}) AS checked } WITH r,checked WHERE size(checked)=size($sources) AND all(expected IN $sources WHERE single(pair IN checked WHERE pair.expected.id=expected.id)) AND all(pair IN checked WHERE size(keys(pair.node))=size(keys(pair.expected)) AND all(k IN keys(pair.expected) WHERE CASE WHEN k IN ['created_at','updated_at'] THEN toString(pair.node[k])=toString(datetime(pair.expected[k])) ELSE pair.node[k]=pair.expected[k] END)) AND none(id IN $create_ids WHERE EXISTS { MATCH (existing:Memory {id:id,user_name:$tenant}) }) FOREACH (node IN $nodes | MERGE (target:Memory {id:node.id,user_name:$tenant,user_id:$cube_scope.user_id,mem_cube_id:$cube_scope.mem_cube_id}) SET target=node.metadata,target.id=node.id,target.user_name=$tenant,target.memory=node.memory,target.created_at=datetime(node.created_at),target.updated_at=datetime(node.updated_at)) SET r.state='committed',r.receipt=$receipt,r.committed_at=datetime() RETURN r.receipt AS receipt } RETURN receipt";
        let rows = self
            .client
            .query(statement, parameters.as_object().unwrap(), false)?;
        if rows.len() != 1 {
            return Err("Dream commit rejected: missing plan, changed source, conflicting ID or ambiguous receipt".into());
        }
        serde_json::from_str(
            rows[0]["receipt"]
                .as_str()
                .ok_or("Dream commit receipt missing")?,
        )
        .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remote_dream_plan_and_atomic_mutations_use_persistent_task_receipts() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let mut stored = String::new();
            let mut requests = Vec::new();
            for index in 0..6 {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                let request = loop {
                    let mut buffer = [0; 4096];
                    let count = socket.read(&mut buffer).unwrap();
                    assert!(count > 0);
                    bytes.extend_from_slice(&buffer[..count]);
                    if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&bytes[..end]);
                        let length = headers
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|value| value.trim().parse::<usize>().unwrap())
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
                let value = if index < 2 {
                    json!({"data":{"fields":[],"values":[]}})
                } else if index == 2 {
                    stored = request["parameters"]["plan"].as_str().unwrap().to_owned();
                    json!({"data":{"fields":["plan"],"values":[[stored]]}})
                } else if index == 3 {
                    json!({"data":{"fields":["plan"],"values":[[stored]]}})
                } else {
                    assert_eq!(request["parameters"]["plan"], stored);
                    json!({"data":{"fields":["receipt"],"values":[[request["parameters"]["receipt"]]]}})
                }.to_string();
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",value.len(),value).unwrap();
                requests.push(request);
            }
            requests
        });
        let graph = TenantGraph::new(
            Neo4jHttp::new(
                &endpoint,
                "neo4j",
                "user".into(),
                "password".into(),
                NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                    .with_loopback_for_tests(),
                Duration::from_secs(5),
            )
            .unwrap(),
            "tenant".into(),
        )
        .unwrap();
        let scope = json!({"user_id":"u","mem_cube_id":"c"})
            .as_object()
            .unwrap()
            .clone();
        let sources = ["updated","archived","merged-source"].iter().map(|id| json!({"id":id,"user_name":"tenant","user_id":"u","mem_cube_id":"c","memory":"before","created_at":"2026-01-01T00:00:00","updated_at":"2026-01-01T00:00:00"})).collect::<Vec<_>>();
        let proposed = json!({"sources":sources,"nodes":[
            {"id":"updated","memory":"after","metadata":{"status":"activated"}},
            {"id":"archived","memory":"before","metadata":{"status":"archived","archive_reason":"redundant"}},
            {"id":"merged-source","memory":"before","metadata":{"status":"merged","merged_into":"merged-new"}},
            {"id":"merged-new","memory":"merged text","metadata":{"status":"activated","merged_from":["merged-source"]}},
            {"id":"created","memory":"new insight","metadata":{"status":"activated"}},
            {"id":"diary","memory":"Dream diary","metadata":{"memory_type":"DreamDiary"}}
        ],"hook_results":[{"cluster_id":"cluster"}]});
        let reserved = graph.reserve_dream_plan("task", &scope, &proposed).unwrap();
        assert_eq!(graph.dream_plan("task", &scope).unwrap().unwrap(), reserved);
        let receipt = graph.apply_dream_plan("task", &scope, &reserved).unwrap();
        assert_eq!(
            graph.apply_dream_plan("task", &scope, &reserved).unwrap(),
            receipt
        );
        assert_eq!(receipt["written_nodes"], 6);
        let requests = server.join().unwrap();
        let commit = &requests[4];
        assert_eq!(
            commit["parameters"]["create_ids"],
            json!(["merged-new", "created", "diary"])
        );
        assert_eq!(
            commit["parameters"]["nodes"][1]["metadata"]["status"],
            "archived"
        );
        let query = commit["statement"].as_str().unwrap();
        assert!(query.contains("size(keys(pair.node))=size(keys(pair.expected))"));
        assert!(query.contains("r.state='committed'"));
        assert!(query.contains("SET target=node.metadata"));
        assert!(query.contains("r.receipt=$receipt"));
        // This fixture verifies transport and guard contracts; it does not run Cypher.
    }

    #[test]
    fn dream_normalization_covers_mutable_and_created_rows_and_rejects_scope_changes() {
        let scope = json!({"user_id":"u","mem_cube_id":"c"})
            .as_object()
            .unwrap()
            .clone();
        let no_sources =
            json!({"sources":[],"nodes":[{"id":"new-only","memory":"created","metadata":{}}]});
        let no_sources = normalize_plan("tenant", &scope, &no_sources).unwrap();
        assert_eq!(no_sources["nodes"][0]["metadata"]["user_id"], "u");
        assert!(normalize_plan("tenant", &scope, &json!({"sources":[],"nodes":[]})).is_ok());
        let source = json!({"id":"source","user_name":"tenant","user_id":"u","mem_cube_id":"c","memory":"old","created_at":"2026-01-01T00:00:00","updated_at":"2026-01-01T00:00:00"});
        let plan = json!({"sources":[source],"nodes":[{"id":"source","memory":"updated","metadata":{"status":"archived"}},{"id":"merged","memory":"merged content","metadata":{"status":"activated","merged_from":["source"]}}]});
        let normalized = normalize_plan("tenant", &scope, &plan).unwrap();
        assert_eq!(
            normalize_plan("tenant", &scope, &normalized).unwrap(),
            normalized
        );
        assert_eq!(
            normalized["nodes"][0]["metadata"]["created_at"],
            plan["sources"][0]["created_at"]
        );
        let mut foreign = normalized.clone();
        foreign["nodes"][0]["metadata"]["user_id"] = "other".into();
        assert!(normalize_plan("tenant", &scope, &foreign).is_err());
        let mut duplicate = normalized.clone();
        duplicate["nodes"][1]["id"] = "source".into();
        assert!(normalize_plan("tenant", &scope, &duplicate).is_err());
    }
}
