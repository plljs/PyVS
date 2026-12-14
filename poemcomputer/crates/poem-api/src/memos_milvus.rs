//! Native MemOS Milvus contract over Milvus REST v2 (server 2.5+ for BM25).
//! gRPC, Milvus Lite files and query_iterator snapshots are not provided by this transport.
use poem_sandbox::NetworkGuard;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::HashSet,
    io::Read,
    net::{SocketAddr, ToSocketAddrs},
    time::{Duration, Instant},
};
#[path = "memos_milvus_filter.rs"]
mod filter;
const MAX_BODY: usize = 16 * 1024 * 1024;
const MAX_WINDOW: usize = 16_383;
const OUTPUT_FIELDS: &[&str] = &["id", "memory", "original_text", "vector", "payload"];
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct MilvusItem {
    pub id: String,
    #[serde(default)]
    pub memory: Option<String>,
    #[serde(default)]
    pub original_text: Option<String>,
    #[serde(default)]
    pub vector: Option<Vec<f64>>,
    #[serde(default)]
    pub payload: Map<String, Value>,
    #[serde(default)]
    pub score: Option<f64>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchKind {
    Dense,
    Sparse,
    Hybrid,
}
pub struct Milvus {
    endpoint: reqwest::Url,
    dimension: usize,
    metric: &'static str,
    authentication: Option<reqwest::header::HeaderValue>,
    guard: NetworkGuard,
    timeout: Duration,
}
impl Milvus {
    pub fn new(
        endpoint: &str,
        dimension: usize,
        distance: &str,
        username: String,
        password: String,
        guard: NetworkGuard,
    ) -> Result<Self, String> {
        let endpoint = reqwest::Url::parse(endpoint).map_err(|_| "invalid Milvus REST endpoint")?;
        if !matches!(endpoint.scheme(), "http" | "https")
            || endpoint.host_str().is_none()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            return Err("Milvus requires a credential-free HTTP(S) REST endpoint; gRPC and Lite URIs are unsupported".into());
        }
        if dimension == 0 || dimension > 32768 {
            return Err("invalid Milvus vector dimension".into());
        }
        let metric = match distance {
            "cosine" => "COSINE",
            "euclidean" => "L2",
            "dot" => "IP",
            _ => return Err("unsupported Milvus distance metric".into()),
        };
        if username.contains(':') || (username.is_empty() != password.is_empty()) {
            return Err("Milvus REST authentication requires a username/password pair".into());
        }
        let authentication = if username.is_empty() {
            None
        } else {
            Some(
                reqwest::header::HeaderValue::from_str(&format!("Bearer {username}:{password}"))
                    .map_err(|_| "invalid Milvus authentication value")?,
            )
        };
        guard
            .check_url(endpoint.as_str())
            .map_err(|_| "Milvus endpoint blocked by network policy")?;
        if !guard.should_bypass_proxy(endpoint.host_str().unwrap().trim_matches(['[', ']']))
            && guard.proxy_for(endpoint.as_str()).is_some()
        {
            return Err("Milvus proxy transport requires pinned target tunnels and is unsupported by this REST adapter".into());
        }
        Ok(Self {
            endpoint,
            dimension,
            metric,
            authentication,
            guard,
            timeout: Duration::from_secs(30),
        })
    }
    pub fn with_timeout(mut self, timeout: Duration) -> Result<Self, String> {
        if timeout.is_zero() {
            return Err("Milvus timeout must be positive".into());
        }
        self.timeout = timeout;
        Ok(self)
    }
    fn deadline(&self) -> Result<Instant, String> {
        Instant::now()
            .checked_add(self.timeout)
            .ok_or("Milvus deadline overflow".into())
    }
    fn remaining(deadline: Instant) -> Result<Duration, String> {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|duration| !duration.is_zero())
            .ok_or("Milvus deadline exceeded".into())
    }
    fn collection(name: &str) -> Result<(), String> {
        if name.is_empty()
            || name.len() > 255
            || !name.as_bytes()[0].is_ascii_alphabetic() && name.as_bytes()[0] != b'_'
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return Err("invalid Milvus collection name".into());
        }
        Ok(())
    }
    fn vector(&self, vector: &[f64]) -> Result<(), String> {
        if vector.len() != self.dimension
            || vector
                .iter()
                .any(|value| !value.is_finite() || value.abs() > f32::MAX as f64)
        {
            return Err("invalid Milvus vector dimension or Float32 values".into());
        }
        Ok(())
    }
    fn ids(ids: &[String]) -> Result<(), String> {
        if ids.len() > 1024 {
            return Err("Milvus ID batch exceeds limit".into());
        }
        for id in ids {
            uuid::Uuid::parse_str(id).map_err(|_| "Milvus ID must be a UUID")?;
        }
        Ok(())
    }
    fn resolved(
        &self,
        host: &str,
        port: u16,
        deadline: Instant,
    ) -> Result<Vec<SocketAddr>, String> {
        let host = host.trim_matches(['[', ']']).to_owned();
        let addresses = if let Ok(ip) = host.parse::<std::net::IpAddr>() {
            vec![SocketAddr::new(ip, port)]
        } else {
            let (sender, receiver) = std::sync::mpsc::sync_channel(1);
            std::thread::Builder::new()
                .name("memos-milvus-dns".into())
                .spawn(move || {
                    let result = (host.as_str(), port)
                        .to_socket_addrs()
                        .map(|values| values.take(32).collect::<Vec<_>>());
                    let _ = sender.send(result);
                })
                .map_err(|_| "Milvus DNS initialization failed")?;
            receiver
                .recv_timeout(Self::remaining(deadline)?)
                .map_err(|_| "Milvus DNS deadline exceeded")?
                .map_err(|_| "Milvus name resolution failed")?
        };
        if addresses.is_empty() {
            return Err("Milvus name resolution returned no addresses".into());
        }
        for address in &addresses {
            self.guard
                .check_url(&format!("{}://{address}", self.endpoint.scheme()))
                .map_err(|_| "Milvus resolved address blocked by network policy")?;
        }
        Ok(addresses)
    }
    fn request_at(&self, path: &str, body: Value, deadline: Instant) -> Result<Value, String> {
        let mut url = self.endpoint.clone();
        let base = self.endpoint.path().trim_end_matches('/');
        let base = base.strip_suffix("/v2/vectordb").unwrap_or(base);
        url.set_path(&format!("{base}/v2/vectordb/{path}"));
        self.guard
            .check_url(url.as_str())
            .map_err(|_| "Milvus request blocked by network policy")?;
        let bytes =
            serde_json::to_vec(&body).map_err(|_| "Milvus request JSON serialization failed")?;
        if bytes.len() > MAX_BODY {
            return Err("Milvus request body exceeds limit".into());
        }
        let host = url.host_str().ok_or("invalid Milvus host")?;
        let port = url.port_or_known_default().ok_or("invalid Milvus port")?;
        let addresses = self.resolved(host, port, deadline)?;
        let builder = reqwest::blocking::Client::builder()
            .timeout(Self::remaining(deadline)?)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .resolve_to_addrs(host.trim_matches(['[', ']']), &addresses);
        if !self
            .guard
            .should_bypass_proxy(host.trim_matches(['[', ']']))
            && self.guard.proxy_for(url.as_str()).is_some()
        {
            return Err("Milvus proxy transport requires pinned target tunnels and is unsupported by this REST adapter".into());
        }
        let client = builder
            .build()
            .map_err(|_| "Milvus HTTP initialization failed")?;
        let remaining = Self::remaining(deadline)?;
        let mut request = client
            .post(url)
            .timeout(remaining)
            .header("Content-Type", "application/json")
            .header(
                "Request-Timeout",
                remaining
                    .as_secs()
                    .saturating_add(u64::from(remaining.subsec_nanos() != 0))
                    .max(1)
                    .to_string(),
            )
            .body(bytes);
        if let Some(authentication) = &self.authentication {
            request = request.header(reqwest::header::AUTHORIZATION, authentication.clone());
        }
        let mut response = request.send().map_err(|_| "Milvus HTTP request failed")?;
        if !response.status().is_success() {
            return Err(format!(
                "Milvus returned HTTP {}",
                response.status().as_u16()
            ));
        }
        if response
            .content_length()
            .is_some_and(|length| length > MAX_BODY as u64)
        {
            return Err("Milvus response body exceeds limit".into());
        }
        let mut bytes = Vec::new();
        let mut buffer = [0; 8192];
        loop {
            Self::remaining(deadline)?;
            let count = response
                .read(&mut buffer)
                .map_err(|_| "Milvus response read failed")?;
            if count == 0 {
                break;
            }
            if bytes.len() + count > MAX_BODY {
                return Err("Milvus response body exceeds limit".into());
            }
            bytes.extend_from_slice(&buffer[..count]);
        }
        Self::remaining(deadline)?;
        let value: Value =
            serde_json::from_slice(&bytes).map_err(|_| "invalid Milvus response JSON")?;
        let code = value["code"]
            .as_i64()
            .ok_or("Milvus response code missing or invalid")?;
        if code != 0 {
            return Err(format!("Milvus operation failed with code {code}"));
        }
        value
            .get("data")
            .cloned()
            .ok_or("Milvus response data missing".into())
    }
    fn request(&self, path: &str, body: Value) -> Result<Value, String> {
        self.request_at(path, body, self.deadline()?)
    }
    pub fn schema(&self) -> Value {
        json!({"autoId":false,"enabledDynamicField":true,"fields":[{"fieldName":"id","dataType":"VarChar","isPrimary":true,"elementTypeParams":{"max_length":"65535"}},{"fieldName":"memory","dataType":"VarChar","elementTypeParams":{"max_length":"65535","enable_analyzer":"true","enable_match":"true","analyzer_params":"{\"tokenizer\":\"standard\",\"filter\":[\"lowercase\"]}"}},{"fieldName":"original_text","dataType":"VarChar","elementTypeParams":{"max_length":"65535"}},{"fieldName":"vector","dataType":"FloatVector","elementTypeParams":{"dim":self.dimension.to_string()}},{"fieldName":"payload","dataType":"JSON"},{"fieldName":"sparse_vector","dataType":"SparseFloatVector"}],"functions":[{"name":"bm25","type":"BM25","inputFieldNames":["memory"],"outputFieldNames":["sparse_vector"],"params":{}}]})
    }
    pub fn create_collection(&self, name: &str) -> Result<(), String> {
        self.create_at(name, self.deadline()?)
    }
    pub fn create_collections(&self, names: &[String]) -> Result<(), String> {
        if names.is_empty() || names.len() > 128 {
            return Err("Milvus collection list must contain 1..128 names".into());
        }
        for name in names {
            Self::collection(name)?
        }
        let deadline = self.deadline()?;
        for name in names {
            self.create_at(name, deadline)?
        }
        Ok(())
    }
    fn create_at(&self, name: &str, deadline: Instant) -> Result<(), String> {
        Self::collection(name)?;
        let exists =
            self.request_at("collections/has", json!({"collectionName":name}), deadline)?["has"]
                .as_bool()
                .ok_or("invalid Milvus collection existence response")?;
        if exists {
            let data = self.request_at(
                "collections/describe",
                json!({"collectionName":name}),
                deadline,
            )?;
            self.validate_schema(&data)?;
        } else {
            self.request_at("collections/create",json!({"collectionName":name,"schema":self.schema(),"indexParams":[{"fieldName":"vector","indexName":"vector","indexType":"FLAT","metricType":self.metric,"params":{"index_type":"FLAT"}},{"fieldName":"sparse_vector","indexName":"sparse_vector","indexType":"SPARSE_INVERTED_INDEX","metricType":"BM25","params":{"index_type":"SPARSE_INVERTED_INDEX"}}],"params":{"consistencyLevel":"Strong"}}),deadline)?;
        }
        self.request_at("collections/load", json!({"collectionName":name}), deadline)?;
        Ok(())
    }
    fn validate_schema(&self, data: &Value) -> Result<(), String> {
        let fields = data["fields"]
            .as_array()
            .ok_or("Milvus collection schema missing")?;
        for (name, kind) in [
            ("id", "VarChar"),
            ("memory", "VarChar"),
            ("original_text", "VarChar"),
            ("vector", "FloatVector"),
            ("payload", "JSON"),
            ("sparse_vector", "SparseFloatVector"),
        ] {
            let field = fields
                .iter()
                .find(|field| field["name"] == name || field["fieldName"] == name)
                .ok_or("existing Milvus collection schema differs")?;
            if field["type"]
                .as_str()
                .or_else(|| field["dataType"].as_str())
                != Some(kind)
            {
                return Err("existing Milvus collection field type differs".into());
            }
            if name == "id"
                && field["primaryKey"]
                    .as_bool()
                    .or_else(|| field["isPrimary"].as_bool())
                    != Some(true)
            {
                return Err("Milvus id field is not the primary key".into());
            }
            if name == "vector" {
                let dimension = field["params"]
                    .as_array()
                    .and_then(|params| params.iter().find(|parameter| parameter["key"] == "dim"))
                    .map(|parameter| &parameter["value"])
                    .unwrap_or(&field["elementTypeParams"]["dim"]);
                let parsed = dimension
                    .as_u64()
                    .or_else(|| dimension.as_str().and_then(|value| value.parse().ok()));
                if parsed != Some(self.dimension as u64) {
                    return Err("existing Milvus vector dimension differs".into());
                }
            }
        }
        let indexes = data["indexes"].as_array().ok_or("Milvus indexes missing")?;
        for (name, metric) in [("vector", self.metric), ("sparse_vector", "BM25")] {
            if !indexes
                .iter()
                .any(|index| index["fieldName"] == name && index["metricType"] == metric)
            {
                return Err("existing Milvus vector index metric differs".into());
            }
        }
        if data["autoId"]
            .as_bool()
            .or_else(|| data["autoID"].as_bool())
            == Some(true)
        {
            return Err("existing Milvus collection uses generated IDs".into());
        }
        Ok(())
    }
    pub fn collection_exists(&self, name: &str) -> Result<bool, String> {
        Self::collection(name)?;
        self.request("collections/has", json!({"collectionName":name}))?["has"]
            .as_bool()
            .ok_or("invalid Milvus existence response".into())
    }
    pub fn list_collections(&self) -> Result<Vec<String>, String> {
        let data = self.request("collections/list", json!({}))?;
        data.as_array()
            .ok_or("invalid Milvus collection list")?
            .iter()
            .map(|name| {
                name.as_str()
                    .map(str::to_owned)
                    .ok_or("invalid Milvus collection name".into())
            })
            .collect()
    }
    pub fn delete_collection(&self, name: &str) -> Result<(), String> {
        Self::collection(name)?;
        self.request("collections/drop", json!({"collectionName":name}))?;
        Ok(())
    }
    pub fn upsert(&self, collection: &str, items: &[MilvusItem]) -> Result<(), String> {
        Self::collection(collection)?;
        Self::ids(&items.iter().map(|item| item.id.clone()).collect::<Vec<_>>())?;
        let mut seen = HashSet::new();
        let mut entities = Vec::new();
        for item in items {
            if !seen.insert(&item.id) {
                return Err("Milvus upsert contains duplicate IDs".into());
            }
            let vector = item
                .vector
                .as_ref()
                .ok_or("Milvus upsert requires a vector")?;
            self.vector(vector)?;
            let memory = item
                .memory
                .as_deref()
                .ok_or("Milvus upsert requires memory text")?;
            let original = item
                .original_text
                .as_deref()
                .ok_or("Milvus upsert requires original text")?;
            // VARCHAR is byte bounded. Never truncate canonical IDs or source text silently.
            if memory.len() > 65535 || original.len() > 65535 {
                return Err("Milvus text exceeds VARCHAR byte limit".into());
            }
            entities.push(json!({"id":item.id,"memory":memory,"original_text":original,"vector":vector,"payload":item.payload}));
        }
        if entities.is_empty() {
            return Ok(());
        }
        let data = self.request(
            "entities/upsert",
            json!({"collectionName":collection,"data":entities}),
        )?;
        if data["upsertCount"].as_u64() != Some(items.len() as u64) {
            return Err("Milvus upsert acknowledgement count differs".into());
        }
        Ok(())
    }
    pub fn add(&self, collection: &str, items: &[MilvusItem]) -> Result<(), String> {
        self.upsert(collection, items)
    }
    pub fn update(&self, collection: &str, id: &str, item: &MilvusItem) -> Result<(), String> {
        if id != item.id {
            return Err("Milvus update ID mismatch".into());
        }
        self.upsert(collection, std::slice::from_ref(item))
    }
    fn items(&self, data: &Value, search: bool) -> Result<Vec<MilvusItem>, String> {
        let rows = data.as_array().ok_or("invalid Milvus entity list")?;
        if rows.len() > MAX_WINDOW {
            return Err("Milvus entity list exceeds limit".into());
        }
        let mut output = Vec::new();
        let mut seen = HashSet::new();
        for row in rows {
            let entity = row.get("entity").unwrap_or(row);
            let id = entity
                .get("id")
                .or_else(|| row.get("id"))
                .and_then(Value::as_str)
                .ok_or("Milvus entity UUID missing")?
                .to_owned();
            Self::ids(std::slice::from_ref(&id))?;
            if !seen.insert(id.clone()) {
                return Err("Milvus returned duplicate IDs".into());
            }
            let text = |key: &str| -> Result<Option<String>, String> {
                match entity.get(key) {
                    None | Some(Value::Null) => Ok(None),
                    Some(Value::String(text)) => Ok(Some(text.clone())),
                    _ => Err("invalid Milvus entity text".into()),
                }
            };
            let vector = match entity.get("vector") {
                None | Some(Value::Null) => None,
                Some(value) => {
                    let vector: Vec<f64> = serde_json::from_value(value.clone())
                        .map_err(|_| "invalid Milvus entity vector")?;
                    self.vector(&vector)?;
                    Some(vector)
                }
            };
            let payload = match entity.get("payload") {
                None | Some(Value::Null) => Map::new(),
                Some(Value::Object(payload)) => payload.clone(),
                _ => return Err("invalid Milvus entity payload".into()),
            };
            let score = if search {
                let distance = row["distance"]
                    .as_f64()
                    .filter(|value| value.is_finite())
                    .ok_or("Milvus search distance missing or nonfinite")?;
                Some(1.0 - distance)
            } else {
                None
            };
            output.push(MilvusItem {
                id,
                memory: text("memory")?,
                original_text: text("original_text")?,
                vector,
                payload,
                score,
            });
        }
        Ok(output)
    }
    pub fn get_by_ids(&self, collection: &str, ids: &[String]) -> Result<Vec<MilvusItem>, String> {
        Self::collection(collection)?;
        Self::ids(ids)?;
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let data=self.request("entities/get",json!({"collectionName":collection,"id":ids,"outputFields":OUTPUT_FIELDS,"consistencyLevel":"Strong"}))?;
        let items = self.items(&data, false)?;
        if items.iter().any(|item| !ids.contains(&item.id)) {
            return Err("Milvus returned an unrequested ID".into());
        }
        Ok(items)
    }
    pub fn get_by_id(&self, collection: &str, id: &str) -> Result<Option<MilvusItem>, String> {
        Ok(self
            .get_by_ids(collection, &[id.into()])?
            .into_iter()
            .next())
    }
    pub fn get_by_filter(
        &self,
        collection: &str,
        filters: &Map<String, Value>,
        page_size: usize,
    ) -> Result<Vec<MilvusItem>, String> {
        Self::collection(collection)?;
        if page_size == 0 || page_size > 4096 {
            return Err("Milvus query page size must be 1..4096".into());
        }
        let expression = filter::compile(filters)?;
        let deadline = self.deadline()?;
        let mut items = Vec::new();
        let mut seen = HashSet::new();
        let mut offset = 0;
        loop {
            if offset >= MAX_WINDOW {
                return Err("Milvus REST query window exhausted; full query_iterator export requires another transport".into());
            }
            let limit = page_size.min(MAX_WINDOW - offset);
            let data=self.request_at("entities/query",json!({"collectionName":collection,"filter":expression,"outputFields":OUTPUT_FIELDS,"limit":limit,"offset":offset,"consistencyLevel":"Strong"}),deadline)?;
            let batch = self.items(&data, false)?;
            if batch.len() > limit {
                return Err("Milvus query exceeded requested page size".into());
            }
            for item in &batch {
                if !seen.insert(item.id.clone()) {
                    return Err("Milvus query pagination repeated an ID".into());
                }
            }
            let count = batch.len();
            items.extend(batch);
            if count < limit {
                return Ok(items);
            }
            offset += count;
        }
    }
    pub fn get_all(&self, collection: &str, page_size: usize) -> Result<Vec<MilvusItem>, String> {
        self.get_by_filter(collection, &Map::new(), page_size)
    }
    pub fn count(&self, collection: &str, filters: &Map<String, Value>) -> Result<u64, String> {
        Self::collection(collection)?;
        let expression = filter::compile(filters)?;
        let data=self.request("entities/query",json!({"collectionName":collection,"filter":expression,"outputFields":["count(*)"],"consistencyLevel":"Strong"}))?;
        let rows = data.as_array().ok_or("invalid Milvus count result")?;
        if rows.len() != 1 {
            return Err("invalid Milvus count result".into());
        }
        rows[0]["count(*)"]
            .as_u64()
            .ok_or("invalid Milvus count value".into())
    }
    pub fn delete(&self, collection: &str, ids: &[String]) -> Result<(), String> {
        Self::collection(collection)?;
        Self::ids(ids)?;
        if ids.is_empty() {
            return Ok(());
        }
        let expression = format!(
            "id in {}",
            serde_json::to_string(ids).map_err(|_| "invalid Milvus IDs")?
        );
        let data = self.request(
            "entities/delete",
            json!({"collectionName":collection,"filter":expression}),
        )?;
        if !data.is_object() {
            return Err("invalid Milvus delete acknowledgement".into());
        }
        Ok(())
    }
    pub fn delete_by_filter(
        &self,
        collection: &str,
        filters: &Map<String, Value>,
    ) -> Result<(), String> {
        Self::collection(collection)?;
        let expression = filter::compile(filters)?;
        if expression.is_empty() {
            return Err("Milvus filter deletion requires a nonempty predicate".into());
        }
        let data = self.request(
            "entities/delete",
            json!({"collectionName":collection,"filter":expression}),
        )?;
        if !data.is_object() {
            return Err("invalid Milvus delete acknowledgement".into());
        }
        Ok(())
    }
    pub fn delete_scoped(
        &self,
        collection: &str,
        ids: &[String],
        scope: &Map<String, Value>,
    ) -> Result<(), String> {
        Self::collection(collection)?;
        Self::ids(ids)?;
        if ids.is_empty() {
            return Ok(());
        }
        if ids.len() > 10000 || scope.is_empty() {
            return Err("invalid scoped Milvus deletion".into());
        }
        let predicate = filter::compile(scope)?;
        if predicate.is_empty() {
            return Err("Milvus deletion requires scope".into());
        }
        let expression = format!(
            "id in {} and ({predicate})",
            serde_json::to_string(ids).map_err(|_| "invalid IDs")?
        );
        let data = self.request(
            "entities/delete",
            json!({"collectionName":collection,"filter":expression}),
        )?;
        if !data.is_object() {
            return Err("invalid Milvus delete acknowledgement".into());
        }
        Ok(())
    }
    pub fn search(
        &self,
        collection: &str,
        vector: &[f64],
        query: &str,
        top_k: usize,
        filters: &Map<String, Value>,
        kind: SearchKind,
    ) -> Result<Vec<MilvusItem>, String> {
        self.search_ranked(collection, vector, query, top_k, filters, kind, None)
    }
    /// Weighted hybrid scores are computed by Milvus; None selects upstream RRFRanker(k=60).
    pub fn search_ranked(
        &self,
        collection: &str,
        vector: &[f64],
        query: &str,
        top_k: usize,
        filters: &Map<String, Value>,
        kind: SearchKind,
        weights: Option<(f64, f64)>,
    ) -> Result<Vec<MilvusItem>, String> {
        Self::collection(collection)?;
        if top_k > MAX_WINDOW {
            return Err("Milvus search limit exceeds REST window".into());
        }
        if kind != SearchKind::Sparse {
            self.vector(vector)?
        }
        if kind != SearchKind::Dense && (query.trim().is_empty() || query.len() > 65535) {
            return Err("Milvus BM25 query must contain bounded text".into());
        }
        let expression = filter::compile(filters)?;
        if top_k == 0 {
            return Ok(Vec::new());
        }
        let dense = json!({"data":[vector],"annsField":"vector","limit":top_k,"filter":expression,"searchParams":{"metricType":self.metric,"params":{}}});
        let sparse = json!({"data":[query],"annsField":"sparse_vector","limit":top_k,"filter":expression,"searchParams":{"metricType":"BM25","params":{}}});
        let (path, mut body) = match kind {
            SearchKind::Dense => ("entities/search", dense),
            SearchKind::Sparse => ("entities/search", sparse),
            SearchKind::Hybrid => {
                let ranker = if let Some((sparse_weight, dense_weight)) = weights {
                    if !sparse_weight.is_finite()
                        || !dense_weight.is_finite()
                        || !(0.0..=1.0).contains(&sparse_weight)
                        || !(0.0..=1.0).contains(&dense_weight)
                    {
                        return Err("Milvus hybrid weights must be finite values in 0..1".into());
                    }
                    json!({"strategy":"weighted","params":{"weights":[sparse_weight,dense_weight]}})
                } else {
                    json!({"strategy":"rrf","params":{"k":60}})
                };
                (
                    "entities/hybrid_search",
                    json!({"search":[sparse,dense],"rerank":ranker,"limit":top_k}),
                )
            }
        };
        body["collectionName"] = json!(collection);
        body["outputFields"] = json!(OUTPUT_FIELDS);
        body["consistencyLevel"] = json!("Strong");
        let data = self.request(path, body)?;
        let items = self.items(&data, true)?;
        if items.len() > top_k {
            return Err("Milvus search exceeded requested result count".into());
        }
        Ok(items)
    }
    /// Upstream treats these as automatic scalar indexes; JSON path indexes are a separate server feature.
    pub fn ensure_payload_indexes(&self, fields: &[String]) -> Result<(), String> {
        if fields
            .iter()
            .any(|field| field.is_empty() || field.len() > 1024)
        {
            return Err("invalid Milvus payload index field".into());
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    const ID: &str = "550e8400-e29b-41d4-a716-446655440000";
    fn guard() -> NetworkGuard {
        NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests()
    }
    fn client(endpoint: &str) -> Milvus {
        Milvus::new(
            endpoint,
            2,
            "cosine",
            "user".into(),
            "fixture-secret".into(),
            guard(),
        )
        .unwrap()
    }
    fn entity() -> Value {
        json!({"id":ID,"memory":"记忆","original_text":"source","vector":[1.0,0.0],"payload":{"owner":"u","metadata":{"source":"file","tags":["a"]}}})
    }
    fn item() -> MilvusItem {
        serde_json::from_value(entity()).unwrap()
    }
    fn server(
        responses: Vec<(u16, Value)>,
    ) -> (String, std::thread::JoinHandle<Vec<(String, Value)>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/prefix", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for (status, response) in responses {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0; 8192];
                let end = loop {
                    let count = socket.read(&mut buffer).unwrap();
                    assert!(count > 0);
                    bytes.extend_from_slice(&buffer[..count]);
                    if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
                        let header = String::from_utf8_lossy(&bytes[..end]);
                        let length = header
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|value| value.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if bytes.len() >= end + 4 + length {
                            break end;
                        }
                    }
                };
                let header = String::from_utf8(bytes[..end].to_vec()).unwrap();
                let body = serde_json::from_slice(&bytes[end + 4..]).unwrap();
                requests.push((header, body));
                let body = response.to_string();
                write!(socket,"HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            }
            requests
        });
        (endpoint, handle)
    }
    fn ok(data: Value) -> (u16, Value) {
        (200, json!({"code":0,"data":data}))
    }
    fn schema_description(dimension: usize) -> Value {
        json!({"autoId":false,"fields":[{"name":"id","type":"VarChar","primaryKey":true},{"name":"memory","type":"VarChar"},{"name":"original_text","type":"VarChar"},{"name":"vector","type":"FloatVector","params":[{"key":"dim","value":dimension.to_string()}]},{"name":"payload","type":"JSON"},{"name":"sparse_vector","type":"SparseFloatVector"}],"indexes":[{"fieldName":"vector","metricType":"COSINE"},{"fieldName":"sparse_vector","metricType":"BM25"}]})
    }
    #[test]
    fn scoped_delete_sends_ids_and_owner_cube_in_one_expression() {
        let (endpoint, server) = server(vec![ok(json!({"deleteCount":1}))]);
        let client = client(&endpoint);
        assert!(
            client
                .delete_scoped("a", &[ID.into()], &Map::new())
                .is_err()
        );
        let scope = json!({"user_id":"alice","mem_cube_id":"cube"});
        client
            .delete_scoped("a", &[ID.into()], scope.as_object().unwrap())
            .unwrap();
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(
            requests[0]
                .0
                .starts_with("POST /prefix/v2/vectordb/entities/delete ")
        );
        let body = &requests[0].1;
        assert_eq!(body["collectionName"], "a");
        let filter = body["filter"].as_str().unwrap();
        assert!(
            filter.starts_with(&format!("id in [\"{ID}\"] and (")),
            "{filter}"
        );
        for value in ["user_id", "alice", "mem_cube_id", "cube"] {
            assert!(filter.contains(value), "{filter}");
        }
    }
    #[test]
    fn actual_multiple_collection_schema_indexes_and_authentication() {
        let (endpoint, server) = server(vec![
            ok(json!({"has":false})),
            ok(json!({})),
            ok(json!({})),
            ok(json!({"has":false})),
            ok(json!({})),
            ok(json!({})),
            ok(json!(["a", "b"])),
        ]);
        let client = client(&endpoint);
        client
            .create_collections(&["a".into(), "b".into()])
            .unwrap();
        assert_eq!(client.list_collections().unwrap(), ["a", "b"]);
        let requests = server.join().unwrap();
        for (header, _) in &requests {
            assert!(
                header
                    .to_ascii_lowercase()
                    .contains("authorization: bearer user:fixture-secret")
            );
            assert!(header.to_ascii_lowercase().contains("request-timeout:"));
        }
        for (offset, name) in [(0, "a"), (3, "b")] {
            assert!(
                requests[offset]
                    .0
                    .starts_with("POST /prefix/v2/vectordb/collections/has ")
            );
            let body = &requests[offset + 1].1;
            assert_eq!(body["collectionName"], name);
            assert_eq!(body["schema"]["autoId"], false);
            assert_eq!(body["schema"]["fields"][3]["elementTypeParams"]["dim"], "2");
            assert_eq!(body["schema"]["functions"][0]["type"], "BM25");
            assert_eq!(body["indexParams"][0]["indexType"], "FLAT");
            assert_eq!(body["indexParams"][1]["metricType"], "BM25");
            assert!(requests[offset + 2].0.contains("/collections/load "));
        }
    }
    #[test]
    fn actual_existing_collection_validates_dimension_and_metric_before_loading() {
        for dimension in [2, 3] {
            let mut responses = vec![ok(json!({"has":true})), ok(schema_description(dimension))];
            if dimension == 2 {
                responses.push(ok(json!({})))
            }
            let (endpoint, server) = server(responses);
            let result = client(&endpoint).create_collection("a");
            assert_eq!(result.is_ok(), dimension == 2);
            let requests = server.join().unwrap();
            assert!(
                !requests
                    .iter()
                    .any(|(header, _)| header.contains("/create "))
            );
        }
    }
    #[test]
    fn actual_crud_pagination_counts_and_payload_roundtrip() {
        let (endpoint, server) = server(vec![
            ok(json!({"upsertCount":1,"upsertIds":[ID]})),
            ok(json!([entity()])),
            ok(json!([entity()])),
            ok(json!([])),
            ok(json!([{"count(*)":1}])),
            ok(json!({})),
            ok(json!({})),
            ok(json!({})),
        ]);
        let client = client(&endpoint);
        client.upsert("a", &[item()]).unwrap();
        assert_eq!(client.get_by_id("a", ID).unwrap(), Some(item()));
        assert_eq!(client.get_all("a", 1).unwrap(), [item()]);
        assert_eq!(
            client
                .count("a", &json!({"owner":"u"}).as_object().unwrap().clone())
                .unwrap(),
            1
        );
        client.delete("a", &[ID.into()]).unwrap();
        client
            .delete_by_filter("a", json!({"owner":"u"}).as_object().unwrap())
            .unwrap();
        client.delete_collection("a").unwrap();
        let requests = server.join().unwrap();
        assert_eq!(requests[0].1["data"][0]["memory"], "记忆");
        assert_eq!(
            requests[0].1["data"][0]["payload"]["metadata"]["tags"],
            json!(["a"])
        );
        assert_eq!(requests[1].1["id"], json!([ID]));
        assert_eq!(requests[2].1["offset"], 0);
        assert_eq!(requests[3].1["offset"], 1);
        assert_eq!(requests[4].1["outputFields"], json!(["count(*)"]));
        assert_eq!(requests[5].1["filter"], format!("id in [\"{ID}\"]"));
        assert!(requests[5].1.get("id").is_none());
        assert_eq!(requests[6].1["filter"], "payload[\"owner\"] == \"u\"");
    }
    #[test]
    fn actual_dense_sparse_and_hybrid_search_preserve_distance_and_metadata() {
        let mut hit = entity();
        hit["distance"] = json!(0.25);
        let (endpoint, server) = server(vec![
            ok(json!([hit.clone()])),
            ok(json!([hit.clone()])),
            ok(json!([hit.clone()])),
            ok(json!([hit])),
        ]);
        let client = client(&endpoint);
        for kind in [SearchKind::Dense, SearchKind::Sparse, SearchKind::Hybrid] {
            let results = client
                .search(
                    "a",
                    &[1., 0.],
                    "terms",
                    1,
                    json!({"owner":"u"}).as_object().unwrap(),
                    kind,
                )
                .unwrap();
            assert_eq!(results[0].score, Some(0.75));
            assert_eq!(results[0].payload, item().payload);
            assert_eq!(results[0].vector, Some(vec![1., 0.]));
        }
        client
            .search_ranked(
                "a",
                &[1., 0.],
                "terms",
                1,
                &Map::new(),
                SearchKind::Hybrid,
                Some((0.2, 0.8)),
            )
            .unwrap();
        let requests = server.join().unwrap();
        assert_eq!(requests[0].1["annsField"], "vector");
        assert_eq!(requests[1].1["annsField"], "sparse_vector");
        assert_eq!(requests[1].1["data"], json!(["terms"]));
        assert!(requests[2].0.contains("/entities/hybrid_search "));
        assert_eq!(requests[2].1["rerank"]["strategy"], "rrf");
        assert_eq!(requests[2].1["search"][0]["annsField"], "sparse_vector");
        assert_eq!(
            requests[2].1["search"][1]["filter"],
            "payload[\"owner\"] == \"u\""
        );
        assert_eq!(
            requests[3].1["rerank"]["params"]["weights"],
            json!([0.2, 0.8])
        );
    }
    #[test]
    fn actual_http_service_errors_and_repeated_pages_never_succeed_or_expose_secrets() {
        for response in [
            (401, json!({"message":"fixture-secret"})),
            (
                200,
                json!({"code":123,"message":"fixture-secret","data":[]}),
            ),
            (200, json!({"data":[]})),
        ] {
            let (endpoint, server) = server(vec![response]);
            let error = client(&endpoint).list_collections().unwrap_err();
            assert!(!error.contains("fixture-secret"));
            server.join().unwrap();
        }
        let (endpoint, server) = server(vec![ok(json!([entity()])), ok(json!([entity()]))]);
        let error = client(&endpoint).get_all("a", 1).unwrap_err();
        assert!(error.contains("repeated"));
        server.join().unwrap();
    }
    #[test]
    fn full_rest_query_window_returns_an_error_instead_of_a_partial_export() {
        let rows = (1..=MAX_WINDOW)
            .map(|index| json!({"id":uuid::Uuid::from_u128(index as u128).to_string()}))
            .collect::<Vec<_>>();
        let responses = rows.chunks(4096).map(|chunk| ok(json!(chunk))).collect();
        let (endpoint, server) = server(responses);
        let error = client(&endpoint).get_all("a", 4096).unwrap_err();
        assert!(error.contains("window exhausted"));
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 4);
        assert_eq!(requests[3].1["offset"], 12288);
        assert_eq!(requests[3].1["limit"], 4095);
    }
    #[test]
    fn invalid_model_data_filters_and_policy_fail_before_transport() {
        assert!(
            Milvus::new(
                "http://example.com",
                2,
                "cosine",
                "".into(),
                "".into(),
                NetworkGuard::new(poem_sandbox::NetworkPermission::DenyAll)
            )
            .is_err()
        );
        assert!(
            Milvus::new(
                "http://127.0.0.1:9",
                2,
                "cosine",
                "".into(),
                "".into(),
                guard().with_proxy(
                    poem_sandbox::ProxyConfig::new().with_http("http://proxy.example:8080")
                )
            )
            .is_err()
        );
        assert!(
            Milvus::new(
                "http://127.0.0.1:9",
                2,
                "cosine",
                "".into(),
                "".into(),
                guard().with_proxy(
                    poem_sandbox::ProxyConfig::new()
                        .with_http("http://proxy.example:8080")
                        .no_proxy("127.0.0.1")
                )
            )
            .is_ok()
        );
        let client = client("http://127.0.0.1:9");
        let mut wrong = item();
        wrong.vector = Some(vec![1.]);
        assert!(client.upsert("a", &[wrong]).is_err());
        assert!(client.update("a", "different", &item()).is_err());
        assert!(client.delete_by_filter("a", &Map::new()).is_err());
        assert!(
            client
                .search(
                    "a",
                    &[1., 0.],
                    "query",
                    1,
                    json!({"owner":{"unexpected":"u"}}).as_object().unwrap(),
                    SearchKind::Dense
                )
                .is_err()
        );
        let mut huge = item();
        huge.memory = Some("界".repeat(22000));
        assert!(
            client
                .upsert("a", &[huge])
                .unwrap_err()
                .contains("byte limit")
        );
        let mut huge = item();
        huge.payload
            .insert("huge".into(), json!("x".repeat(MAX_BODY)));
        assert!(
            client
                .upsert("a", &[huge])
                .unwrap_err()
                .contains("request body exceeds")
        );
    }
    #[test]
    fn actual_oversized_response_and_slow_body_respect_bounds_and_deadline() {
        for slow in [false, true] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let endpoint = format!("http://{}", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut header = Vec::new();
                loop {
                    let mut byte = [0];
                    socket.read_exact(&mut byte).unwrap();
                    header.push(byte[0]);
                    if header.ends_with(b"\r\n\r\n") {
                        break;
                    }
                }
                let length = String::from_utf8_lossy(&header)
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|value| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                socket.read_exact(&mut vec![0; length]).unwrap();
                if slow {
                    let body = b"{\"code\":0,\"data\":[]}";
                    write!(
                        socket,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                        body.len()
                    )
                    .unwrap();
                    for byte in body {
                        std::thread::sleep(Duration::from_millis(10));
                        if socket.write_all(&[*byte]).is_err() {
                            break;
                        }
                    }
                } else {
                    write!(
                        socket,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                        MAX_BODY + 1
                    )
                    .unwrap();
                }
            });
            let client = client(&endpoint)
                .with_timeout(Duration::from_millis(if slow { 45 } else { 1000 }))
                .unwrap();
            let started = Instant::now();
            let error = client.list_collections().unwrap_err();
            if slow {
                assert!(started.elapsed() < Duration::from_millis(350));
            } else {
                assert!(error.contains("body exceeds"));
            }
            server.join().unwrap();
        }
    }
}
