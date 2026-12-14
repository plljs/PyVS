//! Protocol-neutral MemOS memory operations backed by the shared SQLite store.

use poem_db::sqlite_async::SqliteMemoryStore;
use poem_db::{
    MemoryAccessContext, MemoryEntry, MemoryExportBundle, MemoryImportPolicy, MemoryScope,
    MemoryStore,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug, thiserror::Error)]
pub enum MemoryApiError {
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("invalid memory request: {0}")]
    InvalidRequest(String),
    #[error("database error: {0}")]
    Database(String),
    #[error("request validation failed: {0}")]
    Validation(String),
    #[error("service unavailable: {0}")]
    ServiceUnavailable(String),
    #[error("unsupported operation: {0}")]
    Unsupported(String),
    #[error("upstream operation failed: {0}")]
    Upstream(String),
}

impl From<poem_db::DatabaseError> for MemoryApiError {
    fn from(error: poem_db::DatabaseError) -> Self {
        match error {
            poem_db::DatabaseError::InvalidInput(reason) => Self::InvalidRequest(reason),
            error => Self::Database(error.to_string()),
        }
    }
}
impl From<tokio::task::JoinError> for MemoryApiError {
    fn from(error: tokio::task::JoinError) -> Self {
        Self::Database(error.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemoryIdentity {
    pub workspace_id: String,
    pub cube_id: String,
    #[serde(default)]
    pub user_id: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
}

impl MemoryIdentity {
    pub fn validate(&self) -> Result<(), MemoryApiError> {
        for (name, value) in [
            ("workspaceId", self.workspace_id.as_str()),
            ("cubeId", self.cube_id.as_str()),
        ] {
            if value.trim().is_empty() || value.chars().any(char::is_control) {
                return Err(MemoryApiError::InvalidRequest(format!(
                    "{name} must be a non-empty printable string"
                )));
            }
        }
        if self.user_id.is_none() && self.agent_id.is_none() {
            return Err(MemoryApiError::InvalidRequest(
                "userId or agentId is required".into(),
            ));
        }
        for value in [&self.user_id, &self.agent_id, &self.session_id]
            .into_iter()
            .flatten()
        {
            if value.trim().is_empty() || value.chars().any(char::is_control) {
                return Err(MemoryApiError::InvalidRequest(
                    "identity components must be non-empty printable strings".into(),
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn access(&self) -> MemoryAccessContext {
        MemoryAccessContext {
            user_id: self.user_id.clone(),
            agent_id: self.agent_id.clone(),
            workspace_id: self.workspace_id.clone(),
            session_id: self.session_id.clone(),
            allow_cross_session: false,
            allow_cross_workspace: false,
            system: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AddMemoryRequest {
    pub identity: MemoryIdentity,
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub scope: MemoryScope,
    #[serde(default)]
    pub metadata: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateCubeRequest {
    pub identity: MemoryIdentity,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateCubeResponse {
    pub workspace_id: String,
    pub cube_id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateMemoryRequest {
    pub identity: MemoryIdentity,
    pub memory: MemoryEntry,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FeedbackRequest {
    pub identity: MemoryIdentity,
    pub memory_id: String,
    pub rating: i8,
    #[serde(default)]
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExportMemoryRequest {
    pub identity: MemoryIdentity,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImportMemoryRequest {
    pub identity: MemoryIdentity,
    pub bundle: MemoryExportBundle,
    pub policy: MemoryImportPolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SearchMemoryRequest {
    pub identity: MemoryIdentity,
    #[serde(default)]
    pub query: String,
    #[serde(default = "default_limit")]
    #[serde(alias = "top_k", alias = "topK")]
    pub limit: usize,
}

fn default_limit() -> usize {
    20
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeleteMemoryRequest {
    pub identity: MemoryIdentity,
    pub thread_id: String,
    pub key: String,
    #[serde(default = "default_delete_reason")]
    pub reason: String,
}

fn default_delete_reason() -> String {
    "memos_api_delete".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryResponse {
    pub memory: MemoryEntry,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchMemoryResponse {
    pub memories: Vec<MemoryEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_buckets: Vec<serde_json::Value>,
}

#[derive(Clone)]
pub struct MemoryApi {
    store: Arc<SqliteMemoryStore>,
    retriever: Option<Arc<dyn crate::memos_retrieval::MemoryRetriever>>,
    context_recall: Option<Arc<dyn crate::http_dream_search::ContextRecall>>,
}

impl MemoryApi {
    pub fn sqlite_store(&self) -> Arc<SqliteMemoryStore> {
        self.store.clone()
    }

    pub async fn open(path: impl AsRef<Path>) -> Result<Self, MemoryApiError> {
        Ok(Self {
            store: Arc::new(
                SqliteMemoryStore::new(path)
                    .await
                    .map_err(MemoryApiError::from)?,
            ),
            retriever: None,
            context_recall: None,
        })
    }

    pub fn from_store(store: Arc<SqliteMemoryStore>) -> Self {
        Self {
            store,
            retriever: None,
            context_recall: None,
        }
    }

    pub fn with_retriever(
        mut self,
        retriever: Arc<dyn crate::memos_retrieval::MemoryRetriever>,
    ) -> Self {
        self.retriever = Some(retriever);
        self
    }
    pub(crate) fn with_context_recall(
        mut self,
        recall: Option<Arc<dyn crate::http_dream_search::ContextRecall>>,
    ) -> Self {
        self.context_recall = recall;
        self
    }

    pub async fn list_cube_memories(
        &self,
        identity: &MemoryIdentity,
    ) -> Result<Vec<MemoryEntry>, MemoryApiError> {
        identity.validate()?;
        self.has_registered_cube_access(identity).await?;
        let access = identity.access();
        Ok(self
            .store
            .list_memories_authorized(&access)
            .await
            .map_err(MemoryApiError::from)?
            .into_iter()
            .filter(|entry| poem_db::memos_cube_store::in_cube(entry, &access, &identity.cube_id))
            .collect())
    }

    pub(crate) async fn has_registered_cube_access(
        &self,
        identity: &MemoryIdentity,
    ) -> Result<bool, MemoryApiError> {
        let registered = self
            .store
            .memos_cube_is_registered(&identity.access(), &identity.cube_id)
            .await?;
        match self
            .store
            .memos_cube_access(&identity.access(), &identity.cube_id)
            .await
        {
            Ok(true) => Ok(true),
            Ok(false) if registered => Err(MemoryApiError::Forbidden("Cube access denied".into())),
            Ok(false) => Ok(false),
            // Existing SQLite-only identities predate the explicit Cube registry.
            Err(poem_db::DatabaseError::InvalidInput(_)) if !registered => Ok(false),
            Err(error) => Err(error.into()),
        }
    }
    pub(crate) async fn revalidate_cube_access(
        &self,
        identity: &MemoryIdentity,
        registered: bool,
    ) -> Result<(), MemoryApiError> {
        if registered && !self.has_registered_cube_access(identity).await? {
            return Err(MemoryApiError::Forbidden(
                "Cube authorization revoked during retrieval".into(),
            ));
        }
        Ok(())
    }
    /// Candidate snapshots are read only. Remote backend records never enter SQLite.
    pub(crate) async fn retrieval_candidates(
        &self,
        identity: &MemoryIdentity,
    ) -> Result<
        (
            Vec<MemoryEntry>,
            Option<Arc<dyn crate::memos_retrieval::MemoryRetriever>>,
        ),
        MemoryApiError,
    > {
        let mut entries = self.list_cube_memories(identity).await?;
        let Some(retriever) = self.retriever.clone() else {
            return Ok((entries, None));
        };
        if !retriever.has_remote_cube(identity) {
            return Ok((entries, Some(retriever)));
        }
        if !self
            .store
            .memos_cube_access(&identity.access(), &identity.cube_id)
            .await?
        {
            return Err(MemoryApiError::Forbidden("Cube access denied".into()));
        }
        let source = retriever.clone();
        let bound_identity = identity.clone();
        let remote = tokio::task::spawn_blocking(move || source.bind_remote(&bound_identity))
            .await?
            .map_err(MemoryApiError::Upstream)?;
        if !self
            .store
            .memos_cube_access(&identity.access(), &identity.cube_id)
            .await?
        {
            return Err(MemoryApiError::Forbidden(
                "Cube access revoked during remote read".into(),
            ));
        }
        if let Some((remote, bound)) = remote {
            let mut ids = entries
                .iter()
                .map(|e| e.id.clone())
                .collect::<std::collections::HashSet<_>>();
            for entry in remote {
                if !ids.insert(entry.id.clone()) {
                    return Err(MemoryApiError::Upstream(
                        "remote/local candidate ID collision".into(),
                    ));
                }
                entries.push(entry);
            }
            Ok((entries, Some(bound)))
        } else {
            Ok((entries, Some(retriever)))
        }
    }

    pub async fn get_cube_memories_by_ids(
        &self,
        identity: &MemoryIdentity,
        ids: &[String],
    ) -> Result<Vec<MemoryEntry>, MemoryApiError> {
        identity.validate()?;
        self.has_registered_cube_access(identity).await?;
        self.store
            .get_memories_by_ids_in_cube(&identity.access(), &identity.cube_id, ids)
            .await
            .map_err(MemoryApiError::from)
    }

    pub async fn create_cube(
        &self,
        request: CreateCubeRequest,
    ) -> Result<CreateCubeResponse, MemoryApiError> {
        request.identity.validate()?;
        self.store
            .ensure_memos_identity(&request.identity.access())
            .await
            .map_err(MemoryApiError::from)?;
        if !self
            .store
            .memos_cube_access(&request.identity.access(), &request.identity.cube_id)
            .await
            .map_err(MemoryApiError::from)?
        {
            let name = request
                .name
                .unwrap_or_else(|| request.identity.cube_id.clone());
            self.store
                .create_memos_cube(
                    &request.identity.access(),
                    &request.identity.cube_id,
                    &name,
                    request.path.as_deref(),
                )
                .await
                .map_err(MemoryApiError::from)?;
            return Ok(CreateCubeResponse {
                workspace_id: request.identity.workspace_id,
                cube_id: request.identity.cube_id,
                name,
            });
        }
        Ok(CreateCubeResponse {
            workspace_id: request.identity.workspace_id,
            cube_id: request.identity.cube_id.clone(),
            name: request.name.unwrap_or(request.identity.cube_id),
        })
    }

    pub async fn add(&self, request: AddMemoryRequest) -> Result<MemoryResponse, MemoryApiError> {
        self.add_with_dream_signal(request, false).await
    }
    pub(crate) async fn add_with_dream_signal(
        &self,
        request: AddMemoryRequest,
        dream_enabled: bool,
    ) -> Result<MemoryResponse, MemoryApiError> {
        let started = Instant::now();
        request.identity.validate()?;
        if request.key.trim().is_empty() || request.value.trim().is_empty() {
            return Err(MemoryApiError::InvalidRequest(
                "key and value must be non-empty".into(),
            ));
        }
        let session = request.identity.session_id.clone().ok_or_else(|| {
            MemoryApiError::InvalidRequest("sessionId is required for add".into())
        })?;
        let session_id = poem_protocol::SessionId::new(&session)
            .map_err(|e| MemoryApiError::InvalidRequest(e.to_string()))?;
        self.store
            .ensure_session(&session_id, Path::new("."))
            .await
            .map_err(MemoryApiError::from)?;
        let mut entry = MemoryEntry::new(session_id, request.scope, request.key, request.value)
            .with_ownership(
                request.identity.workspace_id.clone(),
                request.identity.user_id.clone(),
                request.identity.agent_id.clone(),
            );
        entry.metadata["mem_cube_id"] = Value::String(request.identity.cube_id.clone());
        entry.metadata["memory_mode"] = Value::String("memos".into());
        if let Some(metadata) = request.metadata {
            let source = metadata.as_object().ok_or_else(|| {
                MemoryApiError::InvalidRequest("metadata must be a JSON object".into())
            })?;
            entry
                .metadata
                .as_object_mut()
                .ok_or_else(|| {
                    MemoryApiError::InvalidRequest("memory metadata is not an object".into())
                })?
                .extend(source.clone());
        }
        // Request metadata cannot move the record to another cube or mode.
        entry.metadata["mem_cube_id"] = Value::String(request.identity.cube_id.clone());
        entry.metadata["memory_mode"] = Value::String("memos".into());
        entry.validate().map_err(MemoryApiError::InvalidRequest)?;
        let dream_ids = if dream_enabled {
            vec![entry.id.clone()]
        } else {
            Vec::new()
        };
        let result = self
            .store
            .save_memories_in_cube_with_dream_signals(
                &request.identity.access(),
                &request.identity.cube_id,
                vec![entry.clone()],
                &dream_ids,
            )
            .await
            .map_err(MemoryApiError::from)?
            .pop()
            .ok_or_else(|| MemoryApiError::Database("memory write returned no record".into()))?;
        let _ = self
            .store
            .record_metric(
                Some(&session),
                "memos.add.latency_ms",
                started.elapsed().as_secs_f64() * 1000.0,
            )
            .await;
        let _ = self
            .store
            .record_metric(Some(&session), "memos.add.calls", 1.0)
            .await;
        Ok(MemoryResponse { memory: result })
    }

    pub async fn update(
        &self,
        request: UpdateMemoryRequest,
    ) -> Result<MemoryResponse, MemoryApiError> {
        request.identity.validate()?;
        let access = request.identity.access();
        let existing = self
            .store
            .list_memories_authorized(&access)
            .await
            .map_err(MemoryApiError::from)?
            .into_iter()
            .find(|entry| {
                entry.id == request.memory.id
                    && entry.metadata["mem_cube_id"].as_str()
                        == Some(request.identity.cube_id.as_str())
            })
            .ok_or_else(|| {
                MemoryApiError::InvalidRequest("memory not found or not authorized".into())
            })?;
        let mut memory = request.memory;
        memory.workspace_id = access.workspace_id;
        memory.owner_user_id = existing.owner_user_id;
        memory.owner_agent_id = existing.owner_agent_id;
        memory.thread_id = existing.thread_id;
        memory.key = existing.key;
        memory.created_at = existing.created_at;
        memory.deleted_at = existing.deleted_at;
        memory.deleted_by = existing.deleted_by;
        memory.deletion_reason = existing.deletion_reason;
        if !memory.metadata.is_object() {
            return Err(MemoryApiError::InvalidRequest(
                "metadata must be an object".into(),
            ));
        }
        memory.metadata["mem_cube_id"] = Value::String(request.identity.cube_id.clone());
        memory.metadata["memory_mode"] = Value::String("memos".into());
        memory.updated_at = chrono::Utc::now().timestamp().max(existing.updated_at);
        memory.validate().map_err(MemoryApiError::InvalidRequest)?;
        let memory = self
            .store
            .update_memory_in_cube(
                &request.identity.access(),
                &request.identity.cube_id,
                memory,
            )
            .await
            .map_err(MemoryApiError::from)?;
        Ok(MemoryResponse { memory })
    }

    pub async fn feedback(
        &self,
        request: FeedbackRequest,
    ) -> Result<MemoryResponse, MemoryApiError> {
        request.identity.validate()?;
        if !(1..=5).contains(&request.rating) {
            return Err(MemoryApiError::InvalidRequest(
                "rating must be between 1 and 5".into(),
            ));
        }
        let access = request.identity.access();
        let mut memory = self
            .store
            .list_memories_authorized(&access)
            .await
            .map_err(MemoryApiError::from)?
            .into_iter()
            .find(|entry| {
                entry.id == request.memory_id
                    && entry.metadata["mem_cube_id"].as_str()
                        == Some(request.identity.cube_id.as_str())
            })
            .ok_or_else(|| {
                MemoryApiError::InvalidRequest("memory not found or not authorized".into())
            })?;
        memory.metadata["feedback"] =
            serde_json::json!({"rating":request.rating,"comment":request.comment});
        memory.updated_at = chrono::Utc::now().timestamp().max(memory.updated_at);
        let memory = self
            .store
            .update_memory_in_cube(
                &request.identity.access(),
                &request.identity.cube_id,
                memory,
            )
            .await
            .map_err(MemoryApiError::from)?;
        Ok(MemoryResponse { memory })
    }

    pub async fn export(
        &self,
        request: ExportMemoryRequest,
    ) -> Result<MemoryExportBundle, MemoryApiError> {
        request.identity.validate()?;
        self.store
            .export_cube_memories(&request.identity.access(), &request.identity.cube_id)
            .await
            .map_err(MemoryApiError::from)
    }

    pub async fn import(&self, request: ImportMemoryRequest) -> Result<u64, MemoryApiError> {
        request.identity.validate()?;
        self.store
            .ensure_memos_identity(&request.identity.access())
            .await
            .map_err(MemoryApiError::from)?;
        self.store
            .import_cube_memories(
                &request.identity.access(),
                &request.identity.cube_id,
                request.bundle,
                request.policy,
            )
            .await
            .map_err(MemoryApiError::from)
    }

    pub async fn search(
        &self,
        request: SearchMemoryRequest,
    ) -> Result<SearchMemoryResponse, MemoryApiError> {
        self.search_with_options(request, Default::default()).await
    }

    pub async fn search_with_options(
        &self,
        request: SearchMemoryRequest,
        options: crate::memos_retrieval::SearchOptions,
    ) -> Result<SearchMemoryResponse, MemoryApiError> {
        let started = Instant::now();
        options.validate()?;
        let registered_cube = self.has_registered_cube_access(&request.identity).await?;
        let (entries, retriever) = self.retrieval_candidates(&request.identity).await?;
        let retriever = if !entries.is_empty()
            && request.limit > 0
            && options.graph_max_hops > 0
            && retriever.as_ref().is_none_or(|r| !r.uses_native_graph())
        {
            let mut seeds = crate::memos_retrieval::lexical_scores(&request.query, &entries);
            seeds.retain(|(_, score)| *score > 0.0);
            seeds.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            seeds.truncate(8);
            let seed_ids = seeds.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>();
            if seed_ids.is_empty() {
                retriever
            } else {
                let visible_ids = entries
                    .iter()
                    .map(|entry| entry.id.clone())
                    .collect::<Vec<_>>();
                let expanded = self
                    .store
                    .expand_memory_ids_in_cube_with_visible_ids(
                        &request.identity.access(),
                        &seed_ids,
                        options.graph_max_hops,
                        256,
                        &request.identity.cube_id,
                        &visible_ids,
                    )
                    .await?;
                let prior = seeds.first().map(|(_, score)| score * 0.5).unwrap_or(0.0);
                Some(Arc::new(crate::memos_retrieval::GraphExpandedRetriever {
                    inner: retriever,
                    priors: expanded
                        .into_iter()
                        .filter(|id| !seed_ids.contains(id))
                        .map(|id| (id, prior))
                        .collect(),
                })
                    as Arc<dyn crate::memos_retrieval::MemoryRetriever>)
            }
        } else {
            retriever
        };
        let context_recall = self.context_recall.clone();
        let cube = request.identity.cube_id.clone();
        let (memories, context_hits, budget, exceeded) = tokio::task::spawn_blocking(move || {
            let scope = poem_memory::memos_operation_budget::BudgetScope::enter(8, 131072)
                .map_err(MemoryApiError::Validation)?;
            let context_hits = context_recall
                .map(|recall| recall.recall(&request.query, &entries))
                .unwrap_or_default();
            let result = crate::memos_retrieval::retrieve_entries(
                &request.query,
                entries.clone(),
                request.limit,
                &options,
                retriever.as_deref(),
            );
            let (budget, exceeded) = scope.snapshot();
            let memories = if exceeded {
                let mut fallback = options.clone();
                fallback.deep = false;
                fallback.mode = "fast".into();
                fallback.rerank = false;
                if matches!(fallback.dedup.as_str(), "mmr" | "sim") {
                    fallback.dedup = "exact".into();
                }
                crate::memos_retrieval::retrieve_entries(
                    &request.query,
                    entries,
                    request.limit,
                    &fallback,
                    None,
                )?
            } else {
                result?
            };
            Ok::<_, MemoryApiError>((memories, context_hits, budget, exceeded))
        })
        .await
        .map_err(MemoryApiError::from)??;
        // Recheck canonical lifecycle/ownership after a potentially slow model call.
        let (current, _) = self.retrieval_candidates(&request.identity).await?;
        self.revalidate_cube_access(&request.identity, registered_cube)
            .await?;
        for (metric, value) in [
            ("memos.search.llm_calls", budget.llm_calls as f64),
            ("memos.search.tokens_estimated", budget.tokens as f64),
            (
                "memos.search.budget_exceeded",
                if exceeded { 1.0 } else { 0.0 },
            ),
        ] {
            let _ = self
                .store
                .record_metric(request.identity.session_id.as_deref(), metric, value)
                .await;
        }
        let response = SearchMemoryResponse {
            memories: memories.revalidate(&current),
            context_buckets: crate::http_dream_search::bucket(&cube, context_hits, &current),
        };
        let _ = self
            .store
            .record_metric(
                Some(&request.identity.session_id.clone().unwrap_or_default()),
                "memos.search.latency_ms",
                started.elapsed().as_secs_f64() * 1000.0,
            )
            .await;
        let _ = self
            .store
            .record_metric(
                Some(&request.identity.session_id.clone().unwrap_or_default()),
                "memos.search.calls",
                1.0,
            )
            .await;
        Ok(response)
    }

    pub async fn delete(&self, request: DeleteMemoryRequest) -> Result<bool, MemoryApiError> {
        request.identity.validate()?;
        let session_id = poem_protocol::SessionId::new(request.thread_id)
            .map_err(|e| MemoryApiError::InvalidRequest(e.to_string()))?;
        self.store
            .tombstone_memory_in_cube(
                &request.identity.access(),
                &request.identity.cube_id,
                &session_id,
                &request.key,
                &request.reason,
            )
            .await
            .map_err(MemoryApiError::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn identity() -> MemoryIdentity {
        MemoryIdentity {
            workspace_id: "workspace".into(),
            cube_id: "cube".into(),
            user_id: Some("user".into()),
            agent_id: None,
            session_id: Some("session".into()),
        }
    }

    #[tokio::test]
    async fn add_search_and_delete_share_the_storage_shape() {
        let dir = tempdir().unwrap();
        let api = MemoryApi::open(dir.path().join("memory.sqlite"))
            .await
            .unwrap();
        api.store
            .ensure_memos_identity(&identity().access())
            .await
            .expect("identity");
        api.store
            .create_memos_cube(&identity().access(), "cube", "Cube", None)
            .await
            .expect("cube");
        let response = api
            .add(AddMemoryRequest {
                identity: identity(),
                key: "drink".into(),
                value: "I prefer tea".into(),
                scope: MemoryScope::User,
                metadata: Some(serde_json::json!({"source":"chat"})),
            })
            .await
            .expect("add");
        assert_eq!(response.memory.metadata["mem_cube_id"], "cube");
        assert_eq!(response.memory.metadata["memory_mode"], "memos");
        assert_eq!(
            api.search(SearchMemoryRequest {
                identity: identity(),
                query: "tea".into(),
                limit: 5
            })
            .await
            .unwrap()
            .memories
            .len(),
            1
        );
        assert!(
            api.delete(DeleteMemoryRequest {
                identity: identity(),
                thread_id: "session".into(),
                key: "drink".into(),
                reason: "test".into()
            })
            .await
            .unwrap()
        );
        assert!(
            api.search(SearchMemoryRequest {
                identity: identity(),
                query: "tea".into(),
                limit: 5
            })
            .await
            .unwrap()
            .memories
            .is_empty()
        );
    }

    #[tokio::test]
    async fn create_cube_bootstraps_a_fresh_api_database() {
        let dir = tempdir().unwrap();
        let api = MemoryApi::open(dir.path().join("memory.sqlite"))
            .await
            .unwrap();
        let created = api
            .create_cube(CreateCubeRequest {
                identity: identity(),
                name: Some("Personal".into()),
                path: None,
            })
            .await
            .unwrap();
        assert_eq!(created.cube_id, "cube");
        let response = api
            .add(AddMemoryRequest {
                identity: identity(),
                key: "language".into(),
                value: "Rust".into(),
                scope: MemoryScope::User,
                metadata: None,
            })
            .await
            .unwrap();
        assert_eq!(response.memory.workspace_id, "workspace");
    }
}
