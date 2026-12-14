//! Shared activation adapters: local context preparation or explicitly configured vLLM prefill.
use poem_api::memos_vllm::VllmPrefillClient;
use poem_i18n::{t, t_with_params};
use poem_memory::memos_vllm_cache::VllmPreloader;
use poem_sandbox::NetworkGuard;

/// Backend-neutral extraction; local context caches never claim GPU KV execution.
pub trait ActivationPreloader: Send + Sync {
    fn is_local(&self) -> bool {
        false
    }
    fn extract_activation(&self, text: &str) -> Result<serde_json::Value, String>;
    fn accepts_cache(&self, cache: &serde_json::Value) -> bool {
        !self.is_local() || cache["backend"] == "local_activation"
    }
}

/// Prepare a reusable context directly in process, without a model or network client.
pub struct LocalActivationRuntime;
impl ActivationPreloader for LocalActivationRuntime {
    fn is_local(&self) -> bool {
        true
    }
    fn extract_activation(&self, text: &str) -> Result<serde_json::Value, String> {
        Ok(serde_json::json!({"backend":"local_activation", "memory":text}))
    }
}

impl ActivationPreloader for VllmRuntime {
    fn accepts_cache(&self, cache: &serde_json::Value) -> bool {
        cache["memory"].is_string() && cache["backend"] != "local_activation"
    }
    fn extract_activation(&self, text: &str) -> Result<serde_json::Value, String> {
        let item = poem_memory::memos_vllm_cache::VllmCacheMemory::extract(self, text)?;
        serde_json::to_value(item).map_err(|error| error.to_string())
    }
}

pub struct HfActivationRuntime(crate::memos_hf_runtime::HfLlm);
impl ActivationPreloader for HfActivationRuntime {
    fn extract_activation(&self, text: &str) -> Result<serde_json::Value, String> {
        let memory = self.0.build_kv_cache(&serde_json::json!(text))?;
        Ok(serde_json::json!({"backend":"kv_cache","memory":memory}))
    }
    fn accepts_cache(&self, cache: &serde_json::Value) -> bool {
        if cache["backend"] != "kv_cache"
            || cache["memory"]["model_identity"].as_str() != Some(self.0.model_identity())
        {
            return false;
        }
        // A matching identity alone cannot establish a usable tensor cache.
        // Deserialize directly from the JSON reference, avoiding a second
        // clone of the potentially large byte arrays before validation.
        let Ok(memory) =
            <poem_memory::memos_hf_cache::Cache as serde::Deserialize<'_>>::deserialize(
                &cache["memory"],
            )
        else {
            return false;
        };
        if memory.validate().is_err() {
            return false;
        }
        let Some(first) = memory.layers.first() else {
            return false;
        };
        // NativeDecoder emits [batch, heads, sequence, head_dim] tensors.  A
        // cache with a matching model identity but a different layout must be
        // rejected before it reaches attention kernels; otherwise a durable
        // snapshot can be accepted and fail much later during generation.
        if first.keys.shape.len() != 4 || first.values.shape != first.keys.shape {
            return false;
        }
        let batch = first.keys.shape[0];
        let heads = first.keys.shape[1];
        let sequence = first.keys.shape[2];
        let head_dim = first.keys.shape[3];
        batch == 1
            && heads > 0
            && sequence > 0
            && head_dim > 0
            && memory.layers.iter().all(|layer| {
                layer.keys.shape.len() == 4
                    && layer.values.shape == layer.keys.shape
                    && layer.keys.shape[0] == batch
                    && layer.keys.shape[1] == heads
                    && layer.keys.shape[2] == sequence
                    && layer.keys.shape[3] == head_dim
            })
    }
}

pub fn activation_from_config(
    context: &crate::CliContext,
    config: &poem_config::memos_cube_config::MemoryConfigFactory,
) -> Result<std::sync::Arc<dyn ActivationPreloader>, String> {
    match config.backend.as_str() {
        "local_activation" => Ok(std::sync::Arc::new(LocalActivationRuntime)),
        "vllm_kv_cache" => Ok(std::sync::Arc::new(
            VllmRuntime::from_memory_config(
                config,
                crate::runtime::model_api_network_guard(context),
            )?
            .with_timeout(context.timeout)?,
        )),
        "kv_cache" => {
            let llm = config
                .extractor_llm
                .as_ref()
                .ok_or_else(|| t("cli.memosVllmRuntime.nativeKvExtractorMissing"))?;
            match crate::memos_llm_factory::ModelLlm::from_context(context, llm.clone())? {
                crate::memos_llm_factory::ModelLlm::HuggingFace(model) => {
                    Ok(std::sync::Arc::new(HfActivationRuntime(model)))
                }
                _ => Err(t("cli.memosVllmRuntime.nativeKvRequiresHf")),
            }
        }
        backend => Err(t_with_params(
            "cli.memosVllmRuntime.unsupportedBackend",
            &[("backend", backend)],
        )),
    }
}

