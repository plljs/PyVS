//! Native HTTP vector recall with canonical SQLite hydration and provenance checks.
use crate::{CliContext, CliError};
use poem_i18n::t;
use poem_memory::memos_vector_recall::{VectorRecallRequest, VectorRecallStore};
use poem_protocol::SessionId;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::Mutex};

struct Store<'a> {
    context: &'a CliContext,
    session: &'a SessionId,
    client: crate::memory::RemoteVectors,
    version: &'a str,
    dimension: u32,
    hashes: Mutex<HashMap<String, String>>,
}
impl VectorRecallStore for Store<'_> {
    fn search(
        &self,
        vector: &[f64],
        request: &VectorRecallRequest,
        priority: Option<&Value>,
    ) -> Result<Vec<Value>, String> {
        if priority.is_some()
            || request.search_filter.is_some()
            || !request.memory_scope.is_empty()
            || request.cube_name.is_some()
            || request.user_name.is_some()
            || request.status != "activated"
        {
            return Err(t("cli.memosVectorRecall.canonicalScopeRequired"));
        }
        let entries = crate::memory::list_persistent_memories(self.context, self.session)
            .map_err(|e| e.to_string())?;
        let by_id = entries
            .iter()
            .filter(|entry| {
                entry.is_recallable()
                    && entry.embedding_dimension == Some(self.dimension)
                    && entry.embedding_version.as_deref() == Some(self.version)
            })
            .map(|e| (e.id.as_str(), e))
            .collect::<HashMap<_, _>>();
        let filter = json!({"workspaceId":crate::memory::memory_workspace_id(&self.context.workspace_root),"embeddingVersion":self.version});
        let points = self
            .client
            .search(vector, request.top_k, filter.as_object().unwrap())?;
        let mut output = Vec::new();
        for point in points {
            let Some(entry) = by_id.get(point.id.as_str()) else {
                continue;
            };
            let Some(payload) = point.payload else {
                continue;
            };
            let hash = format!("{:x}", Sha256::digest(entry.value.as_bytes()));
            if payload.get("workspaceId").and_then(Value::as_str)
                != Some(entry.workspace_id.as_str())
                || payload.get("embeddingVersion").and_then(Value::as_str) != Some(self.version)
                || payload.get("contentHash").and_then(Value::as_str) != Some(hash.as_str())
            {
                continue;
            }
            self.hashes
                .lock()
                .map_err(|_| t("cli.memosVectorRecall.lockPoisoned"))?
                .insert(entry.id.clone(), hash);
            output.push(json!({"id":entry.id,"score":point.score.unwrap_or(0.0)}));
        }
        Ok(output)
    }
    fn get_nodes(&self, ids: &[String], _: &VectorRecallRequest) -> Result<Vec<Value>, String> {
        let entries = crate::memory::list_persistent_memories(self.context, self.session)
            .map_err(|e| e.to_string())?;
        let hashes = self
            .hashes
            .lock()
            .map_err(|_| t("cli.memosVectorRecall.lockPoisoned"))?;
        Ok(entries
            .into_iter()
            .filter(|entry| {
                ids.contains(&entry.id)
                    && entry.is_recallable()
                    && entry.embedding_dimension == Some(self.dimension)
                    && entry.embedding_version.as_deref() == Some(self.version)
                    && hashes.get(&entry.id)
                        == Some(&format!("{:x}", Sha256::digest(entry.value.as_bytes())))
            })
            .map(|entry| json!({"id":entry.id,"memory":entry.value,"metadata":entry.metadata}))
            .collect())
    }
}

