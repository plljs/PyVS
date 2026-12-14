//! Opt-in acceptance against an actual isolated Neo4j Community server.
use super::*;

struct Cleanup<'a>(&'a TenantGraph);
impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        let _ = self.0.clear();
        for label in ["MemOSDerivedPlan", "MemOSOrganizationTask"] {
            let _ = self.0.client.query(
                &format!("MATCH (n:{label} {{user_name:$tenant}}) DETACH DELETE n"),
                json!({"tenant":self.0.tenant}).as_object().unwrap(),
                false,
            );
        }
    }
}

struct HeldTransaction<'a> {
    transport: reqwest::blocking::Client,
    connection: &'a Neo4jHttp,
    url: reqwest::Url,
    active: bool,
}
impl<'a> HeldTransaction<'a> {
    fn begin(connection: &'a Neo4jHttp, statement: &str, parameters: Value) -> Self {
        let transport = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap();
        let mut url = connection.endpoint.clone();
        url.path_segments_mut().unwrap().push("tx");
        let response: Value = transport
            .post(url.clone())
            .basic_auth(&connection.user, Some(&connection.password))
            .json(&json!({"statement":statement,"parameters":parameters,"accessMode":"Write"}))
            .send()
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .unwrap();
        assert!(
            response["errors"].as_array().is_none_or(Vec::is_empty),
            "{}",
            response["errors"]
        );
        let id = response["transaction"]["id"]
            .as_str()
            .expect("real transaction ID");
        url.path_segments_mut().unwrap().push(id);
        Self {
            transport,
            connection,
            url,
            active: true,
        }
    }
    fn commit(&mut self) {
        let mut url = self.url.clone();
        url.path_segments_mut().unwrap().push("commit");
        let response: Value = self
            .transport
            .post(url)
            .basic_auth(&self.connection.user, Some(&self.connection.password))
            .json(&json!({}))
            .send()
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .unwrap();
        assert!(
            response["errors"].as_array().is_none_or(Vec::is_empty),
            "{}",
            response["errors"]
        );
        self.active = false;
    }
}
impl Drop for HeldTransaction<'_> {
    fn drop(&mut self) {
        if self.active {
            let _ = self
                .transport
                .delete(self.url.clone())
                .basic_auth(&self.connection.user, Some(&self.connection.password))
                .send();
        }
    }
}