pub struct VllmRuntime {
    client: VllmPrefillClient,
}

impl VllmRuntime {
    pub fn with_timeout(mut self, timeout: std::time::Duration) -> Result<Self, String> {
        self.client = self.client.with_timeout(timeout)?;
        Ok(self)
    }
    pub fn from_memory_config(
        config: &poem_config::memos_cube_config::MemoryConfigFactory,
        guard: NetworkGuard,
    ) -> Result<Self, String> {
        use poem_config::memos_llm::ProviderConfig;
        if config.backend != "vllm_kv_cache" {
            return Err(t("cli.memosVllmRuntime.requiresKvCacheConfig"));
        }
        let llm = config
            .extractor_llm
            .as_ref()
            .ok_or_else(|| t("cli.memosVllmRuntime.vllmExtractorMissing"))?;
        let ProviderConfig::Vllm(provider) = &llm.provider else {
            return Err(t("cli.memosVllmRuntime.vllmRequiresExtractor"));
        };
        let mut client = VllmPrefillClient::new(
            &provider.api_base,
            provider.api_key.clone(),
            llm.common.model_name_or_path.clone(),
            guard,
        )?;
        if let Some(headers) = &llm.common.default_headers {
            client = client.with_headers(headers)?;
        }
        Ok(Self { client })
    }
    pub fn new(
        base: &str,
        key: String,
        model: String,
        guard: NetworkGuard,
    ) -> Result<Self, String> {
        Ok(Self {
            client: VllmPrefillClient::new(base, key, model, guard)?,
        })
    }
}