/// Local CLI context retains all authorized textual kinds. This is not a remote graph driver.
pub fn recall(
    context: &CliContext,
    session: &SessionId,
    config: &poem_config::memory_vector::MemoryVectorConfig,
    vectors: Vec<Vec<f64>>,
    expected_version: &str,
    top_k: usize,
) -> Result<Vec<poem_memory::memos::TextualMemoryItem>, CliError> {
    if expected_version.is_empty() {
        return Err(CliError::Config {
            reason: t("cli.memosVectorRecall.embeddingVersionRequired"),
        });
    }
    let store = Store {
        context,
        session,
        client: crate::memory::remote_vector_client(context, config)?,
        version: expected_version,
        dimension: config.dimensions,
        hashes: Mutex::new(HashMap::new()),
    };
    let request = VectorRecallRequest {
        vectors,
        memory_scope: String::new(),
        top_k,
        max_num: 20,
        status: "activated".into(),
        cube_name: None,
        user_name: None,
        search_filter: None,
        search_priority: None,
        include_embedding: false,
        lightweight: false,
    };
    poem_memory::memos_vector_recall::retrieve(&store, &request)
        .map_err(|reason| CliError::Config { reason })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    #[test]
    fn remote_recall_uses_real_http_and_canonical_provenance() {
        remote_recall_fixture("qdrant");
    }
    #[test]
    fn milvus_recall_uses_real_http_and_canonical_hydration() {
        remote_recall_fixture("milvus");
    }
    fn remote_recall_fixture(backend: &'static str) {
        use poem_db::MemoryStore;
        let directory = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(directory.path().to_path_buf());
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        let session = SessionId::new("remote-hydration").unwrap();
        let entry = crate::memory::save_persistent_memory(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "fact",
            "canonical fact",
            "test",
            None,
        )
        .unwrap()
        .with_embedding("model", "version-one", 2, false);
        let path = crate::memory::persistent_memory_database_path(&context);
        let saved = entry.clone();
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                store.save_memory(saved).await
            },
            context.timeout,
        )
        .unwrap();
        let payload = json!({"workspaceId":entry.workspace_id,"embeddingVersion":"version-one","contentHash":format!("{:x}",Sha256::digest(entry.value.as_bytes())),"memory":"untrusted remote text"});
        let response=json!({"status":"ok","result":{"points":[{"id":entry.id,"vector":[1.0,0.0],"score":0.2,"payload":payload},{"id":entry.id,"vector":[1.0,0.0],"score":0.95,"payload":payload},{"id":"00000000-0000-0000-0000-000000000001","vector":[1.0,0.0],"score":1.0,"payload":payload},{"id":entry.id,"vector":[1.0,0.0],"score":1.0,"payload":{"workspaceId":entry.workspace_id,"embeddingVersion":"version-one","contentHash":"stale"}}]}}).to_string();
        let response = if backend == "milvus" {
            let qdrant: Value = serde_json::from_str(&response).unwrap();
            // Milvus rejects duplicate IDs within one response; duplicates across query
            // responses are merged by the common recall core.
            let rows=[1usize,2].into_iter().map(|i| {let point=&qdrant["result"]["points"][i];json!({"distance":1.0-point["score"].as_f64().unwrap(),"entity":{"id":point["id"],"vector":point["vector"],"payload":point["payload"],"memory":"untrusted Milvus text"}})}).collect::<Vec<_>>();
            json!({"code":0,"data":rows}).to_string()
        } else {
            response
        };
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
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
                                .and_then(|v| v.trim().parse::<usize>().ok())
                        })
                        .unwrap();
                    if bytes.len() >= end + 4 + length {
                        let body: Value =
                            serde_json::from_slice(&bytes[end + 4..end + 4 + length]).unwrap();
                        if backend == "milvus" {
                            assert!(header.starts_with("POST /v2/vectordb/entities/search "));
                            assert_eq!(body["data"], json!([[1.0, 0.0]]));
                            assert_eq!(body["collectionName"], "memories");
                            assert_eq!(body["consistencyLevel"], "Strong");
                        } else {
                            assert_eq!(body["query"], json!([1.0, 0.0]));
                        }
                        assert!(body["filter"].to_string().contains("version-one"));
                        break;
                    }
                }
            }
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",response.len(),response).unwrap();
        });
        let config = poem_config::memory_vector::parse(
            &json!({"backend":backend,"endpoint":format!("http://{address}"),"collection":"memories","dimensions":2}),
        )
        .unwrap();
        let items = recall(
            &context,
            &session,
            &config,
            vec![vec![1.0, 0.0]],
            "version-one",
            48,
        )
        .unwrap();
        server.join().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, entry.id);
        assert_eq!(items[0].memory, "canonical fact");
        assert_eq!(items[0].metadata["relativity"], 0.95);
    }
}
