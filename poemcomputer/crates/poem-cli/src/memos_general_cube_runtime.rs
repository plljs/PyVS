//! GeneralTextMemory stores full TextualMemoryItem payloads in a vector DB.
use crate::CliContext;
use poem_api::memos_qdrant::VectorItem;
use poem_config::memos_cube_config::MemoryConfigFactory;
use poem_i18n::t;
use poem_memory::{
    memos::TextualMemoryItem,
    memos_cube::{CubeExtraction, TextualMemoryBackend},
};
use serde_json::{Map, Value, json};

pub struct GeneralBackend {
    context: CliContext,
    owner: String,
    cube: String,
    client: crate::memos_general_vectors::Store,
    dimension: usize,
    binding: crate::memos_reader_factory::ReaderBinding,
    model: crate::memos_llm_factory::ModelLlm,
}
impl GeneralBackend {
    /// Replay a persisted migration plan without overwriting records that were
    /// edited since a previous partial copy. Remote requests are not a transaction.
    pub fn copy_missing_items(
        &self,
        items: Vec<TextualMemoryItem>,
    ) -> Result<(Vec<String>, usize), String> {
        self.authorize(true)?;
        let items = items
            .into_iter()
            .map(|item| self.bind_item(item))
            .collect::<Result<Vec<_>, _>>()?;
        let ids = items.iter().map(|item| item.id.clone()).collect::<Vec<_>>();
        let desired = items
            .iter()
            .map(|item| Ok((item.id.clone(), item.to_dict_checked()?)))
            .collect::<Result<std::collections::BTreeMap<_, _>, String>>()?;
        if desired.len() != items.len() {
            return Err(t("cli.memosGeneralCubeRuntime.duplicateMigrationRecordId"));
        }
        let mut present = std::collections::HashSet::new();
        for chunk in ids.chunks(128) {
            self.authorize(true)?;
            for point in self.client.get_by_ids(chunk)? {
                let existing = self.decode(&point)?.to_dict_checked()?;
                if !chunk.contains(&point.id) || desired.get(&point.id) != Some(&existing) {
                    return Err(t("cli.memosGeneralCubeRuntime.migrationConflict"));
                }
                self.validate_vector(&point)?;
                present.insert(point.id);
            }
        }
        let already_present = present.len();
        let missing = items
            .into_iter()
            .filter(|item| !present.contains(&item.id))
            .collect::<Vec<_>>();
        for chunk in missing.chunks(128) {
            self.add(chunk.to_vec())?;
        }
        self.authorize(true)?;
        Ok((ids, already_present))
    }
    pub fn new(
        context: &CliContext,
        config: &MemoryConfigFactory,
        owner: &str,
        cube: &str,
    ) -> Result<Self, String> {
        let embedder = config
            .embedder
            .as_ref()
            .ok_or_else(|| t("cli.memosGeneralCubeRuntime.embedderMissing"))?;
        let (client, dimension) = crate::memos_general_vectors::Store::new(
            context,
            config
                .vector_db
                .as_ref()
                .ok_or_else(|| t("cli.memosGeneralCubeRuntime.vectorConfigMissing"))?,
            embedder.common.embedding_dims,
        )?;
        let model_config = config
            .extractor_llm
            .clone()
            .ok_or_else(|| t("cli.memosGeneralCubeRuntime.extractorMissing"))?;
        let mut execution = context.clone();
        execution.runtime_config.project.legacy_extra.insert("memoryReader".into(), json!({"backend":"simple_struct","config":{
            "llm":model_config.to_value(),"embedder":embedder.to_value(),"chunker":{"backend":"markdown","config":{}}
        }}));
        Ok(Self {
            client,
            binding: crate::memos_reader_factory::bind(&execution)?,
            model: crate::memos_llm_factory::ModelLlm::from_context(context, model_config)?,
            context: context.clone(),
            owner: owner.into(),
            cube: cube.into(),
            dimension,
        })
    }
    fn authorize(&self, write: bool) -> Result<(), String> {
        if write && !self.context.allow_write {
            return Err(t("cli.memosGeneralCubeRuntime.writesDisabled"));
        }
        crate::memory::validate_graph_scope_access(&self.context, &self.owner, &self.cube, write)
    }
    fn scope(&self) -> Map<String, Value> {
        json!({"metadata.user_id":self.owner,"metadata.mem_cube_id":self.cube})
            .as_object()
            .unwrap()
            .clone()
    }
    fn bind_item(&self, mut item: TextualMemoryItem) -> Result<TextualMemoryItem, String> {
        item.to_dict_checked()?;
        for (key, expected) in [("user_id", &self.owner), ("mem_cube_id", &self.cube)] {
            if item
                .metadata
                .get(key)
                .is_some_and(|v| !v.is_null() && v.as_str() != Some(expected.as_str()))
            {
                return Err(t("cli.memosGeneralCubeRuntime.ownershipMismatch"));
            }
            item.metadata[key] = json!(expected);
        }
        Ok(item)
    }
    fn decode(&self, point: &VectorItem) -> Result<TextualMemoryItem, String> {
        let payload = point
            .payload
            .as_ref()
            .ok_or_else(|| t("cli.memosGeneralCubeRuntime.payloadMissing"))?;
        let item = TextualMemoryItem::from_dict_checked(&Value::Object(payload.clone()))?;
        if item.id != point.id
            || item.metadata["user_id"] != self.owner
            || item.metadata["mem_cube_id"] != self.cube
        {
            return Err(t("cli.memosGeneralCubeRuntime.identityMismatch"));
        }
        Ok(item)
    }
    fn validate_vector(&self, point: &VectorItem) -> Result<(), String> {
        let vector = point
            .vector
            .as_ref()
            .ok_or_else(|| t("cli.memosGeneralCubeRuntime.snapshotVectorMissing"))?;
        if vector.len() != self.dimension || vector.iter().any(|n| !n.is_finite()) {
            return Err(t("cli.memosGeneralCubeRuntime.vectorInvalid"));
        }
        self.decode(point).map(|_| ())
    }
    fn check_existing(&self, ids: &[String]) -> Result<(), String> {
        for point in self.client.get_by_ids(ids)? {
            if !ids.contains(&point.id) {
                return Err(t("cli.memosGeneralCubeRuntime.unrequestedId"));
            }
            self.decode(&point)?;
        }
        Ok(())
    }
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f64>>, String> {
        self.authorize(false)?;
        let batch = crate::memos_reader_factory::embedding_client(&self.binding)?.embed(texts)?;
        if batch.vectors.len() != texts.len()
            || batch
                .vectors
                .iter()
                .any(|v| v.len() != self.dimension || v.iter().any(|n| !n.is_finite()))
        {
            return Err(t("cli.memosGeneralCubeRuntime.embedderInvalidVectors"));
        }
        Ok(batch.vectors)
    }
    fn extract_one(
        &self,
        messages: &[Value],
        info: &Map<String, Value>,
        session: &str,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        self.authorize(true)?;
        let prompt = poem_memory::memos_general_text::extraction_prompt(messages)?;
        let poem_memory::memos_openai::Completion::Text(response) =
            self.model.generate_for_operation(
                "memory_extract",
                &json!([{"role":"user","content":prompt}]),
                &Default::default(),
            )?
        else {
            return Err(t("cli.memosGeneralCubeRuntime.extractionRequiresText"));
        };
        let mut items = poem_memory::memos_general_text::parse_extraction(&response)?;
        for item in &mut items {
            for (key, value) in info {
                item.metadata[key] = value.clone();
            }
            item.metadata["session_id"] = json!(session);
            *item = self.bind_item(item.clone())?;
            item.to_dict_checked()?;
        }
        self.authorize(true)?;
        Ok(items)
    }
}
impl TextualMemoryBackend for GeneralBackend {
    fn initialize(&self) -> Result<(), String> {
        self.authorize(true)?;
        self.client.initialize()
    }
    fn get(&self, id: &str) -> Result<Option<TextualMemoryItem>, String> {
        self.authorize(false)?;
        poem_memory::memos::validate_item_id(id)?;
        let item = self
            .client
            .get_by_id(id)?
            .map(|point| {
                if point.id != id {
                    return Err(t("cli.memosGeneralCubeRuntime.unrequestedId"));
                }
                self.decode(&point)
            })
            .transpose()?;
        self.authorize(false)?;
        Ok(item)
    }
    fn get_all(&self) -> Result<Vec<TextualMemoryItem>, String> {
        self.authorize(false)?;
        let items = self
            .client
            .get_by_filter(&self.scope(), 512)?
            .iter()
            .map(|p| self.decode(p))
            .collect::<Result<_, _>>()?;
        self.authorize(false)?;
        Ok(items)
    }
    fn add(&self, items: Vec<TextualMemoryItem>) -> Result<(), String> {
        self.authorize(true)?;
        if items.len() > 10000 {
            return Err(t("cli.memosGeneralCubeRuntime.addExceedsLimit"));
        }
        let items = items
            .into_iter()
            .map(|i| self.bind_item(i))
            .collect::<Result<Vec<_>, _>>()?;
        if items.is_empty() {
            return Ok(());
        }
        let mut seen = std::collections::HashSet::new();
        if items.iter().any(|item| !seen.insert(&item.id)) {
            return Err(t("cli.memosGeneralCubeRuntime.duplicateMemoryId"));
        }
        self.check_existing(&items.iter().map(|i| i.id.clone()).collect::<Vec<_>>())?;
        let vectors = self.embed(&items.iter().map(|i| i.memory.clone()).collect::<Vec<_>>())?;
        let points = items
            .into_iter()
            .zip(vectors)
            .map(|(item, vector)| {
                Ok(VectorItem {
                    id: item.id.clone(),
                    vector: Some(vector),
                    payload: Some(item.to_dict_checked()?.as_object().unwrap().clone()),
                    score: None,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        self.authorize(true)?;
        self.client.add(&points)
    }
    fn update(&self, id: &str, mut item: TextualMemoryItem) -> Result<(), String> {
        poem_memory::memos::validate_item_id(id)?;
        item.id = id.into();
        self.add(vec![item])
    }
    fn delete(&self, ids: &[String]) -> Result<(), String> {
        self.authorize(true)?;
        self.client.delete_scoped(ids, &self.scope())
    }
    fn search(&self, query: &str, top_k: usize) -> Result<Vec<TextualMemoryItem>, String> {
        self.authorize(false)?;
        if top_k > 10000 {
            return Err(t("cli.memosGeneralCubeRuntime.topKExceedsLimit"));
        }
        if top_k == 0 {
            return Ok(Vec::new());
        }
        let vectors = self.embed(&[query.into()])?;
        let mut points = self.client.search(&vectors[0], top_k, &self.scope())?;
        points.sort_by(|a, b| b.score.unwrap_or(0.0).total_cmp(&a.score.unwrap_or(0.0)));
        let items = points
            .iter()
            .map(|p| self.decode(p))
            .collect::<Result<_, _>>()?;
        self.authorize(false)?;
        Ok(items)
    }
    fn search_context(
        &self,
        query: &str,
        top_k: usize,
        mode: &str,
        search: &poem_memory::memos_cube::SearchContext,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        search.validate()?;
        // Upstream GeneralTextMemory.search accepts info/kwargs without filtering.
        self.search_mode(query, top_k, mode)
    }
    fn export_snapshot(&self) -> Result<Value, String> {
        self.authorize(false)?;
        let points = self.client.get_by_filter(&self.scope(), 512)?;
        for point in &points {
            self.validate_vector(point)?;
        }
        self.authorize(false)?;
        serde_json::to_value(points).map_err(|e| e.to_string())
    }
    fn import_snapshot(&self, snapshot: Value) -> Result<(), String> {
        self.authorize(true)?;
        let points: Vec<VectorItem> =
            serde_json::from_value(snapshot).map_err(|e| e.to_string())?;
        if points.len() > 10000 {
            return Err(t("cli.memosGeneralCubeRuntime.snapshotExceedsLimit"));
        }
        let mut seen = std::collections::HashSet::new();
        for point in &points {
            self.validate_vector(point)?;
            if !seen.insert(&point.id) {
                return Err(t("cli.memosGeneralCubeRuntime.duplicateSnapshotId"));
            }
        }
        self.check_existing(&points.iter().map(|p| p.id.clone()).collect::<Vec<_>>())?;
        self.authorize(true)?;
        self.client.add(&points)
    }
    fn get_memory(
        &self,
        conversations: &[Vec<Value>],
        msg_type: &str,
        info: &Map<String, Value>,
        max_workers: usize,
    ) -> Result<CubeExtraction, String> {
        self.authorize(true)?;
        if !matches!(msg_type, "chat" | "conversation")
            || !(1..=32).contains(&max_workers)
            || conversations.len() > 1000
            || serde_json::to_vec(conversations)
                .map_err(|e| e.to_string())?
                .len()
                > 16 * 1024 * 1024
        {
            return Err(t("cli.memosGeneralCubeRuntime.invalidExtractionInput"));
        }
        let session = crate::memory::current_memory_session_id(&self.context)
            .map_err(|e| e.to_string())?
            .as_str()
            .to_owned();
        for (key, expected) in [
            ("user_id", self.owner.as_str()),
            ("mem_cube_id", self.cube.as_str()),
            ("session_id", session.as_str()),
        ] {
            if info
                .get(key)
                .is_some_and(|v| !v.is_null() && v.as_str() != Some(expected))
            {
                return Err(t("cli.memosGeneralCubeRuntime.extractionContextMismatch"));
            }
        }
        for conversation in conversations {
            if conversation.len() > 10000 {
                return Err(t("cli.memosGeneralCubeRuntime.conversationExceedsLimit"));
            }
            poem_memory::memos_general_text::extraction_prompt(conversation)?;
        }
        let next = std::sync::atomic::AtomicUsize::new(0);
        let results = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|scope| -> Result<(), String> {
            let mut handles = Vec::new();
            for _ in 0..max_workers.min(conversations.len()) {
                handles.push(scope.spawn(|| {
                    loop {
                        let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(conversation) = conversations.get(index) else {
                            break;
                        };
                        let result = self.extract_one(conversation, info, &session);
                        results.lock().unwrap().push((index, result));
                    }
                }));
            }
            let mut failed = false;
            for handle in handles {
                if handle.join().is_err() {
                    failed = true;
                }
            }
            if failed {
                Err(t("cli.memosGeneralCubeRuntime.extractionWorkerFailed"))
            } else {
                Ok(())
            }
        })?;
        let mut results = results
            .into_inner()
            .map_err(|_| t("cli.memosGeneralCubeRuntime.extractionResultsUnavailable"))?;
        results.sort_by_key(|(index, _)| *index);
        let mut report = CubeExtraction::default();
        for (index, result) in results {
            match result {
                Ok(items) => report.memories.extend(items),
                Err(error) => report
                    .failures
                    .push(json!({"conversation_index":index,"error":error})),
            }
        }
        self.authorize(true)?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, Read, Write},
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
    };
    #[test]
    fn general_cube_executes_models_vectors_snapshots_and_shared_revocation_over_http() {
        general_lifecycle("qdrant");
    }
    #[test]
    fn general_milvus_cube_executes_models_vectors_snapshots_cloning_and_revocation_over_http() {
        general_lifecycle("milvus");
    }
    fn general_lifecycle(backend: &'static str) {
        fn scope_cube(filter: &Value) -> Option<&str> {
            if filter["key"] == "metadata.mem_cube_id" {
                return filter["match"]["value"].as_str();
            }
            filter["must"].as_array()?.iter().find_map(scope_cube)
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let received = requests.clone();
        let corrupt_lookup = Arc::new(AtomicBool::new(false));
        let corrupt_response = corrupt_lookup.clone();
        let corrupt_scope = Arc::new(AtomicBool::new(false));
        let corrupt_scope_response = corrupt_scope.clone();
        let fail_write = Arc::new(AtomicBool::new(false));
        let fail_write_response = fail_write.clone();
        let server = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(45);
            let mut points = std::collections::BTreeMap::<String, Value>::new();
            while !stopping.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
                let (socket, _) = match listener.accept() {
                    Ok(value) => value,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        continue;
                    }
                    Err(e) => panic!("{e}"),
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut reader = std::io::BufReader::new(socket);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let request_line = line.clone();
                let mut length = 0;
                loop {
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((key, value)) = line.split_once(':') {
                        if key.eq_ignore_ascii_case("content-length") {
                            length = value.trim().parse().unwrap();
                        }
                    }
                }
                let mut bytes = vec![0; length];
                reader.read_exact(&mut bytes).unwrap();
                let body: Value = if bytes.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_slice(&bytes).unwrap()
                };
                let mut words = request_line.split_whitespace();
                let method = words.next().unwrap();
                let path = words.next().unwrap().split('?').next().unwrap();
                received
                    .lock()
                    .unwrap()
                    .push((request_line.clone(), body.clone()));
                let response = if ((path.ends_with("/points") && method == "PUT") || path.ends_with("/entities/upsert")) && fail_write_response.swap(false,Ordering::SeqCst) {
                    json!({"code":500,"status":"error","message":"injected migration write failure"})
                } else if path == "/v1/embeddings" {
                    json!({"model":"embed","data":body["input"].as_array().unwrap().iter().enumerate().map(|(index,_)|json!({"index":index,"embedding":[0.25,0.75]})).collect::<Vec<_>>()})
                } else if path == "/v1/chat/completions" {
                    json!({"choices":[{"message":{"content":r#"{"memory list":[{"key":"flower","value":"orchid","tags":["plant"]}]}"#},"finish_reason":"stop"}]})
                } else if path.contains("/vectordb/") {
                    let data = if path.ends_with("/collections/has") { json!({"has":false}) }
                    else if path.ends_with("/entities/upsert") {
                        let rows = body["data"].as_array().unwrap();
                        for point in rows {
                            let payload = &point["payload"];
                            assert_eq!(payload["user_id"], payload["item"]["metadata"]["user_id"]);
                            assert_eq!(payload["mem_cube_id"], payload["item"]["metadata"]["mem_cube_id"]);
                            assert_eq!(point["id"], payload["item"]["id"]);
                            points.insert(point["id"].as_str().unwrap().into(), point.clone());
                        }
                        json!({"upsertCount":rows.len()})
                    } else if path.ends_with("/entities/get") {
                        let mut rows = body["id"].as_array().unwrap().iter().filter_map(|id| points.get(id.as_str().unwrap()).cloned()).collect::<Vec<_>>();
                        if corrupt_response.swap(false, Ordering::SeqCst) {
                            rows[0]["id"] = json!("22222222-2222-4222-8222-222222222222");
                            rows[0]["payload"]["item"]["id"] = rows[0]["id"].clone();
                        }
                        if corrupt_scope_response.swap(false, Ordering::SeqCst) {
                            rows[0]["payload"]["mem_cube_id"] = json!("foreign-cube");
                        }
                        json!(rows)
                    } else if path.ends_with("/entities/query") || path.ends_with("/entities/search") {
                        let filter = body["filter"].as_str().unwrap();
                        assert!(filter.contains("payload[\"user_id\"]") && filter.contains("payload[\"mem_cube_id\"]"));
                        assert!(!filter.contains("metadata.user_id"));
                        let cube = if filter.contains("\"destination\"") { "destination" } else { "general" };
                        let offset = body["offset"].as_u64().unwrap_or(0) as usize;
                        let limit = body["limit"].as_u64().unwrap() as usize;
                        let rows = points.values().filter(|point| point["payload"]["mem_cube_id"] == cube).skip(offset).take(limit).cloned()
                            .map(|mut point| { point["distance"] = json!(0.25); point }).collect::<Vec<_>>();
                        json!(rows)
                    } else if path.ends_with("/entities/delete") {
                        let filter = body["filter"].as_str().unwrap();
                        assert!(filter.contains("payload[\"user_id\"]") && filter.contains("payload[\"mem_cube_id\"]"));
                        let ids = filter.strip_prefix("id in ").unwrap().split_once(" and ").unwrap().0;
                        for id in serde_json::from_str::<Vec<String>>(ids).unwrap() { points.remove(&id); }
                        json!({})
                    } else { json!({}) };
                    json!({"code":0,"data":data})
                } else {
                    let result = if path == "/collections" { json!({"collections":[]}) }
                    else if path.ends_with("/points/query") || path.ends_with("/points/scroll") {
                        let filter = body["filter"].to_string();
                        assert!(filter.contains("metadata.user_id") && filter.contains("metadata.mem_cube_id"));
                        let cube = scope_cube(&body["filter"]).unwrap();
                        let values = points.values().filter(|point| point["payload"]["metadata"]["mem_cube_id"] == cube).cloned().map(|mut p| { p["score"] = json!(0.75); p }).collect::<Vec<_>>();
                        json!({"points":values,"next_page_offset":null})
                    } else if path.ends_with("/points/delete") {
                        let filter = body["filter"].to_string();
                        assert!(filter.contains("metadata.user_id") && filter.contains("metadata.mem_cube_id"));
                        for id in body["filter"]["must"][0]["has_id"].as_array().unwrap() { points.remove(id.as_str().unwrap()); }
                        json!({"status":"completed"})
                    } else if path.ends_with("/points") && method == "PUT" {
                        for point in body["points"].as_array().unwrap() {
                            assert_eq!(point["payload"]["metadata"]["user_id"], "alice");
                            assert!(matches!(point["payload"]["metadata"]["mem_cube_id"].as_str(), Some("general" | "destination")));
                            assert!(point["payload"]["memory"].is_string());
                            points.insert(point["id"].as_str().unwrap().into(), point.clone());
                        }
                        json!({"status":"completed"})
                    } else if path.ends_with("/points") {
                        let mut values = body["ids"].as_array().unwrap().iter().filter_map(|id| points.get(id.as_str().unwrap()).cloned()).collect::<Vec<_>>();
                        if corrupt_response.swap(false, Ordering::SeqCst) {
                            values[0]["id"] = json!("22222222-2222-4222-8222-222222222222");
                            values[0]["payload"]["id"] = values[0]["id"].clone();
                        }
                        json!(values)
                    } else { json!(true) };
                    json!({"result":result,"status":"ok"})
                }.to_string();
                write!(reader.get_mut(), "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", response.len(), response).unwrap();
            }
        });
        let directory = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(directory.path().to_path_buf());
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context.runtime_config.project.api.provider = Some("openai".into());
        context.runtime_config.project.api.format = "openai".into();
        context.runtime_config.project.api.base_url = Some(format!("{endpoint}/v1"));
        context.runtime_config.project.api.api_key = Some("fixture".into());
        context.runtime_config.project.api.model = Some("extract".into());
        context.config.insert("userId".into(), "alice".into());
        let mut config = json!({"user_id":"alice","cube_id":"general","text_mem":{"backend":"general_text","config":{
            "extractor_llm":{"backend":"openai","config":{"model_name_or_path":"extract","api_key":"fixture","api_base":format!("{endpoint}/v1"),"rate_limit":{"enabled":false}}},
            "embedder":{"backend":"universal_api","config":{"provider":"openai","model_name_or_path":"embed","api_key":"fixture","base_url":format!("{endpoint}/v1"),"embedding_dims":2}},
            "vector_db":{"backend":"qdrant","config":{"collection_name":"general","url":endpoint,"vector_dimension":2}}
        }}});
        if backend == "milvus" {
            config["text_mem"]["config"]["vector_db"] = json!({"backend":"milvus","config":{
                "collection_name":["general"],"uri":endpoint,"vector_dimension":2
            }});
        }
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryCubes".into(), json!({"general":config}));
        let session = poem_protocol::SessionId::new("general-vector").unwrap();
        let access = crate::memory::memory_access_context(&context, &session);
        let path = crate::memory::persistent_memory_database_path(&context);
        let setup_access = access.clone();
        let setup_path = path.clone();
        crate::memory::run_memory_async(
            async move {
                if let Some(parent) = setup_path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(setup_path).await?;
                store.ensure_memos_identity(&setup_access).await?;
                store
                    .create_memos_user(
                        &setup_access,
                        "bob",
                        "Bob",
                        poem_db::memos_users::UserRole::User,
                    )
                    .await
            },
            context.timeout,
        )
        .unwrap();
        let facade = crate::memos_service_runtime::MosFacade::new(context.clone(), session.clone());
        let slot = poem_memory::memos_cube::MemoryType::Text;
        facade.cube_register("general", slot, None).unwrap();
        facade.cube_initialize("general", slot).unwrap();
        let before = requests.lock().unwrap().len();
        assert!(
            facade
                .cube_get_memory(
                    "general",
                    slot,
                    &[
                        vec![json!({"role":"user","content":"valid"})],
                        vec![json!({"role":"user","content":42})]
                    ],
                    "chat",
                    &Default::default(),
                    2
                )
                .is_err()
        );
        assert_eq!(requests.lock().unwrap().len(), before);
        let result = facade
            .cube_ingest(
                "general",
                slot,
                &[vec![json!({"role":"user","content":"orchid"})]],
                "chat",
                &Default::default(),
                2,
            )
            .unwrap();
        assert!(result.complete, "{:?}", result.extraction.failures);
        let id = result.ids[0].clone();
        assert_eq!(
            facade
                .cube_get("general", slot, &id)
                .unwrap()
                .unwrap()
                .memory,
            "orchid"
        );
        corrupt_lookup.store(true, Ordering::SeqCst);
        assert!(facade.cube_get("general", slot, &id).is_err());
        if backend == "milvus" {
            corrupt_scope.store(true, Ordering::SeqCst);
            assert!(facade.cube_get("general", slot, &id).is_err());
            assert!(facade.cube_get("general", slot, &id).unwrap().is_some());
        }
        assert_eq!(
            facade.cube_search("general", slot, "flower", 5).unwrap()[0].id,
            id
        );
        let mut item = facade.cube_get("general", slot, &id).unwrap().unwrap();
        item.memory = "updated orchid".into();
        facade.cube_update("general", slot, &id, item).unwrap();
        let dump = directory.path().join("dump");
        facade.cube_dump_to_dir("general", &dump, None).unwrap();
        let snapshot = facade.cube_export("general", slot).unwrap();
        assert_eq!(snapshot[0]["payload"]["memory"], "updated orchid");
        assert_eq!(snapshot[0]["vector"], json!([0.25, 0.75]));
        facade.cube_delete("general", slot, &[id.clone()]).unwrap();
        assert!(facade.cube_get_all("general", slot).unwrap().is_empty());
        facade.cube_load_from_dir("general", &dump, None).unwrap();
        let reopened =
            crate::memos_service_runtime::MosFacade::new(context.clone(), session.clone());
        assert_eq!(
            reopened
                .cube_get("general", slot, &id)
                .unwrap()
                .unwrap()
                .memory,
            "updated orchid"
        );
        let grant_path = path.clone();
        let grant_access = access.clone();
        crate::memory::run_memory_async(
            async move {
                poem_db::sqlite_async::SqliteMemoryStore::new(grant_path)
                    .await?
                    .grant_memos_cube(&grant_access, "general", "bob")
                    .await
            },
            context.timeout,
        )
        .unwrap();
        let mut shared_context = context.clone();
        shared_context.config.insert("userId".into(), "bob".into());
        let parsed = poem_config::memos_cube_config::GeneralMemCubeConfig::parse(
            &shared_context.runtime_config.project.legacy_extra["memoryCubes"]["general"],
            &Default::default(),
        )
        .unwrap();
        let retained =
            GeneralBackend::new(&shared_context, &parsed.text_mem, "alice", "general").unwrap();
        let shared = crate::memos_service_runtime::MosFacade::new(shared_context, session);
        assert_eq!(shared.cube_get_all("general", slot).unwrap().len(), 1);
        assert!(retained.get(&id).unwrap().is_some());
        assert!(
            shared
                .cube_add("general", slot, vec![TextualMemoryItem::new("denied")])
                .is_err()
        );
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                store.revoke_memos_cube(&access, "general", "bob").await?;
                store
                    .create_and_register_owned_memos_cube(&access, "destination")
                    .await
            },
            context.timeout,
        )
        .unwrap();
        assert!(shared.cube_get_all("general", slot).is_err());
        assert!(retained.get(&id).is_err());
        let source = crate::memos_cube_runtime::from_config(facade.context(), parsed).unwrap();
        let cloned = source
            .clone_as_with_runtime_and_ids(
                "alice",
                "destination",
                poem_memory::memos_cube::CloneMemoryIds::Regenerate,
                |config| crate::memos_cube_runtime::from_config(facade.context(), config),
            )
            .unwrap();
        let cloned_items = cloned.get_all("alice").unwrap();
        assert_eq!(cloned_items.len(), 1);
        assert_ne!(cloned_items[0].id, id);
        assert_eq!(cloned_items[0].metadata["mem_cube_id"], "destination");
        assert_eq!(cloned_items[0].memory, "updated orchid");
        let snapshot = cloned.export_of("alice", slot).unwrap();
        assert_eq!(snapshot[0]["id"], snapshot[0]["payload"]["id"]);
        assert_eq!(snapshot[0]["vector"], json!([0.25, 0.75]));
        assert_eq!(facade.cube_get_all("general", slot).unwrap().len(), 1);
        assert!(facade.cube_get("general", slot, &id).unwrap().is_some());
        // Reproduce the old SQLite representation without reopening the now
        // prohibited general_text-as-naive installation API.
        let mut legacy_item = TextualMemoryItem::new("legacy recovery orchid");
        legacy_item.metadata["user_id"] = json!("alice");
        legacy_item.metadata["mem_cube_id"] = json!("legacy");
        legacy_item.metadata["working_binding"] = json!(legacy_item.id);
        let original_snapshot = json!([legacy_item]);
        let mut legacy_config = poem_config::memos_cube_config::GeneralMemCubeConfig::parse(
            &context.runtime_config.project.legacy_extra["memoryCubes"]["general"],
            &Default::default(),
        )
        .unwrap()
        .to_value();
        legacy_config["cube_id"] = json!("legacy");
        let migration_path = crate::memory::persistent_memory_database_path(&context);
        let setup_path = migration_path.clone();
        let migration_access =
            crate::memory::memory_access_context(facade.context(), facade.session_id());
        let setup_access = migration_access.clone();
        let setup_snapshot = original_snapshot.clone();
        crate::memory::run_memory_async(async move {
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(&setup_path).await?;
            let config = json!({"model_schema":"memos.configs.mem_cube.GeneralMemCubeConfig","user_id":"alice","cube_id":"legacy",
                "text_mem":{"backend":"naive_text"},"act_mem":{"backend":"uninitialized"},"para_mem":{"backend":"uninitialized"},"pref_mem":{"backend":"uninitialized"}});
            store.install_local_memos_cube(&setup_access,&config,&setup_snapshot,"historical-local").await?;
            let pool = sqlx::SqlitePool::connect_with(sqlx::sqlite::SqliteConnectOptions::new().filename(&setup_path)).await?;
            sqlx::query("UPDATE memos_local_cubes SET config=? WHERE cube_id='legacy'").bind(legacy_config.to_string()).execute(&pool).await?;
            Ok(())
        },context.timeout).unwrap();
        assert!(facade.cube_get_all("legacy", slot).is_err());
        fail_write.store(true, Ordering::SeqCst);
        assert!(
            facade
                .cube_migrate_legacy_local("legacy", "general")
                .is_err()
        );
        assert_eq!(facade.cube_get_all("general", slot).unwrap().len(), 1);
        let reopened = crate::memos_service_runtime::MosFacade::new(
            context.clone(),
            facade.session_id().clone(),
        );
        let migrated = reopened
            .cube_migrate_legacy_local("legacy", "general")
            .unwrap();
        assert_eq!(migrated.ids.len(), 1);
        assert_ne!(migrated.ids[0], legacy_item.id);
        assert_eq!(migrated.already_present, 0);
        let repeated = reopened
            .cube_migrate_legacy_local("legacy", "general")
            .unwrap();
        assert_eq!(repeated.ids, migrated.ids);
        assert_eq!(repeated.already_present, 1);
        let mut recovered = reopened
            .cube_get("general", slot, &migrated.ids[0])
            .unwrap()
            .unwrap();
        assert_eq!(recovered.metadata["working_binding"], migrated.ids[0]);
        assert_eq!(recovered.memory, legacy_item.memory);
        recovered.memory = "target edited after migration".into();
        reopened
            .cube_update("general", slot, &migrated.ids[0], recovered)
            .unwrap();
        assert!(
            reopened
                .cube_migrate_legacy_local("legacy", "general")
                .is_err()
        );
        assert_eq!(
            reopened
                .cube_get("general", slot, &migrated.ids[0])
                .unwrap()
                .unwrap()
                .memory,
            "target edited after migration"
        );
        let legacy = crate::memory::run_memory_async(
            async move {
                poem_db::sqlite_async::SqliteMemoryStore::new(migration_path)
                    .await?
                    .local_memos_cube(&migration_access, "legacy")
                    .await
            },
            context.timeout,
        )
        .unwrap()
        .unwrap();
        assert_eq!(legacy.snapshot, original_snapshot);
        assert_eq!(legacy.version, 0);
        stop.store(true, Ordering::SeqCst);
        server.join().unwrap();
        let requests = requests.lock().unwrap();
        assert!(
            requests
                .iter()
                .any(|(line, _)| line.contains("/v1/embeddings"))
        );
        let model = requests
            .iter()
            .find(|(line, _)| line.contains("/v1/chat/completions"))
            .unwrap();
        // messages[0] is the system prompt; the rendered conversation source is the user message.
        assert!(
            model.1["messages"][1]["content"]
                .as_str()
                .unwrap()
                .contains("user:orchid")
        );
    }
}