impl VllmPreloader for VllmRuntime {
    fn build_vllm_kv_cache(&self, text: &str) -> Result<String, String> {
        self.client.prefill_cache(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unchanged_periodic_activation_consumes_interval_durably_without_http() {
        let dir = tempfile::tempdir().unwrap();
        let mut context =
            crate::CliContext::snapshot().with_workspace_root(dir.path().to_path_buf());
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        context.config.remove("userId");
        context.config.remove("accountId");
        let session = poem_protocol::SessionId::new("activation-periodic").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "fact",
            "tea",
            "conversation",
            None,
            serde_json::json!({"mem_cube_id":cube}),
        )
        .unwrap();
        let access = crate::memory::memory_access_context(&context, &session);
        let path = crate::memory::persistent_memory_database_path(&context);
        let texts = vec!["tea".to_string()];
        let payload = serde_json::json!({"composed_text_memory":poem_memory::memos_activation_manager::compose(&texts),"text_memories":texts,"timestamp":"2020-01-01T00:00:00Z","cache":{"memory":"existing server prompt"}});
        let saved_access = access.clone();
        let saved_path = path.clone();
        let saved_cube = cube.clone();
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(saved_path).await?;
                store
                    .replace_activation_cache_with_event(
                        &saved_access,
                        "root",
                        &saved_cube,
                        0,
                        &payload,
                        None,
                    )
                    .await?;
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
        let guard =
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests();
        let runtime = VllmRuntime::new(
            "http://127.0.0.1:1/v1",
            String::new(),
            "model".into(),
            guard,
        )
        .unwrap();
        use poem_memory::memos_activation_manager::ActivationUpdate;
        assert_eq!(
            update_activation_periodically(&context, &session, &runtime, &texts, "query", 3600.0)
                .unwrap(),
            ActivationUpdate::Unchanged
        );
        assert_eq!(
            update_activation_periodically(&context, &session, &runtime, &texts, "query", 3600.0)
                .unwrap(),
            ActivationUpdate::NotDue
        );
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                let (version, payload) = store
                    .activation_cache(&access, "root", &cube)
                    .await?
                    .unwrap();
                assert_eq!(version, 2);
                assert!(payload["last_activation_check_at"].is_string());
                assert_eq!(payload["timestamp"], "2020-01-01T00:00:00Z");
                assert!(
                    store
                        .memory_events(&access, "root", &cube, 0, 10)
                        .await?
                        .is_empty()
                );
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
    }
    #[test]
    fn factory_uses_native_config_and_rejects_mismatched_backend() {
        let mut value = serde_json::json!({"backend":"vllm_kv_cache","config":{"extractor_llm":{"backend":"vllm","config":{"model_name_or_path":"model","api_base":"http://localhost:8088/v1","default_headers":{"x-memos":"enabled"}}}}});
        let environment = std::collections::BTreeMap::new();
        let guard = || {
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests()
        };
        let config =
            poem_config::memos_cube_config::MemoryConfigFactory::parse(&value, &environment)
                .unwrap();
        assert!(VllmRuntime::from_memory_config(&config, guard()).is_ok());
        value["config"]["extractor_llm"]["config"]["default_headers"] =
            serde_json::json!({"host":"elsewhere"});
        let config =
            poem_config::memos_cube_config::MemoryConfigFactory::parse(&value, &environment)
                .unwrap();
        assert!(VllmRuntime::from_memory_config(&config, guard()).is_err());
        value["backend"] = serde_json::json!("kv_cache");
        let config =
            poem_config::memos_cube_config::MemoryConfigFactory::parse(&value, &environment)
                .unwrap();
        assert!(VllmRuntime::from_memory_config(&config, guard()).is_err());
    }
}

/// Authorize durable state before network extraction; commit with version CAS afterwards.
pub fn update_activation(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    runtime: &dyn ActivationPreloader,
    texts: &[String],
    label: &str,
) -> Result<poem_memory::memos_activation_manager::ActivationUpdate, crate::CliError> {
    update_activation_inner(context, session, runtime, texts, label, None)
}
pub fn update_activation_periodically(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    runtime: &dyn ActivationPreloader,
    texts: &[String],
    label: &str,
    interval: f64,
) -> Result<poem_memory::memos_activation_manager::ActivationUpdate, crate::CliError> {
    if !interval.is_finite() || interval < 0.0 {
        return Err(crate::CliError::InvalidInput {
            reason: "invalid activation interval".into(),
        });
    }
    update_activation_inner(context, session, runtime, texts, label, Some(interval))
}
fn update_activation_inner(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    runtime: &dyn ActivationPreloader,
    texts: &[String],
    label: &str,
    interval: Option<f64>,
) -> Result<poem_memory::memos_activation_manager::ActivationUpdate, crate::CliError> {
    use poem_memory::memos_activation_manager::{ActivationBackend, ActivationCacheItem};
    if !context.allow_write {
        return Err(crate::CliError::PermissionDenied);
    }
    let access = crate::memory::memory_access_context(context, session);
    let user = access
        .user_id
        .clone()
        .ok_or(crate::CliError::PermissionDenied)?;
    let cube = access.workspace_id.clone();
    let path = crate::memory::persistent_memory_database_path(context);
    let snapshot = {
        let access = access.clone();
        let user = user.clone();
        let cube = cube.clone();
        let path = path.clone();
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                store.activation_cache(&access, &user, &cube).await
            },
            context.timeout,
        )?
    };
    let backend_changed = snapshot
        .as_ref()
        .is_some_and(|(_, payload)| !runtime.accepts_cache(&payload["cache"]));
    if let (Some(interval), Some((_, payload))) =
        (interval.filter(|_| !backend_changed), snapshot.as_ref())
    {
        let last = payload
            .get("last_activation_check_at")
            .unwrap_or(&payload["timestamp"])
            .as_str()
            .ok_or_else(|| crate::CliError::Config {
                reason: "invalid activation check time".into(),
            })?;
        let last = chrono::DateTime::parse_from_rfc3339(last)
            .map_err(|_| crate::CliError::Config {
                reason: "invalid activation check time".into(),
            })?
            .with_timezone(&chrono::Utc);
        if !poem_memory::memos_monitor_model::timed_trigger(last, chrono::Utc::now(), interval)
            .map_err(|reason| crate::CliError::Config { reason })?
        {
            return Ok(poem_memory::memos_activation_manager::ActivationUpdate::NotDue);
        }
    }
    let (version, previous) = match snapshot.as_ref() {
        Some((version, payload)) => (
            *version,
            if backend_changed {
                None
            } else {
                Some(
                    serde_json::from_value::<ActivationCacheItem>(payload.clone()).map_err(
                        |_| crate::CliError::Config {
                            reason: "invalid activation cache state".into(),
                        },
                    )?,
                )
            },
        ),
        None => (0, None),
    };
    struct Backend<'a> {
        context: &'a crate::CliContext,
        runtime: &'a dyn ActivationPreloader,
        access: poem_db::MemoryAccessContext,
        user: String,
        cube: String,
        path: std::path::PathBuf,
        version: u64,
        previous: Option<ActivationCacheItem>,
    }
    impl ActivationBackend for Backend<'_> {
        fn latest(&self, user: &str, cube: &str) -> Result<Option<ActivationCacheItem>, String> {
            if user != self.user || cube != self.cube {
                return Err("activation scope mismatch".into());
            }
            Ok(self.previous.clone())
        }
        fn extract(
            &self,
            _user: &str,
            _cube: &str,
            text: &str,
        ) -> Result<serde_json::Value, String> {
            self.runtime.extract_activation(text)
        }
        fn replace_and_dump(
            &self,
            user: &str,
            cube: &str,
            _expected: Option<&ActivationCacheItem>,
            new: &ActivationCacheItem,
            label: &str,
        ) -> Result<(), String> {
            if user != self.user || cube != self.cube {
                return Err("activation scope mismatch".into());
            }
            let access = self.access.clone();
            let user = self.user.clone();
            let cube = self.cube.clone();
            let path = self.path.clone();
            let version = self.version;
            let payload = serde_json::to_value(new).map_err(|error| error.to_string())?;
            let original = self
                .previous
                .as_ref()
                .map(|item| item.text_memories.as_slice())
                .unwrap_or(&[]);
            let mut event = poem_memory::memos_working_log::activation_event(
                original,
                &new.text_memories,
                &user,
                &cube,
            );
            if let Some(event) = event.as_mut() {
                event["trigger_label"] = serde_json::json!(label);
            }
            crate::memory::run_memory_async(
                async move {
                    let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                    store
                        .replace_activation_cache_with_event(
                            &access,
                            &user,
                            &cube,
                            version,
                            &payload,
                            event.as_ref(),
                        )
                        .await?;
                    Ok(())
                },
                self.context.timeout,
            )
            .map_err(|error| error.to_string())
        }
    }
    let backend = Backend {
        context,
        runtime,
        access,
        user: user.clone(),
        cube: cube.clone(),
        path,
        version,
        previous,
    };
    let result = poem_memory::memos_activation_manager::update(
        &backend,
        &user,
        &cube,
        texts,
        label,
        chrono::Utc::now(),
    )
    .map_err(|reason| crate::CliError::Config { reason })?;
    if interval.is_some()
        && result == poem_memory::memos_activation_manager::ActivationUpdate::Unchanged
    {
        let mut payload = snapshot.unwrap().1;
        payload["last_activation_check_at"] = serde_json::json!(chrono::Utc::now().to_rfc3339());
        let access = backend.access.clone();
        let path = backend.path.clone();
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                store
                    .replace_activation_cache_with_event(
                        &access, &user, &cube, version, &payload, None,
                    )
                    .await?;
                Ok(())
            },
            context.timeout,
        )?;
    }
    Ok(result)
}

