//! Installed local Cubes use durable SQLite snapshots, never ephemeral writes.
use crate::CliContext;
use poem_config::memos_cube_config::GeneralMemCubeConfig;
use poem_i18n::t;
use poem_memory::{
    memos::{NaiveTextMemory, TextualMemoryItem},
    memos_cube::{GeneralMemCube, TextualMemory, TextualMemoryBackend},
};
use serde_json::Value;
use std::sync::Arc;

struct LocalBackend {
    context: CliContext,
    config: GeneralMemCubeConfig,
}
impl LocalBackend {
    fn read(&self) -> Result<poem_db::memos_local_cubes::LocalCubeInstallation, String> {
        let session =
            crate::memory::current_memory_session_id(&self.context).map_err(|e| e.to_string())?;
        let access = crate::memory::memory_access_context(&self.context, &session);
        let path = crate::memory::persistent_memory_database_path(&self.context);
        let cube = self.config.settings.cube_id.clone();
        let installed = crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                store.local_memos_cube(&access, &cube).await
            },
            self.context.timeout,
        )
        .map_err(|e| e.to_string())?
        .ok_or_else(|| t("cli.memosLocalCube.unavailable"))?;
        if installed.config != self.config.to_value() {
            return Err(t("cli.memosLocalCube.configChanged"));
        }
        Ok(installed)
    }
    fn store(&self, snapshot: Value) -> Result<NaiveTextMemory, String> {
        let items: Vec<TextualMemoryItem> =
            serde_json::from_value(snapshot).map_err(|e| e.to_string())?;
        self.check_items(&items)?;
        let mut store = NaiveTextMemory::default();
        store.add(items)?;
        Ok(store)
    }
    fn check_items(&self, items: &[TextualMemoryItem]) -> Result<(), String> {
        for item in items {
            item.to_dict_checked()?;
            for (key, expected) in [
                ("user_id", &self.config.settings.user_id),
                ("mem_cube_id", &self.config.settings.cube_id),
            ] {
                if item
                    .metadata
                    .get(key)
                    .is_some_and(|v| !v.is_null() && v.as_str() != Some(expected.as_str()))
                {
                    return Err(t("cli.memosLocalCube.ownershipMismatch"));
                }
            }
        }
        Ok(())
    }
    fn authorize_write(&self) -> Result<(), String> {
        if !self.context.allow_write {
            return Err(t("cli.memosLocalCube.writesDisabled"));
        }
        crate::memory::validate_graph_scope_access(
            &self.context,
            &self.config.settings.user_id,
            &self.config.settings.cube_id,
            true,
        )
    }
    fn extract_conversation(
        &self,
        model: &crate::memos_llm_factory::ModelLlm,
        messages: &[Value],
        info: &serde_json::Map<String, Value>,
        session: &str,
        time: &str,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        self.authorize_write()?;
        self.read()?;
        let prompt = poem_memory::memos_reader::naive_extraction_prompt(messages, time);
        let response = model.generate_for_operation(
            "memory_extract",
            &serde_json::json!([{"role":"user","content":prompt}]),
            &Default::default(),
        )?;
        let poem_memory::memos_openai::Completion::Text(response) = response else {
            return Err(t("cli.memosLocalCube.requiresText"));
        };
        let mut items =
            poem_memory::memos_reader::parse_extraction(&response).map_err(|e| e.to_string())?;
        self.check_items(&items)?;
        for item in &mut items {
            if item
                .metadata
                .get("session_id")
                .is_some_and(|v| !v.is_null() && v.as_str() != Some(session))
            {
                return Err(t("cli.memosLocalCube.sessionMismatch"));
            }
            for (key, value) in info {
                item.metadata[key] = value.clone();
            }
            item.metadata["user_id"] = serde_json::json!(self.config.settings.user_id);
            item.metadata["mem_cube_id"] = serde_json::json!(self.config.settings.cube_id);
            item.metadata["session_id"] = serde_json::json!(session);
        }
        self.check_items(&items)?;
        self.read()?;
        Ok(items)
    }
    fn mutate(
        &self,
        change: impl Fn(&mut NaiveTextMemory) -> Result<(), String>,
    ) -> Result<(), String> {
        self.authorize_write()?;
        for _ in 0..8 {
            let installed = self.read()?;
            let mut store = self.store(installed.snapshot)?;
            change(&mut store)?;
            let snapshot = serde_json::to_value(store.get_all()).map_err(|e| e.to_string())?;
            let session = crate::memory::current_memory_session_id(&self.context)
                .map_err(|e| e.to_string())?;
            let access = crate::memory::memory_access_context(&self.context, &session);
            let path = crate::memory::persistent_memory_database_path(&self.context);
            let cube = self.config.settings.cube_id.clone();
            let changed = crate::memory::run_memory_async(
                async move {
                    let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                    store
                        .replace_local_memos_cube_snapshot(
                            &access,
                            &cube,
                            installed.version,
                            &snapshot,
                        )
                        .await
                },
                self.context.timeout,
            )
            .map_err(|e| e.to_string())?;
            if changed {
                return Ok(());
            }
        }
        Err(t("cli.memosLocalCube.changedRepeatedly"))
    }
}
impl TextualMemoryBackend for LocalBackend {
    fn initialize(&self) -> Result<(), String> {
        self.authorize_write()?;
        self.read().map(|_| ())
    }
    fn get_memory(
        &self,
        conversations: &[Vec<Value>],
        msg_type: &str,
        info: &serde_json::Map<String, Value>,
        max_workers: usize,
    ) -> Result<poem_memory::memos_cube::CubeExtraction, String> {
        self.authorize_write()?;
        self.read()?;
        let session =
            crate::memory::current_memory_session_id(&self.context).map_err(|e| e.to_string())?;
        if !matches!(msg_type, "conversation" | "chat")
            || !(1..=32).contains(&max_workers)
            || conversations.len() > 1000
        {
            return Err(t("cli.memosLocalCube.invalidExtractionInput"));
        }
        for (key, expected) in [
            ("user_id", self.config.settings.user_id.as_str()),
            ("mem_cube_id", self.config.settings.cube_id.as_str()),
            ("session_id", session.as_str()),
        ] {
            if info
                .get(key)
                .is_some_and(|v| !v.is_null() && v.as_str() != Some(expected))
            {
                return Err(t("cli.memosLocalCube.contextMismatch"));
            }
        }
        if serde_json::to_vec(conversations)
            .map_err(|e| e.to_string())?
            .len()
            > 16 * 1024 * 1024
            || conversations.iter().any(|messages| {
                messages.len() > 10000
                    || messages.iter().any(|message| {
                        !message.is_object()
                            || message["role"].as_str().is_none_or(str::is_empty)
                            || message.get("content").is_none()
                    })
            })
        {
            return Err(t("cli.memosLocalCube.invalidMessages"));
        }
        let mut report = poem_memory::memos_cube::CubeExtraction::default();
        if conversations.is_empty() {
            return Ok(report);
        }
        let config = self
            .config
            .text_mem
            .extractor_llm
            .clone()
            .ok_or_else(|| t("cli.memosLocalCube.extractorModelMissing"))?;
        let model = crate::memos_llm_factory::ModelLlm::from_context(&self.context, config)?;
        let time = chrono::Local::now()
            .naive_local()
            .format("%Y-%m-%dT%H:%M:%S%.6f")
            .to_string();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let results = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|scope| -> Result<(), String> {
            let mut workers = Vec::new();
            for _ in 0..max_workers.min(conversations.len()) {
                workers.push(scope.spawn(|| -> Result<(), String> {
                    loop {
                        let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(conversation) = conversations.get(index) else {
                            return Ok(());
                        };
                        let result = self.extract_conversation(
                            &model,
                            conversation,
                            info,
                            session.as_str(),
                            &time,
                        );
                        results
                            .lock()
                            .map_err(|_| t("cli.memosLocalCube.resultsUnavailable"))?
                            .push((index, result));
                    }
                }));
            }
            let mut failure = None;
            for worker in workers {
                match worker.join() {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        failure = Some(error);
                    }
                    Err(_) => {
                        failure = Some(t("cli.memosLocalCube.workerPanicked"));
                    }
                }
            }
            match failure {
                Some(error) => Err(error),
                None => Ok(()),
            }
        })?;
        let mut results = results
            .into_inner()
            .map_err(|_| t("cli.memosLocalCube.resultsUnavailable"))?;
        results.sort_by_key(|(index, _)| *index);
        for (index, result) in results {
            match result {
                Ok(items) => report.memories.extend(items),
                Err(error) => report
                    .failures
                    .push(serde_json::json!({"conversation_index":index,"error":error})),
            }
        }
        self.authorize_write()?;
        self.read()?;
        Ok(report)
    }
    fn get(&self, id: &str) -> Result<Option<TextualMemoryItem>, String> {
        poem_memory::memos::validate_item_id(id)?;
        Ok(self.get_all()?.into_iter().find(|item| item.id == id))
    }
    fn add(&self, items: Vec<TextualMemoryItem>) -> Result<(), String> {
        self.check_items(&items)?;
        self.mutate(|store| store.add(items.clone()))
    }
    fn update(&self, id: &str, item: TextualMemoryItem) -> Result<(), String> {
        poem_memory::memos::validate_item_id(id)?;
        self.check_items(std::slice::from_ref(&item))?;
        self.mutate(|store| store.update(id, item.clone()))
    }
    fn delete(&self, ids: &[String]) -> Result<(), String> {
        if ids.len() > 10000 {
            return Err(t("cli.memosLocalCube.tooManyDeleteIds"));
        }
        for id in ids {
            poem_memory::memos::validate_item_id(id)?;
        }
        self.mutate(|store| {
            store.delete(ids);
            Ok(())
        })
    }
    fn get_all(&self) -> Result<Vec<TextualMemoryItem>, String> {
        Ok(self.store(self.read()?.snapshot)?.get_all())
    }
    fn search(&self, query: &str, top_k: usize) -> Result<Vec<TextualMemoryItem>, String> {
        if top_k > 10000 {
            return Err(t("cli.memosLocalCube.searchLimitExceeded"));
        }
        Ok(self.store(self.read()?.snapshot)?.search(query, top_k))
    }
    fn search_context(
        &self,
        query: &str,
        top_k: usize,
        mode: &str,
        search: &poem_memory::memos_cube::SearchContext,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        search.validate()?;
        // Upstream NaiveTextMemory.search accepts but does not consume kwargs.
        self.search_mode(query, top_k, mode)
    }
    fn export_snapshot(&self) -> Result<Value, String> {
        serde_json::to_value(self.get_all()?).map_err(|e| e.to_string())
    }
    fn import_snapshot(&self, snapshot: Value) -> Result<(), String> {
        let items: Vec<TextualMemoryItem> =
            serde_json::from_value(snapshot).map_err(|e| e.to_string())?;
        self.add(items)
    }
}
pub fn from_config(
    context: &CliContext,
    config: GeneralMemCubeConfig,
) -> Result<GeneralMemCube, String> {
    let session = crate::memory::current_memory_session_id(context).map_err(|e| e.to_string())?;
    let principal = crate::memory::memory_access_context(context, &session)
        .user_id
        .ok_or_else(|| t("cli.memosLocalCube.principalMissing"))?;
    let owner = config.settings.user_id.clone();
    let id = config.settings.cube_id.clone();
    crate::memory::validate_graph_scope_access(context, &owner, &id, false)?;
    let mut cube = GeneralMemCube::from_config_with_factories(
        config.clone(),
        |slot| match slot.backend.as_str() {
            "uninitialized" => Ok(None),
            "naive_text" => Ok(Some(TextualMemory::Bound(Arc::new(LocalBackend {
                context: context.clone(),
                config: config.clone(),
            })))),
            _ => Err(t("cli.memosLocalCube.nonLocalSlot")),
        },
        |slot| crate::memos_cube_runtime::activation_from_config(context, slot),
    )?;
    crate::memos_cube_runtime::hydrate_activation(context, &mut cube)?;
    let execution = context.clone();
    let root = context.workspace_root.clone();
    Ok(cube
        .with_access_validator(Arc::new(move |user, write| {
            if user != principal {
                return Err(t("cli.memosLocalCube.callerMismatch"));
            }
            crate::memory::validate_graph_scope_access(&execution, &owner, &id, write)
        }))
        .with_snapshot_read_validator(Arc::new(move |path| {
            let path = if path.is_absolute() {
                path.to_path_buf()
            } else {
                root.join(path)
            };
            let guard =
                poem_permission::PathGuard::new([root.clone()]).map_err(|e| e.to_string())?;
            Ok(guard
                .guard_resolve(&path)
                .map_err(|e| e.to_string())?
                .normalized)
        })))
}
