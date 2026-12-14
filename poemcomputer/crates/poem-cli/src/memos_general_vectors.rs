//! General text transport preserves a full textual payload across vector stores.
use crate::CliContext;
use poem_api::{
    memos_milvus::{Milvus, MilvusItem, SearchKind},
    memos_qdrant::{Qdrant, VectorItem},
};
use poem_config::memos_vector_config::{DistanceMetric, VectorDBConfigFactory};
use poem_i18n::{t, t_with_params};
use serde_json::{Map, Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

pub enum Store {
    /// Embedded Qdrant-compatible store persisted as JSON. This is used when
    /// the Python MemOS configuration specifies `qdrant.path` and avoids any
    /// network service while preserving the vector contract.
    Local {
        path: PathBuf,
        dimension: usize,
        metric: &'static str,
        data: Arc<Mutex<Vec<VectorItem>>>,
    },
    Qdrant {
        client: Qdrant,
        metric: &'static str,
    },
    Milvus {
        client: Milvus,
        collection: String,
    },
}
impl Store {
    pub fn new(
        context: &CliContext,
        config: &VectorDBConfigFactory,
        embedding_dimension: Option<i64>,
    ) -> Result<(Self, usize), String> {
        let dimension_override = embedding_dimension
            .map(|n| {
                usize::try_from(n)
                    .map_err(|_| t("cli.memosGeneralVectors.invalidEmbeddingDimension"))
            })
            .transpose()?;
        match config {
            VectorDBConfigFactory::Milvus(config) => {
                if config.collection_name.len() != 1 {
                    return Err(t("cli.memosGeneralVectors.milvusOneCollection"));
                }
                let dimension = config.validate_runtime(dimension_override)?;
                let client = Milvus::new(
                    &config.uri,
                    dimension,
                    config.runtime_distance(),
                    config.user_name.clone(),
                    config.password.clone(),
                    crate::runtime::model_api_network_guard(context),
                )?
                .with_timeout(context.timeout)?;
                Ok((
                    Self::Milvus {
                        client,
                        collection: config.collection_name[0].clone(),
                    },
                    dimension,
                ))
            }
            VectorDBConfigFactory::Qdrant(config) => {
                let dimension = config
                    .vector_dimension
                    .or(embedding_dimension)
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|n| (1..=65536).contains(n))
                    .ok_or_else(|| t("cli.memosGeneralVectors.vectorDimensionRequired"))?;
                if dimension_override.is_some_and(|n| n != dimension) {
                    return Err(t("cli.memosGeneralVectors.embeddingDimensionsDiffer"));
                }
                let metric = match config.distance_metric {
                    Some(DistanceMetric::Dot) => "dot",
                    Some(DistanceMetric::Euclidean) => "euclidean",
                    _ => "cosine",
                };
                if let Some(root) = &config.path {
                    let root = PathBuf::from(root);
                    std::fs::create_dir_all(&root).map_err(|e| {
                        t_with_params(
                            "cli.memosGeneralVectors.qdrantCreatePathFailed",
                            &[("error", &e.to_string())],
                        )
                    })?;
                    let file = root.join(format!("{}.json", config.collection_name));
                    let data = if file.exists() {
                        let raw = std::fs::read(&file).map_err(|e| {
                            t_with_params(
                                "cli.memosGeneralVectors.qdrantReadStoreFailed",
                                &[("error", &e.to_string())],
                            )
                        })?;
                        serde_json::from_slice(&raw).map_err(|e| {
                            t_with_params(
                                "cli.memosGeneralVectors.qdrantDecodeStoreFailed",
                                &[("error", &e.to_string())],
                            )
                        })?
                    } else {
                        Vec::new()
                    };
                    return Ok((
                        Self::Local {
                            path: file,
                            dimension,
                            metric,
                            data: Arc::new(Mutex::new(data)),
                        },
                        dimension,
                    ));
                }
                let endpoint = if let Some(url) = &config.url {
                    url.clone()
                } else {
                    let mut url = reqwest::Url::parse("http://localhost").unwrap();
                    url.set_host(Some(config.host.as_deref().unwrap_or("localhost")))
                        .map_err(|_| t("cli.memosGeneralVectors.invalidQdrantHost"))?;
                    let port = u16::try_from(config.port.unwrap_or(6333))
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or_else(|| t("cli.memosGeneralVectors.invalidQdrantPort"))?;
                    url.set_port(Some(port))
                        .map_err(|_| t("cli.memosGeneralVectors.invalidQdrantPort"))?;
                    url.to_string()
                };
                let client = Qdrant::new(
                    &endpoint,
                    &config.collection_name,
                    dimension,
                    config.api_key.clone(),
                    crate::runtime::model_api_network_guard(context),
                )?
                .with_timeout(context.timeout)?;
                Ok((Self::Qdrant { client, metric }, dimension))
            }
        }
    }
    pub fn initialize(&self) -> Result<(), String> {
        match self {
            Self::Local { path, data, .. } => {
                if !path.exists() {
                    let bytes = serde_json::to_vec(
                        &*data
                            .lock()
                            .map_err(|_| t("cli.memosGeneralVectors.lockPoisoned"))?,
                    )
                    .map_err(|e| e.to_string())?;
                    std::fs::write(path, bytes).map_err(|e| e.to_string())?;
                }
                Ok(())
            }
            Self::Qdrant { client, metric } => {
                client.create_collection(metric)?;
                client.ensure_payload_indexes(&[
                    "metadata.user_id".into(),
                    "metadata.mem_cube_id".into(),
                ])
            }
            Self::Milvus { client, collection } => client.create_collection(collection),
        }
    }
    fn milvus_scope(scope: &Map<String, Value>) -> Result<Map<String, Value>, String> {
        // Existing Milvus filters interpret dots literally. Use explicit
        // envelope scope fields instead of pretending they are JSON paths.
        if scope.len() != 2 {
            return Err(t("cli.memosGeneralVectors.milvusScopeRequired"));
        }
        let owner = scope
            .get("metadata.user_id")
            .and_then(Value::as_str)
            .ok_or_else(|| t("cli.memosGeneralVectors.ownerScopeMissing"))?;
        let cube = scope
            .get("metadata.mem_cube_id")
            .and_then(Value::as_str)
            .ok_or_else(|| t("cli.memosGeneralVectors.cubeScopeMissing"))?;
        Ok(json!({"user_id":owner,"mem_cube_id":cube})
            .as_object()
            .unwrap()
            .clone())
    }
    #[cfg(test)]
    fn milvus_filter(filter: &Map<String, Value>) -> Result<Map<String, Value>, String> {
        fn map_value(value: &Value) -> Result<Value, String> {
            if let Some(object) = value.as_object() {
                let mut mapped = Map::new();
                for (key, value) in object {
                    if key == "and" || key == "or" {
                        let values = value.as_array().ok_or("invalid logical filter")?;
                        mapped.insert(
                            key.clone(),
                            Value::Array(values.iter().map(map_value).collect::<Result<_, _>>()?),
                        );
                    } else if key == "not" {
                        mapped.insert(key.clone(), map_value(value)?);
                    } else if key == "metadata" {
                        let metadata = value
                            .as_object()
                            .ok_or("metadata filter must be an object")?;
                        for (field, predicate) in metadata {
                            let mapped_field = match field.as_str() {
                                "user_id" => "user_id",
                                "mem_cube_id" => "mem_cube_id",
                                _ => {
                                    return Err(t(
                                        "cli.memosGeneralVectors.unsupportedMilvusFilter",
                                    ));
                                }
                            };
                            mapped.insert(mapped_field.into(), predicate.clone());
                        }
                    } else {
                        let field = match key.as_str() {
                            "metadata.user_id" => "user_id",
                            "metadata.mem_cube_id" => "mem_cube_id",
                            _ => key,
                        };
                        mapped.insert(field.into(), value.clone());
                    }
                }
                Ok(Value::Object(mapped))
            } else {
                Err(t("cli.memosGeneralVectors.filterNotObject"))
            }
        }
        map_value(&Value::Object(filter.clone()))?
            .as_object()
            .cloned()
            .ok_or_else(|| t("cli.memosGeneralVectors.invalidFilter"))
    }
    fn from_milvus(item: MilvusItem) -> Result<VectorItem, String> {
        let model = item
            .payload
            .get("item")
            .and_then(Value::as_object)
            .ok_or_else(|| t("cli.memosGeneralVectors.milvusEnvelopeMissing"))?;
        if model.get("id").and_then(Value::as_str) != Some(item.id.as_str())
            || item.memory.as_deref() != model.get("memory").and_then(Value::as_str)
            || item.payload.get("user_id") != model["metadata"].get("user_id")
            || item.payload.get("mem_cube_id") != model["metadata"].get("mem_cube_id")
        {
            return Err(t("cli.memosGeneralVectors.milvusIdentityMismatch"));
        }
        Ok(VectorItem {
            id: item.id,
            vector: item.vector,
            payload: Some(model.clone()),
            score: item.score,
        })
    }
    pub fn add(&self, points: &[VectorItem]) -> Result<(), String> {
        match self {
            Self::Local {
                path,
                data,
                dimension,
                ..
            } => {
                let mut all = data
                    .lock()
                    .map_err(|_| t("cli.memosGeneralVectors.lockPoisoned"))?;
                for p in points {
                    if p.vector
                        .as_ref()
                        .is_none_or(|v| v.len() != *dimension || v.iter().any(|x| !x.is_finite()))
                    {
                        return Err(t("cli.memosGeneralVectors.invalidVector"));
                    }
                    if uuid::Uuid::parse_str(&p.id).is_err() {
                        return Err(t("cli.memosGeneralVectors.vectorIdNotUuid"));
                    }
                    all.retain(|x| x.id != p.id);
                    all.push(p.clone());
                }
                persist_local(path, &all)
            }
            Self::Qdrant { client, .. } => client.add(points),
            Self::Milvus { client, collection } => {
                let items = points.iter().map(|point| {
                    let model = point.payload.as_ref().ok_or("general text payload missing")?;
                    let memory = model.get("memory").and_then(Value::as_str).ok_or("general text memory missing")?;
                    let metadata = model.get("metadata").ok_or("general text metadata missing")?;
                    Ok(MilvusItem {id:point.id.clone(), memory:Some(memory.into()),original_text:Some(memory.into()),vector:point.vector.clone(),score:None,
                        payload:json!({"item":model,"user_id":metadata["user_id"],"mem_cube_id":metadata["mem_cube_id"]}).as_object().unwrap().clone()})
                }).collect::<Result<Vec<_>,String>>()?;
                client.add(collection, &items)
            }
        }
    }
    pub fn get_by_ids(&self, ids: &[String]) -> Result<Vec<VectorItem>, String> {
        match self {
            Self::Local { data, .. } => {
                let all = data
                    .lock()
                    .map_err(|_| t("cli.memosGeneralVectors.lockPoisoned"))?;
                Ok(all
                    .iter()
                    .filter(|p| ids.iter().any(|id| id == &p.id))
                    .cloned()
                    .collect())
            }
            Self::Qdrant { client, .. } => client.get_by_ids(ids),
            Self::Milvus { client, collection } => client
                .get_by_ids(collection, ids)?
                .into_iter()
                .map(Self::from_milvus)
                .collect(),
        }
    }
    pub fn get_by_id(&self, id: &str) -> Result<Option<VectorItem>, String> {
        Ok(self.get_by_ids(&[id.into()])?.into_iter().next())
    }
    pub fn get_by_filter(
        &self,
        scope: &Map<String, Value>,
        page_size: usize,
    ) -> Result<Vec<VectorItem>, String> {
        match self {
            Self::Local { data, .. } => {
                let all = data
                    .lock()
                    .map_err(|_| t("cli.memosGeneralVectors.lockPoisoned"))?;
                Ok(all
                    .iter()
                    .filter(|p| matches_scope(p, scope))
                    .take(page_size)
                    .cloned()
                    .collect())
            }
            Self::Qdrant { client, .. } => client.get_by_filter(scope, page_size),
            Self::Milvus { client, collection } => client
                .get_by_filter(collection, &Self::milvus_scope(scope)?, page_size)?
                .into_iter()
                .map(Self::from_milvus)
                .collect(),
        }
    }
    pub fn search(
        &self,
        vector: &[f64],
        top_k: usize,
        scope: &Map<String, Value>,
    ) -> Result<Vec<VectorItem>, String> {
        match self {
            Self::Local {
                data,
                dimension,
                metric,
                ..
            } => {
                if vector.len() != *dimension || vector.iter().any(|x| !x.is_finite()) {
                    return Err(t("cli.memosGeneralVectors.invalidQueryVector"));
                }
                let mut out: Vec<_> = data
                    .lock()
                    .map_err(|_| t("cli.memosGeneralVectors.lockPoisoned"))?
                    .iter()
                    .filter(|p| matches_scope(p, scope))
                    .filter_map(|p| {
                        let v = p.vector.as_ref()?;
                        Some((p, similarity(metric, vector, v)))
                    })
                    .filter(|(_, s)| s.is_finite())
                    .map(|(p, s)| {
                        let mut x = p.clone();
                        x.score = Some(s);
                        x
                    })
                    .collect();
                out.sort_by(|a, b| {
                    b.score
                        .partial_cmp(&a.score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                out.truncate(top_k);
                Ok(out)
            }
            Self::Qdrant { client, .. } => client.search(vector, top_k, scope),
            Self::Milvus { client, collection } => client
                .search(
                    collection,
                    vector,
                    "",
                    top_k,
                    &Self::milvus_scope(scope)?,
                    SearchKind::Dense,
                )?
                .into_iter()
                .map(Self::from_milvus)
                .collect(),
        }
    }
    pub fn delete_scoped(&self, ids: &[String], scope: &Map<String, Value>) -> Result<(), String> {
        match self {
            Self::Local { path, data, .. } => {
                let mut all = data
                    .lock()
                    .map_err(|_| t("cli.memosGeneralVectors.lockPoisoned"))?;
                all.retain(|p| !(ids.iter().any(|id| id == &p.id) && matches_scope(p, scope)));
                persist_local(path, &all)
            }
            Self::Qdrant { client, .. } => client.delete_scoped(ids, scope),
            Self::Milvus { client, collection } => {
                client.delete_scoped(collection, ids, &Self::milvus_scope(scope)?)
            }
        }
    }

    /// Delete every vector matching an explicit payload predicate, matching
    /// the public Qdrant and Milvus VecDB APIs. Empty predicates are rejected
    /// so callers cannot accidentally clear a collection.
    #[cfg(test)]
    fn delete_by_filter(&self, filter: &Map<String, Value>) -> Result<(), String> {
        if filter.is_empty() {
            return Err(t("cli.memosGeneralVectors.filterDeleteNeedsPredicate"));
        }
        match self {
            Self::Local { path, data, .. } => {
                let mut all = data
                    .lock()
                    .map_err(|_| t("cli.memosGeneralVectors.lockPoisoned"))?;
                all.retain(|point| !matches_scope(point, filter));
                persist_local(path, &all)
            }
            Self::Qdrant { client, .. } => client.delete_by_filter(filter),
            Self::Milvus { client, collection } => {
                client.delete_by_filter(collection, &Self::milvus_filter(filter)?)
            }
        }
    }
}

fn persist_local(path: &PathBuf, data: &[VectorItem]) -> Result<(), String> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(data).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    std::fs::rename(tmp, path).map_err(|e| e.to_string())
}
fn matches_scope(p: &VectorItem, scope: &Map<String, Value>) -> bool {
    if let Some(and) = scope.get("and").and_then(Value::as_array) {
        return and.iter().all(|branch| {
            branch
                .as_object()
                .is_some_and(|branch| matches_scope(p, branch))
        });
    }
    if let Some(or) = scope.get("or").and_then(Value::as_array) {
        return or.iter().any(|branch| {
            branch
                .as_object()
                .is_some_and(|branch| matches_scope(p, branch))
        });
    }
    if let Some(not) = scope.get("not").and_then(Value::as_object) {
        return !matches_scope(p, not);
    }
    scope.iter().all(|(k, v)| {
        let actual = p.payload.as_ref().and_then(|m| {
            let mut parts = k.split('.');
            let mut current = parts.next().and_then(|first| m.get(first));
            for part in parts {
                current = current.and_then(|value| value.get(part));
            }
            current
        });
        actual == Some(v)
    })
}
fn similarity(metric: &str, a: &[f64], b: &[f64]) -> f64 {
    let (mut dot, mut aa, mut bb, mut squared_distance) = (0., 0., 0., 0.);
    for (x, y) in a.iter().zip(b) {
        dot += x * y;
        aa += x * x;
        bb += y * y;
        let delta = x - y;
        squared_distance += delta * delta;
    }
    match metric {
        // Qdrant ranks larger scores first; negate distance to rank nearest first.
        "euclidean" => -squared_distance.sqrt(),
        "dot" => dot,
        _ if aa == 0. || bb == 0. => 0.,
        _ => dot / (aa.sqrt() * bb.sqrt()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(id: &str, vector: &[f64]) -> VectorItem {
        VectorItem {
            id: id.into(),
            vector: Some(vector.to_vec()),
            payload: Some(
                json!({"metadata":{"user_id":"u"}})
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
            score: None,
        }
    }

    #[test]
    fn local_search_honors_qdrant_distance_metric_and_dimension() {
        let store = |metric| Store::Local {
            path: PathBuf::from("unused"),
            dimension: 2,
            metric,
            data: Arc::new(Mutex::new(vec![
                point("00000000-0000-0000-0000-000000000001", &[1., 0.]),
                point("00000000-0000-0000-0000-000000000002", &[0., 1.]),
            ])),
        };
        let scope = Map::new();
        let euclidean = store("euclidean").search(&[0.9, 0.1], 2, &scope).unwrap();
        assert_eq!(euclidean[0].id, "00000000-0000-0000-0000-000000000001");
        let dot = store("dot").search(&[0.9, 0.1], 2, &scope).unwrap();
        assert_eq!(dot[0].score, Some(0.9));
        assert!(store("cosine").search(&[1.], 2, &scope).is_err());
    }

    #[test]
    fn local_filter_delete_requires_predicate_and_preserves_other_payloads() {
        let path =
            std::env::temp_dir().join(format!("poem-vector-filter-{}.json", uuid::Uuid::new_v4()));
        let store = Store::Local {
            path: path.clone(),
            dimension: 2,
            metric: "cosine",
            data: Arc::new(Mutex::new(vec![
                point("00000000-0000-0000-0000-000000000001", &[1., 0.]),
                {
                    let mut other = point("00000000-0000-0000-0000-000000000002", &[0., 1.]);
                    other
                        .payload
                        .as_mut()
                        .unwrap()
                        .insert("metadata".into(), json!({"user_id":"v"}));
                    other
                },
            ])),
        };
        assert!(store.delete_by_filter(&Map::new()).is_err());
        store.delete_by_filter(json!({"and":[{"metadata":{"user_id":"u"}},{"not":{"metadata":{"mem_cube_id":"other"}}}]}).as_object().unwrap()).unwrap();
        assert_eq!(store.get_by_filter(&Map::new(), 10).unwrap().len(), 1);
        let mapped = Store::milvus_filter(
            json!({"or":[{"metadata":{"user_id":"u"}},{"metadata":{"mem_cube_id":"c"}}]})
                .as_object()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(mapped["or"][0]["user_id"], "u");
        let _ = std::fs::remove_file(path);
    }
}