#[cfg(test)]
mod local_activation_tests {
    use super::*;
    use poem_memory::memos_activation_manager::ActivationUpdate;

    #[test]
    fn local_activation_roundtrip_interval_recall_and_deletion_without_network() {
        let dir = tempfile::tempdir().unwrap();
        let mut context =
            crate::CliContext::snapshot().with_workspace_root(dir.path().to_path_buf());
        context.config.remove("userId");
        context.config.remove("accountId");
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        context.runtime_config.project.legacy_extra.insert("memoryScheduler".into(), serde_json::json!({"enabled":true,"activation":{"backend":"local_activation","config":{}}}));
        context.runtime_config.project.api.api_key = None;
        context.runtime_config.project.api.base_url = None;
        context.runtime_config.project.api.model = None;
        context.runtime_config.project.legacy_extra.insert(
            "memoryVector".into(),
            serde_json::json!({"endpoint":"http://127.0.0.1:1"}),
        );
        context.runtime_config.project.legacy_extra.insert(
            "memoryReranker".into(),
            serde_json::json!({"endpoint":"http://127.0.0.1:1","apiKey":"obsolete"}),
        );
        poem_config::internal_memory::apply(&mut context.runtime_config.project);
        let session = poem_protocol::SessionId::new("local-activation").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "local_fact",
            "prefers green tea",
            "conversation",
            None,
            serde_json::json!({"mem_cube_id":cube}),
        )
        .unwrap();
        let texts = vec![
            "prefers green tea".into(),
            "inaccessible stale memory".into(),
        ];
        let runtime = LocalActivationRuntime;
        assert_eq!(
            update_activation_periodically(
                &context,
                &session,
                &runtime,
                &texts,
                "local-test",
                3600.
            )
            .unwrap(),
            ActivationUpdate::Updated
        );
        assert_eq!(
            update_activation_periodically(
                &context,
                &session,
                &runtime,
                &texts,
                "local-test",
                3600.
            )
            .unwrap(),
            ActivationUpdate::NotDue
        );
        let section =
            crate::memory::load_selected_memory_section(&context, &session, "unrelated-query")
                .unwrap()
                .unwrap();
        assert!(section.contains("prefers green tea"));
        assert!(!section.contains("inaccessible stale memory"));
        crate::memory::delete_persistent_memory(&context, &session, "local_fact", "test").unwrap();
        let section =
            crate::memory::load_selected_memory_section(&context, &session, "unrelated-query")
                .unwrap()
                .unwrap_or_default();
        assert!(!section.contains("prefers green tea"));
        assert!(!section.contains("inaccessible stale memory"));
        context.allow_write = false;
        assert!(update_activation(&context, &session, &runtime, &texts, "denied").is_err());
    }
}
