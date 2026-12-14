//! Rust Qdrant adapter for the MemOS 2.0.33 vector database contract (Apache-2.0).
#[path = "memos_qdrant_filter.rs"]
mod filter;
use poem_sandbox::NetworkGuard;
use reqwest::{Method, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashSet, time::Duration};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VectorItem {
    pub id: String,
    #[serde(default)]
    pub vector: Option<Vec<f64>>,
    #[serde(default)]
    pub payload: Option<serde_json::Map<String, Value>>,
    #[serde(default)]
    pub score: Option<f64>,
}

pub struct Qdrant {
    endpoint: Url,
    collection: String,
    dimension: usize,
    key: Option<String>,
    guard: NetworkGuard,
    timeout: Duration,
}

impl Qdrant {
    pub fn new(
        endpoint: &str,
        collection: &str,
        dimension: usize,
        key: Option<String>,
        guard: NetworkGuard,
    ) -> Result<Self, String> {
        let endpoint = Url::parse(endpoint).map_err(|_| "invalid Qdrant URL".to_string())?;
        if !matches!(endpoint.scheme(), "http" | "https")
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            return Err("invalid Qdrant endpoint".into());
        }
        if collection.is_empty()
            || !collection
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            || dimension == 0
        {
            return Err("invalid collection or vector dimension".into());
        }
        guard
            .check_url(endpoint.as_str())
            .map_err(|e| e.to_string())?;
        Ok(Self {
            endpoint,
            collection: collection.into(),
            dimension,
            key,
            guard,
            timeout: Duration::from_secs(30),
        })
    }
    pub fn with_timeout(mut self, timeout: Duration) -> Result<Self, String> {
        if timeout.is_zero() {
            return Err("Qdrant timeout must be positive".into());
        }
        self.timeout = timeout;
        Ok(self)
    }
    fn path(&self, suffix: &str) -> String {
        format!("collections/{}{}", self.collection, suffix)
    }
    fn request(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, String> {
        let mut url = self.endpoint.clone();
        url.set_path(&format!(
            "{}/{}",
            self.endpoint.path().trim_end_matches('/'),
            path
        ));
        if (method == Method::PUT
            || method == Method::DELETE
            || path.ends_with("/delete")
            || path.ends_with("/payload"))
            && (path.contains("/points") || path.ends_with("/index"))
        {
            url.set_query(Some("wait=true"));
        }
        self.guard
            .check_url(url.as_str())
            .map_err(|e| e.to_string())?;
        let mut builder = reqwest::blocking::Client::builder()
            .timeout(self.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy();
        if let Some(proxy) = self.guard.proxy_for(url.as_str()) {
            builder = builder
                .proxy(reqwest::Proxy::all(proxy).map_err(|_| "invalid Qdrant proxy".to_string())?);
        }
        let client = builder
            .build()
            .map_err(|_| "Qdrant HTTP initialization failed".to_string())?;
        let mut request = client.request(method, url);
        if let Some(key) = &self.key {
            request = request.header("api-key", key);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request
            .send()
            .map_err(|_| "Qdrant request failed".to_string())?;
        if !response.status().is_success() {
            return Err(format!(
                "Qdrant returned HTTP {}",
                response.status().as_u16()
            ));
        }
        let value: Value = response
            .json()
            .map_err(|_| "invalid Qdrant response JSON".to_string())?;
        if value.get("status").and_then(Value::as_str) != Some("ok") {
            return Err("Qdrant operation did not succeed".into());
        }
        value
            .get("result")
            .cloned()
            .ok_or_else(|| "Qdrant response has no result".into())
    }
    fn vector(&self, vector: &[f64]) -> Result<(), String> {
        if vector.len() != self.dimension || vector.iter().any(|v| !v.is_finite()) {
            return Err("invalid vector dimension or values".into());
        }
        Ok(())
    }
    fn id(id: &str) -> Result<(), String> {
        uuid::Uuid::parse_str(id)
            .map(|_| ())
            .map_err(|_| "vector ID must be a UUID".into())
    }
    fn filter(filter: &serde_json::Map<String, Value>) -> Result<Value, String> {
        filter::compile(filter)
    }
    pub fn create_collection(&self, distance: &str) -> Result<(), String> {
        let distance = match distance {
            "cosine" => "Cosine",
            "euclidean" => "Euclid",
            "dot" => "Dot",
            _ => return Err("unsupported vector distance".into()),
        };
        if self.collection_exists()? {
            let info = self.request(Method::GET, &self.path(""), None)?;
            let vectors = &info["config"]["params"]["vectors"];
            if vectors["size"].as_u64() != Some(self.dimension as u64)
                || vectors["distance"].as_str() != Some(distance)
            {
                return Err("existing collection vector configuration differs".into());
            }
            return Ok(());
        }
        self.request(
            Method::PUT,
            &self.path(""),
            Some(json!({"vectors":{"size":self.dimension,"distance":distance}})),
        )?;
        Ok(())
    }
    pub fn collection_exists(&self) -> Result<bool, String> {
        let collections = self.list_collections()?;
        Ok(collections.iter().any(|name| name == &self.collection))
    }
    pub fn list_collections(&self) -> Result<Vec<String>, String> {
        let result = self.request(Method::GET, "collections", None)?;
        result["collections"]
            .as_array()
            .ok_or("invalid collection list")?
            .iter()
            .map(|v| {
                v["name"]
                    .as_str()
                    .map(str::to_string)
                    .ok_or_else(|| "invalid collection name".into())
            })
            .collect()
    }
    pub fn delete_collection(&self) -> Result<(), String> {
        self.request(Method::DELETE, &self.path(""), None)?;
        Ok(())
    }
    pub fn search(
        &self,
        vector: &[f64],
        top_k: usize,
        filter: &serde_json::Map<String, Value>,
    ) -> Result<Vec<VectorItem>, String> {
        self.vector(vector)?;
        if top_k == 0 {
            return Ok(Vec::new());
        }
        let result=self.request(Method::POST,&self.path("/points/query"),Some(json!({"query":vector,"limit":top_k,"filter":Self::filter(filter)?,"with_vector":true,"with_payload":true})))?;
        serde_json::from_value(result["points"].clone())
            .map_err(|_| "invalid vector search results".into())
    }
    pub fn upsert(&self, items: &[VectorItem]) -> Result<(), String> {
        let mut points = Vec::new();
        for item in items {
            Self::id(&item.id)?;
            let vector = item.vector.as_ref().ok_or("upsert requires vector")?;
            self.vector(vector)?;
            points.push(json!({"id":item.id,"vector":vector,"payload":item.payload}));
        }
        if points.is_empty() {
            return Ok(());
        }
        self.request(
            Method::PUT,
            &self.path("/points"),
            Some(json!({"points":points})),
        )?;
        Ok(())
    }
    pub fn add(&self, items: &[VectorItem]) -> Result<(), String> {
        self.upsert(items)
    }
    pub fn get_all(&self, page_size: usize) -> Result<Vec<VectorItem>, String> {
        self.get_by_filter(&Default::default(), page_size)
    }
    pub fn update(&self, id: &str, item: &VectorItem) -> Result<(), String> {
        Self::id(id)?;
        if item.vector.as_ref().is_some_and(|v| !v.is_empty()) {
            let mut item = item.clone();
            item.id = id.into();
            return self.upsert(&[item]);
        }
        self.request(
            Method::POST,
            &self.path("/points/payload"),
            Some(json!({"points":[id],"payload":item.payload})),
        )?;
        Ok(())
    }
    pub fn get_by_ids(&self, ids: &[String]) -> Result<Vec<VectorItem>, String> {
        for id in ids {
            Self::id(id)?;
        }
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let result = self.request(
            Method::POST,
            &self.path("/points"),
            Some(json!({"ids":ids,"with_payload":true,"with_vector":true})),
        )?;
        serde_json::from_value(result).map_err(|_| "invalid retrieved vectors".into())
    }
    pub fn get_by_id(&self, id: &str) -> Result<Option<VectorItem>, String> {
        Ok(self.get_by_ids(&[id.into()])?.into_iter().next())
    }
    pub fn count(&self, filter: &serde_json::Map<String, Value>) -> Result<u64, String> {
        self.request(
            Method::POST,
            &self.path("/points/count"),
            Some(json!({"filter":Self::filter(filter)?,"exact":true})),
        )?["count"]
            .as_u64()
            .ok_or_else(|| "invalid vector count".into())
    }
    pub fn get_by_filter(
        &self,
        filter: &serde_json::Map<String, Value>,
        page_size: usize,
    ) -> Result<Vec<VectorItem>, String> {
        if page_size == 0 {
            return Err("scroll page size must be nonzero".into());
        }
        let filter = Self::filter(filter)?;
        let mut offset = Value::Null;
        let mut offsets = HashSet::new();
        let mut items = Vec::new();
        loop {
            let result=self.request(Method::POST,&self.path("/points/scroll"),Some(json!({"limit":page_size,"offset":offset,"filter":filter,"with_payload":true,"with_vector":true})))?;
            let batch: Vec<VectorItem> = serde_json::from_value(result["points"].clone())
                .map_err(|_| "invalid scroll result".to_string())?;
            if batch.is_empty() {
                break;
            }
            items.extend(batch);
            offset = result["next_page_offset"].clone();
            if offset.is_null() {
                break;
            }
            if !offsets.insert(offset.to_string()) {
                return Err("Qdrant repeated a pagination cursor".into());
            }
        }
        Ok(items)
    }
    pub fn delete(&self, ids: &[String]) -> Result<(), String> {
        for id in ids {
            Self::id(id)?;
        }
        if ids.is_empty() {
            return Ok(());
        }
        self.request(
            Method::POST,
            &self.path("/points/delete"),
            Some(json!({"points":ids})),
        )?;
        Ok(())
    }
    pub fn delete_by_filter(&self, filter: &serde_json::Map<String, Value>) -> Result<(), String> {
        if filter.is_empty() {
            return Err("Qdrant filter deletion requires a nonempty predicate".into());
        }
        self.request(
            Method::POST,
            &self.path("/points/delete"),
            Some(json!({"filter":Self::filter(filter)?})),
        )?;
        Ok(())
    }
    pub fn delete_scoped(
        &self,
        ids: &[String],
        scope: &serde_json::Map<String, Value>,
    ) -> Result<(), String> {
        if ids.is_empty() {
            return Ok(());
        }
        if ids.len() > 10000 || scope.is_empty() {
            return Err("invalid scoped Qdrant deletion".into());
        }
        for id in ids {
            Self::id(id)?;
        }
        self.request(
            Method::POST,
            &self.path("/points/delete"),
            Some(json!({"filter":{"must":[{"has_id":ids},Self::filter(scope)?]}})),
        )?;
        Ok(())
    }
    pub fn ensure_payload_indexes(&self, fields: &[String]) -> Result<(), String> {
        for field in fields {
            self.request(
                Method::PUT,
                &self.path("/index"),
                Some(json!({"field_name":field,"field_schema":"keyword"})),
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use poem_sandbox::NetworkPermission;
    use std::io::{Read, Write};
    pub(crate) fn server(response: Value) -> (String, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut received = Vec::new();
            let mut buffer = [0; 4096];
            loop {
                let n = socket.read(&mut buffer).unwrap();
                if n == 0 {
                    break;
                }
                received.extend_from_slice(&buffer[..n]);
                if let Some(end) = received.windows(4).position(|window| window == b"\r\n\r\n") {
                    let header = String::from_utf8_lossy(&received[..end]);
                    let length = header
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|s| s.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if received.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            let body = response.to_string();
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
            String::from_utf8(received).unwrap()
        });
        (endpoint, handle)
    }
    #[test]
    fn http_query_roundtrip_preserves_filter_vector_payload_and_score() {
        let id = "e412da88-1e5d-4f77-a2d4-d924c3dba381";
        let (endpoint, server) = server(
            json!({"status":"ok","result":{"points":[{"id":id,"vector":[1.,0.],"payload":{"user":"one"},"score":0.9}]}}),
        );
        let client = Qdrant::new(
            &endpoint,
            "memories",
            2,
            None,
            NetworkGuard::new(NetworkPermission::AllowAll).with_loopback_for_tests(),
        )
        .unwrap();
        let client = client.with_timeout(Duration::from_secs(5)).unwrap();
        let items = client
            .search(&[1., 0.], 3, json!({"user":"one"}).as_object().unwrap())
            .unwrap();
        assert_eq!(items[0].id, id);
        assert_eq!(items[0].score, Some(0.9));
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /collections/memories/points/query"));
        let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["filter"]["must"][0]["match"]["value"], "one");
        assert_eq!(body["query"], json!([1., 0.]));
    }
    #[test]
    fn scoped_delete_sends_ids_and_owner_cube_in_one_filter() {
        let id = "e412da88-1e5d-4f77-a2d4-d924c3dba381";
        let (endpoint, server) = server(json!({"status":"ok","result":{"status":"completed"}}));
        let client = Qdrant::new(
            &endpoint,
            "memories",
            2,
            None,
            NetworkGuard::new(NetworkPermission::AllowAll).with_loopback_for_tests(),
        )
        .unwrap();
        assert!(
            client
                .delete_scoped(&[id.into()], &Default::default())
                .is_err()
        );
        let scope = json!({"user_id":"alice","mem_cube_id":"cube","kind":"preference"});
        client
            .delete_scoped(&[id.into()], scope.as_object().unwrap())
            .unwrap();
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /collections/memories/points/delete"));
        let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["filter"]["must"][0], json!({"has_id":[id]}));
        let conditions = body["filter"]["must"][1]["must"].as_array().unwrap();
        for (key, value) in scope.as_object().unwrap() {
            assert!(
                conditions
                    .iter()
                    .any(|condition| condition["key"] == *key
                        && condition["match"]["value"] == *value)
            );
        }
        assert!(body.get("points").is_none());
    }
    #[test]
    fn deny_policy_invalid_input_and_bad_response_do_not_report_success() {
        assert!(
            Qdrant::new(
                "http://example.com",
                "mem",
                2,
                None,
                NetworkGuard::new(NetworkPermission::DenyAll)
            )
            .is_err()
        );
        assert!(
            Qdrant::new(
                "http://example.com",
                "../mem",
                2,
                None,
                NetworkGuard::new(NetworkPermission::AllowAll)
            )
            .is_err()
        );
        let (endpoint, server) = server(json!({"status":"error","result":null}));
        let client = Qdrant::new(
            &endpoint,
            "mem",
            2,
            None,
            NetworkGuard::new(NetworkPermission::AllowAll).with_loopback_for_tests(),
        )
        .unwrap();
        assert!(client.vector(&[f64::NAN, 0.]).is_err());
        assert!(client.count(&Default::default()).is_err());
        server.join().unwrap();
    }
}