#[test]
#[ignore = "requires dedicated real Neo4j; observes an actual blocked concurrent transaction"]
fn real_server_source_writer_lock_prevents_stale_derivation_after_commit() {
    let endpoint =
        std::env::var("MEMOS_NEO4J_ACCEPTANCE_ENDPOINT").expect("real endpoint required");
    let user = std::env::var("MEMOS_NEO4J_ACCEPTANCE_USER").unwrap_or_else(|_| "neo4j".into());
    let password =
        std::env::var("MEMOS_NEO4J_ACCEPTANCE_PASSWORD").expect("test password required");
    let database =
        std::env::var("MEMOS_NEO4J_ACCEPTANCE_DATABASE").unwrap_or_else(|_| "neo4j".into());
    let client = Neo4jHttp::new(
        &endpoint,
        &database,
        user,
        password,
        NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
        Duration::from_secs(30),
    )
    .unwrap();
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let graph = TenantGraph::new(client, format!("locking_{unique}")).unwrap();
    let _cleanup = Cleanup(&graph);
    let metadata = json!({"user_id":"u","mem_cube_id":"a","memory_type":"LongTermMemory","status":"activated"});
    graph
        .add_node("source", "before model", metadata.as_object().unwrap())
        .unwrap();
    let source = graph
        .get_nodes_with_snapshots(&["source".into()], &Map::new())
        .unwrap()[0]["_source_snapshot"]
        .clone();
    std::thread::scope(|scope| {
        // Defined inside this scope so unwinding rolls back before joining the
        // competing worker, including assertion/transport failure paths.
        let mut transaction = HeldTransaction::begin(
            &graph.client,
            "MATCH (n:Memory {id:$id,user_name:$tenant}) SET n.memory=$memory RETURN n.id AS id",
            json!({"id":"source","tenant":graph.tenant,"memory":"concurrent committed change"}),
        );
        let (sender, receiver) = std::sync::mpsc::channel();
        let graph_ref = &graph;
        scope.spawn(move || {
            let result = graph_ref.apply_derived_plan(
                &[json!({"id":"stale","memory":"model saw old source","metadata":metadata})],
                &[],
                &[source],
            );
            sender.send(result).unwrap();
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let blocked=graph.client.query("SHOW TRANSACTIONS YIELD currentQuery, status WHERE currentQuery CONTAINS $marker AND status STARTS WITH 'Blocked' RETURN status",json!({"marker":"SET n.id=n.id"}).as_object().unwrap(),true).unwrap();
            if !blocked.is_empty() {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "derivation never reached an actual server lock wait"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(matches!(
            receiver.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));
        transaction.commit();
        assert!(
            receiver
                .recv_timeout(Duration::from_secs(10))
                .unwrap()
                .is_err()
        );
    });
    assert!(graph.get_nodes(&["stale".into()], true).unwrap().is_empty());
    assert_eq!(
        graph.get_nodes(&["source".into()], true).unwrap()[0]["memory"],
        "concurrent committed change"
    );
}

#[test]
#[ignore = "requires MEMOS_NEO4J_ACCEPTANCE_ENDPOINT pointing at a dedicated real server"]
fn real_server_crud_scope_snapshots_transactions_and_vector_index() {
    let endpoint =
        std::env::var("MEMOS_NEO4J_ACCEPTANCE_ENDPOINT").expect("real endpoint required");
    let user = std::env::var("MEMOS_NEO4J_ACCEPTANCE_USER").unwrap_or_else(|_| "neo4j".into());
    let password =
        std::env::var("MEMOS_NEO4J_ACCEPTANCE_PASSWORD").expect("test password required");
    let database =
        std::env::var("MEMOS_NEO4J_ACCEPTANCE_DATABASE").unwrap_or_else(|_| "neo4j".into());
    let client = Neo4jHttp::new(
        &endpoint,
        &database,
        user,
        password,
        NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
        Duration::from_secs(30),
    )
    .unwrap();
    client
        .create_index(&VectorIndexConfig {
            dimensions: 2,
            ..Default::default()
        })
        .unwrap();
    client
        .query("CALL db.awaitIndexes(60)", &Map::new(), true)
        .unwrap();
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let graph = TenantGraph::new(client, format!("acceptance_{unique}")).unwrap();
    let _cleanup = Cleanup(&graph);
    let scope = json!({"user_id":"u","mem_cube_id":"a"})
        .as_object()
        .unwrap()
        .clone();
    let metadata = json!({"user_id":"u","mem_cube_id":"a","memory_type":"LongTermMemory","status":"activated","tags":["report"],"key":"source","embedding":[1.0,0.1]});
    graph
        .add_node("source", "original", metadata.as_object().unwrap())
        .unwrap();
    let mut foreign = metadata.clone();
    foreign["mem_cube_id"] = json!("b");
    graph
        .add_node("foreign", "outside Cube", foreign.as_object().unwrap())
        .unwrap();
    assert_eq!(
        graph
            .get_nodes_scoped(&["source".into(), "foreign".into()], true, &scope)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        graph
            .get_memory_count_scoped("LongTermMemory", &scope)
            .unwrap(),
        1
    );
    assert!(
        !graph
            .update_node_scoped(
                "foreign",
                json!({"memory":"forbidden"}).as_object().unwrap(),
                &scope
            )
            .unwrap()
    );
    assert_eq!(
        graph
            .delete_nodes_scoped(&["foreign".into()], &scope)
            .unwrap(),
        0
    );

    let records = graph
        .get_nodes_with_snapshots(&["source".into()], &scope)
        .unwrap();
    let snapshots = vec![records[0]["_source_snapshot"].clone()];
    let nodes = vec![json!({"id":"derived","memory":"model result","metadata":metadata})];
    let edges = ["PARENT", "RELATED", "FOLLOWING"]
        .into_iter()
        .map(|kind| ("derived".into(), "source".into(), kind.into()))
        .collect::<Vec<_>>();
    assert_eq!(
        graph
            .apply_derived_plan(&nodes, &edges, &snapshots)
            .unwrap(),
        (1, 3)
    );
    assert_eq!(
        graph
            .apply_derived_plan(&nodes, &edges, &snapshots)
            .unwrap(),
        (1, 3),
        "lost ACK retry uses original receipt"
    );
    assert_eq!(
        graph
            .get_edges_scoped("derived", "PARENT", "OUTGOING", &scope)
            .unwrap()
            .len(),
        1
    );
    graph
        .update_node_scoped(
            "source",
            json!({"memory":"changed without updated_at"})
                .as_object()
                .unwrap(),
            &scope,
        )
        .unwrap();
    let stale = vec![json!({"id":"stale","memory":"stale output","metadata":metadata})];
    assert!(graph.apply_derived_plan(&stale, &[], &snapshots).is_err());
    assert!(graph.get_nodes(&["stale".into()], true).unwrap().is_empty());
    let deleted = graph
        .get_nodes_with_snapshots(&["source".into()], &scope)
        .unwrap();
    graph
        .delete_nodes_scoped(&["source".into()], &scope)
        .unwrap();
    let after_delete =
        vec![json!({"id":"after_delete","memory":"stale output","metadata":metadata})];
    assert!(
        graph
            .apply_derived_plan(
                &after_delete,
                &[],
                &[deleted[0]["_source_snapshot"].clone()]
            )
            .is_err()
    );
    assert!(
        graph
            .get_nodes(&["after_delete".into()], true)
            .unwrap()
            .is_empty()
    );

    let ranked = graph
        .search_by_embedding(
            &[1.0, 0.1],
            10,
            None,
            None,
            None,
            Some(&Value::Object(scope.clone())),
        )
        .unwrap();
    assert!(!ranked.is_empty());
    assert!(ranked.iter().all(|row| row["id"] != "foreign"));
    let exported = graph
        .export_graph(&GraphExportOptions {
            include_embedding: true,
            filter: Some(Value::Object(scope.clone())),
            ..Default::default()
        })
        .unwrap();
    assert!(!exported["nodes"].as_array().unwrap().is_empty());
    graph.import_graph_scoped(&exported, &scope).unwrap();
    assert_eq!(
        graph
            .get_memory_count_scoped("LongTermMemory", &scope)
            .unwrap(),
        1
    );
    assert_eq!(
        graph.get_nodes(&["foreign".into()], true).unwrap()[0]["memory"],
        "outside Cube"
    );
}
