//! Production simple-chat reader over guarded model APIs and canonical SQLite.
use crate::{CliContext, memory};
use poem_i18n::{t, t_with_params};
use poem_memory::{
    memos::TextualMemoryItem,
    memos_mem_read::{MemReadServices, ReadPersistencePlan, ReaderSettings},
    memos_scheduler::ScheduleMessageItem,
};
pub fn analyze_image(
    context: &CliContext,
    config: &poem_config::memos_llm::LlmConfigFactory,
    message: &serde_json::Value,
    contexts: &[String],
    language: Option<&str>,
) -> Result<serde_json::Value, String> {
    let source = poem_memory::memos_image_reader::source(message)?;
    let url = source["url"]
        .as_str()
        .ok_or_else(|| t("cli.memosReader.imageUrlMissing"))?;
    let guard = crate::runtime::model_api_network_guard(context);
    if url.starts_with("http://") || url.starts_with("https://") {
        guard.check_url(url).map_err(|e| e.to_string())?;
    } else if url.starts_with("data:image/") {
        poem_memory::memos_image_reader::validate_data_url(url)?;
    } else {
        return Err(t("cli.memosReader.imageAnalyzerNeedsUrl"));
    }
    let messages = poem_memory::memos_image_reader::messages(message, contexts, language)?;
    let completion = crate::memos_llm_factory::ModelLlm::from_context(context, config.clone())?
        .generate_for_operation("memory_extract", &messages, &Default::default())?;
    match completion {
        poem_memory::memos_openai::Completion::Text(response) => {
            poem_memory::memos_image_reader::parse_analysis(&response)
        }
        poem_memory::memos_openai::Completion::ToolCalls(_) => {
            Err(t("cli.memosReader.imageAnalyzerToolCalls"))
        }
    }
}
pub(crate) fn read_file_payload(
    context: &CliContext,
    payload: poem_memory::memos_file_content::FilePayload,
) -> Result<String, String> {
    use poem_memory::memos_file_content::FilePayload;
    match payload {
        FilePayload::Text(text) => Ok(text),
        FilePayload::Local(path) => {
            let path = if path.starts_with("file://") {
                reqwest::Url::parse(&path)
                    .map_err(|_| t("cli.memosReader.invalidLocalFileUrl"))?
                    .to_file_path()
                    .map_err(|_| t("cli.memosReader.invalidLocalFilePath"))?
            } else {
                std::path::PathBuf::from(path)
            };
            let bytes = crate::runtime::read_memos_document(context, &path)?;
            poem_memory::memos_file_content::text_from_bytes(bytes)
        }
        FilePayload::Remote(url) => {
            let parsed =
                reqwest::Url::parse(&url).map_err(|_| t("cli.memosReader.invalidFileUrl"))?;
            if !matches!(parsed.scheme(), "http" | "https")
                || !parsed.username().is_empty()
                || parsed.password().is_some()
            {
                return Err(t("cli.memosReader.unsupportedFileUrl"));
            }
            let guard = crate::runtime::model_api_network_guard(context);
            guard.check_url(&url).map_err(|e| e.to_string())?;
            let mut builder = reqwest::blocking::Client::builder()
                .timeout(context.timeout)
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy();
            if let Some(proxy) = guard.proxy_for(&url) {
                builder = builder.proxy(
                    reqwest::Proxy::all(proxy)
                        .map_err(|_| t("cli.memosReader.invalidFileDownloadProxy"))?,
                );
            }
            let response = builder
                .build()
                .map_err(|_| t("cli.memosReader.fileDownloadClientFailed"))?
                .get(&url)
                .send()
                .map_err(|_| t("cli.memosReader.fileDownloadFailed"))?;
            if !response.status().is_success() {
                return Err(t_with_params(
                    "cli.memosReader.fileDownloadHttp",
                    &[("status", &response.status().as_u16().to_string())],
                ));
            }
            let mime = response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if mime.starts_with("image/")
                || mime.starts_with("audio/")
                || mime.starts_with("video/")
            {
                return Err(t("cli.memosReader.downloadedFileNeedsParser"));
            }
            const LIMIT: u64 = 10 * 1024 * 1024;
            if response
                .content_length()
                .is_some_and(|length| length > LIMIT)
            {
                return Err(t("cli.memosReader.fileDownloadTooLarge"));
            }
            use std::io::Read;
            let mut bytes = Vec::new();
            response
                .take(LIMIT + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| t("cli.memosReader.fileDownloadBodyFailed"))?;
            if bytes.len() as u64 > LIMIT {
                return Err(t("cli.memosReader.fileDownloadTooLarge"));
            }
            poem_memory::memos_file_content::text_from_bytes(bytes)
        }
    }
}
/// Shared guarded file fast-mode executor. Produces a complete batch before any
/// storage mutation; caller must commit with canonical authorization checks.
pub fn extract_file_fast(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    message: &serde_json::Value,
    user_context: Option<&poem_memory::memos_scheduler::UserContext>,
) -> Result<Vec<TextualMemoryItem>, String> {
    if !context.allow_write {
        return Err(t("cli.memosReaderRuntime.fileReaderWritesDisabled"));
    }
    if memory::memory_mode(context).map_err(|e| e.to_string())? != "memos" {
        return Err(t("cli.memosReaderRuntime.fileReaderRequiresMemos"));
    }
    if message.get("image_url").is_some() {
        let source = poem_memory::memos_image_reader::source(message)?;
        let url = source["url"]
            .as_str()
            .ok_or_else(|| t("cli.memosReaderRuntime.imageUrlMissing"))?;
        if url.starts_with("data:image/") {
            poem_memory::memos_image_reader::validate_data_url(url)?;
        } else if url.starts_with("http://") || url.starts_with("https://") {
            crate::runtime::model_api_network_guard(context)
                .check_url(url)
                .map_err(|e| e.to_string())?;
        } else {
            return Err(t("cli.memosReader.imageImportNeedsUrl"));
        }
    }
    let access = memory::memory_access_context(context, session);
    let cube = access.workspace_id.clone();
    let path = memory::persistent_memory_database_path(context);
    let check = access.clone();
    let check_cube = cube.clone();
    memory::run_memory_async(
        async move {
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            if !store.memos_cube_access(&check, &check_cube).await? {
                return Err(poem_db::DatabaseError::InvalidInput(t(
                    "cli.memosReader.fileCubeAccessDenied",
                )));
            }
            Ok(())
        },
        context.timeout,
    )
    .map_err(|e| e.to_string())?;
    let binding = crate::memos_reader_factory::bind(context)?;
    let client = crate::memos_reader_factory::embedding_client(&binding)?;
    let primary_version = if client.is_local() {
        String::new()
    } else {
        let config = memory::embedding_config(&binding.context)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| t("cli.memosReader.fileEmbeddingConfigMissing"))?;
        memory::embedding_client(&binding.context, &config)
            .map_err(|e| e.to_string())?
            .1
    };
    let identity = std::cell::RefCell::new(None);
    let embed = |texts: &[String]| {
        let batch = client.embed(texts)?;
        let version = if batch.used_backup && !batch.version.is_empty() {
            batch.version.clone()
        } else if batch.used_backup {
            return Err(t("cli.memosReader.backupEmbeddingIdentityMissing"));
        } else if client.is_local() {
            batch.version.clone()
        } else {
            primary_version.clone()
        };
        *identity.borrow_mut() = Some((batch.model, version));
        Ok(batch.vectors)
    };
    let info = serde_json::json!({"user_id":access.user_id,"session_id":session.as_str()});
    let mut items = if message.get("image_url").is_some() {
        vec![poem_memory::memos_image_reader::parse_fast(
            message, &info, true, &embed,
        )?]
    } else {
        let chunker = crate::memos_reader_factory::configured_file_chunker(&binding)?;
        poem_memory::memos_file_fast::parse_fast_with_chunker(
            message,
            &info,
            user_context,
            &|text| chunker.chunk(text),
            &embed,
        )?
    };
    let (model, version) = identity
        .into_inner()
        .ok_or_else(|| t("cli.memosReader.fileEmbeddingIdentityMissing"))?;
    for item in &mut items {
        item.metadata["mem_cube_id"] = serde_json::json!(cube);
        item.metadata["embedding_identity"] = serde_json::json!({"model":model,"version":version});
    }
    Ok(items)
}
/// Extract, then atomically insert every file chunk and its durable fine-read
/// followup. No caller-supplied embedding identity crosses this boundary.
pub fn ingest_file_fast(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    message: &serde_json::Value,
    user_context: Option<&poem_memory::memos_scheduler::UserContext>,
) -> Result<Vec<String>, String> {
    let items = extract_file_fast(context, session, message, user_context)?;
    let access = memory::memory_access_context(context, session);
    let cube = access.workspace_id.clone();
    let mut entries = Vec::new();
    for item in items {
        let model = item.metadata["embedding_identity"]["model"]
            .as_str()
            .ok_or_else(|| t("cli.memosReader.fileEmbeddingModelMissing"))?
            .to_owned();
        let version = item.metadata["embedding_identity"]["version"]
            .as_str()
            .ok_or_else(|| t("cli.memosReader.fileEmbeddingVersionMissing"))?
            .to_owned();
        let vector: Vec<f64> = serde_json::from_value(item.metadata["embedding"].clone())
            .map_err(|_| t("cli.memosReader.fileVectorMissing"))?;
        let dimension = u32::try_from(vector.len())
            .map_err(|_| t("cli.memosReader.fileVectorDimensionOverflow"))?;
        let mut entry = poem_db::MemoryEntry::new(
            session.clone(),
            poem_db::MemoryScope::Project,
            format!("file:{}", item.id),
            item.memory,
        )
        .with_ownership(
            cube.clone(),
            access.user_id.clone(),
            access.agent_id.clone(),
        )
        .with_source(if message.get("image_url").is_some() {
            "image_fast"
        } else {
            "file_fast"
        })
        .with_embedding(&model, &version, dimension, false);
        entry.id = item.id;
        entry.metadata = item.metadata;
        entry.metadata["version"] = serde_json::json!(1);
        entry.metadata["history"] = serde_json::json!([]);
        entry.metadata["embedding_model"] = serde_json::json!(model);
        entry.metadata["embedding_version"] = serde_json::json!(version);
        entry
            .metadata
            .as_object_mut()
            .ok_or_else(|| t("cli.memosReader.fileMetadataMissing"))?
            .remove("embedding_identity");
        entries.push(entry);
    }
    let ids = entries
        .iter()
        .map(|entry| entry.id.clone())
        .collect::<Vec<_>>();
    let task:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":access.user_id,"mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","content":serde_json::to_string(&ids).map_err(|e|e.to_string())?,"info":{"input_type":"doc","trigger_source":"File"},"user_context":user_context})).map_err(|e|e.to_string())?;
    task.validate()?;
    let tasks = vec![serde_json::to_value(&task).map_err(|e| e.to_string())?];
    let log = poem_db::sqlite_async::MutationLogContext {
        task_id: task.task_id.clone(),
        trigger_source: "File".into(),
    };
    let path = memory::persistent_memory_database_path(context);
    let workspace = context.workspace_root.clone();
    let session = session.clone();
    memory::run_memory_async(
        async move {
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            store.ensure_session(&session, &workspace).await?;
            store
                .mutate_memory_batch_with_graph_context(
                    &access,
                    &entries,
                    &[],
                    None,
                    Some(&cube),
                    &tasks,
                    &[],
                    true,
                    Some(&log),
                )
                .await
        },
        context.timeout,
    )
    .map_err(|e| e.to_string())?;
    Ok(ids)
}
pub struct CanonicalReaderServices {
    context: CliContext,
    #[cfg(test)]
    audio_profiles: Option<Vec<serde_json::Value>>,
    snapshots: std::sync::Mutex<std::collections::HashMap<(String, String), poem_db::MemoryEntry>>,
    identities: std::sync::Mutex<std::collections::HashMap<(String, String), TrustedEmbedding>>,
    publications: std::sync::Mutex<
        std::collections::HashMap<String, crate::memos_multimodal_pipeline::PublicationBatch>,
    >,
}
struct TrustedEmbedding {
    model: String,
    version: String,
    memory: String,
    vector: serde_json::Value,
    sources: serde_json::Value,
    summary_ids: serde_json::Value,
    metadata: serde_json::Value,
}
impl CanonicalReaderServices {
    fn record_output_identities(
        &self,
        task: &ScheduleMessageItem,
        items: impl Iterator<Item = TextualMemoryItem>,
    ) -> Result<(), String> {
        let mut prepared = Vec::new();
        for item in items {
            let vector = &item.metadata["embedding"];
            let identity = &item.metadata["embedding_identity"];
            let (model, version) = if vector.is_null() {
                (String::new(), String::new())
            } else {
                let values: Vec<f64> = serde_json::from_value(vector.clone())
                    .map_err(|_| t("cli.memosReader.readerVectorInvalid"))?;
                if values.is_empty() || values.iter().any(|v| !v.is_finite()) {
                    return Err(t("cli.memosReader.readerVectorInvalid"));
                }
                let model = identity["model"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| t("cli.memosReader.readerIdentityModelMissing"))?;
                let version = identity["version"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| t("cli.memosReader.readerIdentityVersionMissing"))?;
                (model.to_owned(), version.to_owned())
            };
            prepared.push((
                (task.item_id.clone(), item.id.clone()),
                TrustedEmbedding {
                    model,
                    version,
                    memory: item.memory.clone(),
                    vector: vector.clone(),
                    sources: item.metadata["sources"].clone(),
                    summary_ids: item.metadata["summary_ids"].clone(),
                    metadata: item.metadata.clone(),
                },
            ));
        }
        self.identities
            .lock()
            .map_err(|_| t("cli.memosReader.readerIdentityLockPoisoned"))?
            .extend(prepared);
        Ok(())
    }
    pub fn new(context: CliContext) -> Self {
        Self {
            context,
            #[cfg(test)]
            audio_profiles: None,
            snapshots: Default::default(),
            identities: Default::default(),
            publications: Default::default(),
        }
    }
    fn transcribe_audio(
        &self,
        session: &poem_protocol::SessionId,
        source: &serde_json::Value,
    ) -> Result<String, String> {
        #[cfg(test)]
        if let Some(profiles) = &self.audio_profiles {
            return crate::multimodal::transcribe_memory_audio_with_profiles(
                &self.context,
                session,
                source,
                profiles,
            );
        }
        crate::multimodal::transcribe_memory_audio(&self.context, session, source)
    }
    fn session(&self, task: &ScheduleMessageItem) -> Result<poem_protocol::SessionId, String> {
        if !self.context.allow_write {
            return Err(t("cli.memosReader.writesDisabled"));
        }
        if memory::memory_mode(&self.context).map_err(|error| error.to_string())? != "memos" {
            return Err(t("cli.memosReader.requiresMemosMode"));
        }
        task.validate()?;
        if !matches!(task.label.as_str(), "mem_read" | "mem_organize") {
            return Err(t("cli.memosReader.taskLabelMismatch"));
        }
        let session = poem_protocol::SessionId::new(task.session_id.clone())
            .map_err(|error| error.to_string())?;
        let access = memory::memory_access_context(&self.context, &session);
        if access.user_id.as_deref() != Some(task.user_id.as_str())
            || access.workspace_id != task.mem_cube_id
        {
            return Err(t("cli.memosReader.taskOwnershipMismatch"));
        }
        Ok(session)
    }
    fn load(
        &self,
        task: &ScheduleMessageItem,
        id: &str,
    ) -> Result<Option<poem_db::MemoryEntry>, String> {
        let session = self.session(task)?;
        let access = memory::memory_access_context(&self.context, &session);
        let cube = task.mem_cube_id.clone();
        let id = id.to_string();
        let path = memory::persistent_memory_database_path(&self.context);
        memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                if !store.memos_cube_access(&access, &cube).await? {
                    return Err(poem_db::DatabaseError::InvalidInput(t(
                        "cli.memosReader.cubeAccessDenied",
                    )));
                }
                let entry = store.vector_job_memory(&access, &id).await?;
                if let Some(entry) = &entry {
                    if entry.metadata["mem_cube_id"].as_str() != Some(&cube) {
                        return Err(poem_db::DatabaseError::InvalidInput(t(
                            "cli.memosReader.sourceCubeMismatch",
                        )));
                    }
                }
                Ok(entry
                    .filter(|entry| entry.deleted_at.is_none() && entry.is_authorized_for(&access)))
            },
            self.context.timeout,
        )
        .map_err(|error| error.to_string())
    }
}
impl poem_memory::memos_mem_organize::MemOrganizeServices for CanonicalReaderServices {
    fn existing(&self, task: &ScheduleMessageItem, id: &str) -> Result<bool, String> {
        Ok(self.load(task, id)?.is_some())
    }
    fn remove_and_refresh(&self, task: &ScheduleMessageItem) -> Result<serde_json::Value, String> {
        let session = self.session(task)?;
        if task.label != "mem_organize" {
            return Err(t("cli.memosReader.organizerLabelMismatch"));
        }
        let access = memory::memory_access_context(&self.context, &session);
        let path = memory::persistent_memory_database_path(&self.context);
        let user = task.user_id.clone();
        let cube = task.mem_cube_id.clone();
        let limits = poem_db::memos_retention::default_limits();
        memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                let result = store
                    .remove_and_refresh_memories(&access, &user, &cube, &limits)
                    .await?;
                serde_json::to_value(result)
                    .map_err(|error| poem_db::DatabaseError::InvalidInput(error.to_string()))
            },
            self.context.timeout,
        )
        .map_err(|error| error.to_string())
    }
}
impl MemReadServices for CanonicalReaderServices {
    fn get(
        &self,
        task: &ScheduleMessageItem,
        id: &str,
    ) -> Result<Option<TextualMemoryItem>, String> {
        let Some(entry) = self.load(task, id)? else {
            return Ok(None);
        };
        let mut item = TextualMemoryItem::new(&entry.value);
        item.id = entry.id.clone();
        item.metadata = entry.metadata.clone();
        item.metadata["user_id"] = serde_json::json!(entry.owner_user_id);
        item.metadata["session_id"] = serde_json::json!(entry.thread_id.as_str());
        item.metadata["mem_cube_id"] = serde_json::json!(task.mem_cube_id);
        self.snapshots
            .lock()
            .map_err(|_| t("cli.memosReader.snapshotLockPoisoned"))?
            .insert((task.item_id.clone(), id.into()), entry);
        Ok(Some(item))
    }
    fn settings(&self, task: &ScheduleMessageItem) -> Result<ReaderSettings, String> {
        self.session(task)?;
        // File documents honor chunker raw-file storage; version switching remains unbound.
        // Reorganization requires the complete reorganizer backend before enabling.
        let binding = crate::memos_reader_factory::bind(&self.context)?;
        Ok(ReaderSettings {
            save_rawfile: binding
                .config
                .as_ref()
                .is_some_and(|reader| reader.chunker.common.save_rawfile),
            version_switch: false,
            reorganize: false,
        })
    }
    fn fine_transfer(
        &self,
        task: &ScheduleMessageItem,
        original: &[TextualMemoryItem],
    ) -> Result<Vec<Vec<TextualMemoryItem>>, String> {
        let session = self.session(task)?;
        let binding = crate::memos_reader_factory::bind(&self.context)?;
        let client = crate::memos_reader_factory::embedding_client(&binding)?;
        let primary_version = if client.is_local() {
            String::new()
        } else {
            let config = memory::embedding_config(&binding.context)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| t("cli.memosReader.embeddingConfigMissing"))?;
            memory::embedding_client(&binding.context, &config)
                .map_err(|e| e.to_string())?
                .1
        };
        let tags = task.info.as_ref().and_then(|info| info.get("custom_tags"));
        let tags: Vec<String> = match tags {
            None | Some(serde_json::Value::Null) => Vec::new(),
            Some(value) => serde_json::from_value(value.clone())
                .map_err(|_| t("cli.memosReader.customTagsNotList"))?,
        };
        let input_type = task.info.as_ref().and_then(|info| info.get("input_type"));
        if input_type.is_some_and(|value| !matches!(value.as_str(), Some("chat" | "doc"))) {
            return Err(t("cli.memosReader.inputTypeInvalid"));
        }
        let reference = task
            .info
            .as_ref()
            .and_then(|info| info.get("reference_context"));
        if reference.is_some_and(|value| !value.is_string()) {
            return Err(t("cli.memosReader.referenceContextNotText"));
        }
        let embed = |text: &str| {
            let batch = client
                .embed(&[text.into()])
                .map_err(|reason| poem_memory::SideQueryError::RequestFailed { reason })?;
            let vector = batch.vectors.into_iter().next().ok_or_else(|| {
                poem_memory::SideQueryError::ParseFailed {
                    reason: t("cli.memosReader.embeddingResponseEmpty"),
                }
            })?;
            let version = if batch.used_backup && !batch.version.is_empty() {
                batch.version.clone()
            } else if batch.used_backup {
                return Err(poem_memory::SideQueryError::RequestFailed {
                    reason: t("cli.memosReader.backupEmbeddingIdentityMissing"),
                });
            } else if client.is_local() {
                batch.version.clone()
            } else {
                primary_version.clone()
            };
            Ok((
                vector,
                Some(serde_json::json!({"model":batch.model,"version":version})),
            ))
        };
        let units = poem_memory::memos_source_units::processing_units(original);
        if binding
            .config
            .as_ref()
            .is_some_and(|reader| reader.backend == "multimodal_struct")
        {
            let mut execution = self.context.clone();
            execution.runtime_config.project.legacy_extra.insert(
                "memoryCubeScope".into(),
                serde_json::json!({"user_id":task.user_id,"mem_cube_id":task.mem_cube_id}),
            );
            let binding = crate::memos_reader_factory::bind(&execution)?;
            let mut info = original
                .first()
                .and_then(|item| item.metadata["info"].as_object())
                .cloned()
                .unwrap_or_default();
            info.insert("user_id".into(), serde_json::json!(task.user_id));
            info.insert("session_id".into(), serde_json::json!(session.as_str()));
            info.insert("mem_cube_id".into(), serde_json::json!(task.mem_cube_id));
            info.insert("custom_tags".into(), serde_json::json!(tags));
            let (items, publications) =
                crate::memos_multimodal_pipeline::fine_staged_with_embedding(
                    &binding,
                    &session,
                    original,
                    &serde_json::Value::Object(info),
                    task.user_context.as_ref(),
                    &Default::default(),
                    &embed,
                )?;
            self.record_output_identities(task, items.iter().cloned())?;
            self.publications
                .lock()
                .map_err(|_| t("cli.memosReader.publicationLockPoisoned"))?
                .entry(task.item_id.clone())
                .or_default()
                .absorb(publications);
            return Ok(vec![items]);
        }
        let expanded = units.iter().map(|(_, raw)| raw.clone()).collect::<Vec<_>>();
        let documents =
            poem_memory::memos_file_content::reader_documents_with(&expanded, &|payload| {
                read_file_payload(&self.context, payload)
            })?;
        let unit_groups:Vec<Vec<TextualMemoryItem>>=expanded.iter().enumerate().map(|(index,raw)|{
            let Some(text)=&documents[index]else{return Ok(Vec::new());};
            if raw.metadata["sources"][0]["type"]=="input_audio"{
                let transcript=self.transcribe_audio(&session,&raw.metadata["sources"][0])?;
                let mut transcribed=raw.clone();transcribed.memory=transcript.clone();transcribed.metadata["audio_transcript"]=serde_json::json!(transcript);transcribed.metadata["sources"][0]["transcript"]=serde_json::json!(transcript);
                return crate::memos_reader_factory::transfer_chat_with_embedding(&binding,&session,&transcribed,&tags,task.user_context.as_ref(),&embed);
            }
            if matches!(raw.metadata["sources"][0]["type"].as_str(),Some("image"|"image_url")){
                let reader=binding.config.as_ref().ok_or_else(|| t("cli.memosReader.imageExtractionNeedsVision"))?;
                let message=poem_memory::memos_multimodal_dispatch::rebuild(&raw.metadata["sources"][0])?;
                let contexts=reference.and_then(|value|value.as_str()).map(|text|vec![text.to_owned()]).unwrap_or_default();
                let analysis=analyze_image(&self.context,reader.vision_model(),&message,&contexts,None)?;
                struct Analysis(String);
                impl poem_memory::SideQueryProvider for Analysis{fn query(&self,_:&str,_:&str)->Result<String,poem_memory::SideQueryError>{Ok(self.0.clone())}}
                return poem_memory::memos_simple_transfer::transfer_chat_with_embedding(raw,&tags,task.user_context.as_ref(),false,&Analysis(analysis.to_string()),&embed).map_err(|error|error.to_string());
            }
            let document=input_type.and_then(|value|value.as_str())==Some("doc")||raw.metadata["sources"].as_array().is_some_and(|sources|sources.iter().any(|source|matches!(source["type"].as_str(),Some("doc"|"file"))));
            if document{
                let provider=crate::memos_reader_factory::document_provider(&binding,&session)?;
                let headers=poem_memory::memos_markdown_context::extract_headers(text);
                let filename=raw.metadata["sources"][0]["file_info"]["filename"].as_str().unwrap_or("");
                let document_context=poem_memory::memos_markdown_context::document_context(&headers,filename);
                let reference_context=[reference.and_then(|value|value.as_str()).unwrap_or(""),document_context.as_deref().unwrap_or("")].into_iter().filter(|value|!value.is_empty()).collect::<Vec<_>>().join("\n");
                let processed=if !poem_memory::memos_markdown_images::extract(text).is_empty(){
                    let reader=binding.config.as_ref().ok_or_else(|| t("cli.memosReader.markdownImageNeedsVision"))?;
                    let result=poem_memory::memos_markdown_images::process(text,&|request|{
                        let contexts=vec![request.headings.join(" > "),reference_context.clone()];
                        let response=analyze_image(&self.context,reader.vision_model(),&serde_json::json!({"image_url":{"url":request.url,"detail":"auto"}}),&contexts,None)?;
                        Ok(response["memory list"].as_array().ok_or_else(|| t("cli.memosReader.imageMemoryListMissing"))?.iter().map(|item|item["value"].as_str().unwrap_or("").to_owned()).collect())
                    });
                    if !result.failures.is_empty(){return Err(t_with_params("cli.memosReader.markdownImageFailed",&[("count",&result.failures.len().to_string()),("reason",&result.failures[0].reason)]));}
                    result.text
                }else{text.clone()};
                let chunks=crate::memos_reader_factory::document_chunks(&binding,&processed)?;
                let mut outputs=Vec::new();
                let total=chunks.len();for (index,text) in chunks.into_iter().enumerate(){let mut chunk=raw.clone();chunk.memory=text;let summaries=poem_memory::memos_simple_transfer::transfer_document_chunk(&chunk,&reference_context,&tags,task.user_context.as_ref(),provider.as_ref(),&embed).map_err(|error|error.to_string())?;let raw_file=if raw.metadata["sources"][0]["type"]=="file"&&binding.config.as_ref().is_some_and(|reader|reader.chunker.common.save_rawfile){Some(poem_memory::memos_simple_transfer::raw_file_chunk(&chunk,&summaries,index,total,&embed).map_err(|error|error.to_string())?)}else{None};outputs.extend(summaries);outputs.extend(raw_file);}
                Ok(outputs)
            }else{crate::memos_reader_factory::transfer_chat_with_embedding(&binding,&session,raw,&tags,task.user_context.as_ref(),&embed)}
        }).collect::<Result<_,_>>()?;
        let mut groups = vec![Vec::new(); original.len()];
        for ((parent, _), items) in units.into_iter().zip(unit_groups) {
            groups[parent].extend(items);
        }
        self.record_output_identities(task, groups.iter().flatten().cloned())?;
        Ok(groups)
    }
    fn commit(&self, task: &ScheduleMessageItem, plan: &ReadPersistencePlan) -> Result<(), String> {
        let publications = self
            .publications
            .lock()
            .map_err(|_| t("cli.memosReader.publicationLockPoisoned"))?
            .remove(&task.item_id);
        let session = self.session(task)?;
        if plan.task != *task {
            return Err(t("cli.memosReader.planTaskChanged"));
        }
        let mut snapshots = self
            .snapshots
            .lock()
            .map_err(|_| t("cli.memosReader.snapshotLockPoisoned"))?
            .iter()
            .filter(|((id, _), _)| id == &task.item_id)
            .map(|(_, entry)| entry.clone())
            .collect::<Vec<_>>();
        for id in plan.delete_ids.iter().chain(&plan.archive_ids) {
            if snapshots.iter().any(|entry| entry.id == *id) {
                continue;
            }
            let entry = self
                .load(task, id)?
                .ok_or_else(|| t("cli.memosReader.mutationTargetMissing"))?;
            if plan.delete_ids.contains(id)
                && !plan.source_versions.iter().any(|(source, _)| source == id)
                && entry.metadata["memory_type"].as_str() != Some("WorkingMemory")
            {
                return Err(t("cli.memosReader.cleanupTargetNotWorkingMemory"));
            }
            snapshots.push(entry);
        }
        let identities = {
            let trusted = self
                .identities
                .lock()
                .map_err(|_| t("cli.memosReader.readerIdentityLockPoisoned"))?;
            let mut identities = std::collections::HashMap::new();
            for item in plan.enhanced.iter().chain(&plan.raw_files) {
                let identity = trusted
                    .get(&(task.item_id.clone(), item.id.clone()))
                    .ok_or_else(|| t("cli.memosReader.outputNoTrustedIdentity"))?;
                if item.memory != identity.memory || item.metadata["embedding"] != identity.vector {
                    return Err(t("cli.memosReader.contentOrVectorChanged"));
                }
                if item.metadata["sources"] != identity.sources
                    || item.metadata["summary_ids"] != identity.summary_ids
                {
                    return Err(t("cli.memosReader.sourcesOrSummaryChanged"));
                }
                let mut expected = identity.metadata.clone();
                let mut actual = item.metadata.clone();
                // prepare_read_plan recomputes raw-file adjacency inside this
                // batch. All other metadata, including type/URL/owner, is fixed.
                if expected["memory_type"] == "RawFileMemory"
                    && actual["memory_type"] == "RawFileMemory"
                {
                    for metadata in [&mut expected, &mut actual] {
                        if let Some(fields) = metadata.as_object_mut() {
                            fields.remove("following_id");
                            fields.remove("preceding_id");
                        }
                    }
                }
                if actual != expected {
                    return Err(t("cli.memosReader.metadataChanged"));
                }
                if !identity.vector.is_null() {
                    identities.insert(
                        item.id.clone(),
                        (identity.model.clone(), identity.version.clone()),
                    );
                }
            }
            identities
        };
        crate::memos_reader_storage::commit_read_plan_with_publications(
            &crate::memos_reader_factory::bind(&self.context)?.context,
            &session,
            plan,
            &snapshots,
            &identities,
            publications,
        )
        .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn production_organizer_dispatches_refresh_and_completes_durable_task() {
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        let session = poem_protocol::SessionId::new("organize-runtime").unwrap();
        let cube = memory::memory_workspace_id(dir.path());
        let original = memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "original",
            "Long term fact",
            "test",
            None,
            serde_json::json!({"version":1,"mem_cube_id":cube,"memory_type":"LongTermMemory"}),
        )
        .unwrap();
        let task:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_organize","content":serde_json::to_string(&vec![original.id.clone(),"missing".into()]).unwrap()})).unwrap();
        let queue = crate::memos_scheduler_runtime::DurableSchedulerQueue::new(
            context.clone(),
            session.clone(),
        );
        queue.enqueue(&task).unwrap();
        let outcomes = crate::memos_scheduler_runtime::dispatch_durable_record_tasks(
            &context, &session, 30, 10,
        )
        .unwrap();
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].error.is_none(), "{:?}", outcomes[0].error);
        let path = memory::persistent_memory_database_path(&context);
        let access = memory::memory_access_context(&context, &session);
        memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                assert_eq!(
                    store
                        .task_status(
                            &access,
                            "root",
                            &task.item_id,
                            chrono::Utc::now().timestamp()
                        )
                        .await?
                        .unwrap()["status"],
                    "completed"
                );
                let rows = store
                    .claim_scheduler_tasks_for_labels(
                        &access,
                        "root",
                        &cube,
                        "verify",
                        chrono::Utc::now().timestamp(),
                        30,
                        10,
                        Some(&["mem_organize".into()]),
                    )
                    .await?;
                assert!(rows.is_empty());
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
        assert_eq!(
            memory::list_persistent_memories(&context, &session).unwrap()[0].id,
            original.id
        );
    }
    #[test]
    fn production_reader_failure_preserves_source_and_durable_error() {
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        let session = poem_protocol::SessionId::new("reader-runtime").unwrap();
        let cube = memory::memory_workspace_id(dir.path());
        let original = memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "raw",
            "The user likes tea",
            "test",
            None,
            serde_json::json!({"version":1,"mem_cube_id":cube}),
        )
        .unwrap();
        let task:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","content":serde_json::to_string(&vec![original.id.clone()]).unwrap()})).unwrap();
        let services = CanonicalReaderServices::new(context.clone());
        assert_eq!(
            services.get(&task, &original.id).unwrap().unwrap().memory,
            original.value
        );
        let mut foreign = task.clone();
        foreign.user_id = "foreign".into();
        assert!(
            services
                .get(&foreign, &original.id)
                .unwrap_err()
                .contains("ownership mismatch")
        );
        let queue = crate::memos_scheduler_runtime::DurableSchedulerQueue::new(
            context.clone(),
            session.clone(),
        );
        queue.enqueue(&task).unwrap();
        let outcomes = crate::memos_scheduler_runtime::dispatch_durable_record_tasks(
            &context, &session, 30, 10,
        )
        .unwrap();
        assert_eq!(outcomes.len(), 1);
        assert!(
            outcomes[0]
                .error
                .as_ref()
                .unwrap()
                .contains("reader requires memoryEmbedding configuration"),
            "{:?}",
            outcomes[0].error
        );
        let records = memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].id, original.id);
        let path = memory::persistent_memory_database_path(&context);
        let access = memory::memory_access_context(&context, &session);
        memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                let status = store
                    .task_status(
                        &access,
                        "root",
                        &task.item_id,
                        chrono::Utc::now().timestamp(),
                    )
                    .await?
                    .unwrap();
                assert_eq!(status["status"], "failed");
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
    }
}
#[cfg(test)]
mod file_fast_runtime_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn guarded_http_file_fast_records_actual_embedding_identity() {
        // 断言的是英文错误文本；同进程里有测试会把全局语言切到中文，所以固定当前线程的语言。
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let (base, server) = crate::memos_openai_runtime::tests::server(
            200,
            json!({"data":[{"index":0,"embedding":[1.,0.]}]}),
        );
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &base, "shared-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("file-fast-runtime").unwrap();
        memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "seed",
            "seed",
            "test",
            None,
            json!({"version":1}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryEmbedding".into(),json!({"provider":"openai","model":"file-embed","baseUrl":base,"apiKey":"file-key","dimensions":2}));
        let message = json!({"file":{"file_data":"User likes tea","filename":"report.txt"}});
        let mut denied = context.clone();
        denied.allow_write = false;
        assert!(
            extract_file_fast(&denied, &session, &message, None)
                .unwrap_err()
                .contains("disabled")
        );
        let items = extract_file_fast(&context, &session, &message, None).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].metadata["embedding_identity"]["model"],
            "file-embed"
        );
        assert_eq!(
            items[0].metadata["sources"][0]["file_info"]["filename"],
            "report.txt"
        );
        assert_eq!(items[0].metadata["embedding"], json!([1., 0.]));
        assert_eq!(
            memory::list_persistent_memories(&context, &session)
                .unwrap()
                .len(),
            1
        );
        let request = server.join().unwrap();
        let body: serde_json::Value =
            serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["model"], "file-embed");
        assert_eq!(
            body["input"],
            json!(["User likes tea [Filename: report.txt]"])
        );
    }

    #[test]
    fn configured_reader_chunker_drives_file_fast_import() {
        let (base, server) = crate::memos_openai_runtime::tests::server(
            200,
            json!({"data":[
                {"index":0,"embedding":[1.,0.]},
                {"index":1,"embedding":[0.,1.]},
                {"index":2,"embedding":[1.,1.]}
            ]}),
        );
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &base, "shared-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        context.runtime_config.project.legacy_extra.insert(
            "memoryReader".into(),
            json!({
                "backend":"simple_struct",
                "config":{
                    "llm":{
                        "backend":"openai",
                        "config":{
                            "model_name_or_path":"reader",
                            "api_key":"reader-key",
                            "api_base":"http://127.0.0.1:1/v1",
                            "rate_limit":{"enabled":false}
                        }
                    },
                    "embedder":{
                        "backend":"universal_api",
                        "config":{
                            "provider":"openai",
                            "api_key":"embed-key",
                            "base_url":base,
                            "model_name_or_path":"configured-embed",
                            "embedding_dims":2
                        }
                    },
                    "chunker":{
                        "backend":"sentence",
                        "config":{
                            "tokenizer_or_token_counter":"character",
                            "chunk_size":12,
                            "chunk_overlap":0,
                            "min_sentences_per_chunk":1
                        }
                    }
                }
            }),
        );
        let session = poem_protocol::SessionId::new("configured-file-chunker").unwrap();
        let cube = memory::memory_workspace_id(dir.path());
        memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "bootstrap",
            "authorized",
            "test",
            None,
            json!({"mem_cube_id":cube}),
        )
        .unwrap();
        let items = extract_file_fast(
            &context,
            &session,
            &json!({"file":{"file_data":"First sentence. Second sentence.","filename":"report.txt"}}),
            None,
        )
        .unwrap();
        assert_eq!(items.len(), 3);
        assert!(
            items
                .iter()
                .all(|item| item.metadata["embedding"].is_array())
        );
        let request = server.join().unwrap();
        let body: serde_json::Value =
            serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["input"].as_array().unwrap().len(), 3);
    }
}
#[cfg(test)]
mod image_ingest_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn image_command_commits_reference_and_vision_followup() {
        let (base, server) = crate::memos_openai_runtime::tests::server(
            200,
            json!({"data":[{"index":0,"embedding":[1.,0.]}]}),
        );
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &base, "shared-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("file-ingest").unwrap();
        memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "seed",
            "seed",
            "test",
            None,
            json!({"version":1}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryEmbedding".into(),json!({"provider":"openai","model":"file-embed","baseUrl":base,"apiKey":"key","dimensions":2}));
        context
            .config
            .insert("currentSessionId".into(), session.as_str().into());
        let output = crate::memory::render_memory_extract(
            &context,
            &format!(
                "--image-json {}",
                json!({"image_url":{"url":"https://example.test/image.png","detail":"high"}})
            ),
        )
        .unwrap();
        let result: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(result["fine_read"], "queued");
        let ids: Vec<String> = serde_json::from_value(result["ids"].clone()).unwrap();
        assert_eq!(ids.len(), 1);
        server.join().unwrap();
        let records = memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 2);
        let entry = records.iter().find(|e| e.id == ids[0]).unwrap();
        assert_eq!(entry.embedding_model.as_deref(), Some("file-embed"));
        assert_eq!(entry.embedding_dimension, Some(2));
        assert!(entry.metadata.get("embedding_identity").is_none());
        assert_eq!(
            entry.metadata["sources"][0]["url"],
            "https://example.test/image.png"
        );
        assert_eq!(entry.metadata["memory_type"], "UserMemory");
        assert_eq!(entry.source, "image_fast");
        let access = memory::memory_access_context(&context, &session);
        let cube = access.workspace_id.clone();
        let path = memory::persistent_memory_database_path(&context);
        memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                let tasks = store
                    .claim_scheduler_tasks_for_labels(
                        &access,
                        "root",
                        &cube,
                        "verify",
                        chrono::Utc::now().timestamp(),
                        30,
                        10,
                        Some(&["mem_read".into()]),
                    )
                    .await?;
                assert_eq!(tasks.len(), 1);
                let task: &serde_json::Value = &tasks[0];
                assert_eq!(task["info"]["input_type"], "doc");
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
    }
}

#[cfg(test)]
mod file_ingest_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn real_embedding_ingestion_commits_records_and_followup() {
        let (base, server) = crate::memos_openai_runtime::tests::server(
            200,
            json!({"data":[{"index":0,"embedding":[1.,0.]}]}),
        );
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &base, "shared-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("file-ingest").unwrap();
        memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "seed",
            "seed",
            "test",
            None,
            json!({"version":1}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryEmbedding".into(),json!({"provider":"openai","model":"file-embed","baseUrl":base,"apiKey":"key","dimensions":2}));
        context
            .config
            .insert("currentSessionId".into(), session.as_str().into());
        let output = crate::memory::render_memory_extract(
            &context,
            &format!(
                "--file-json {}",
                json!({"file":{"file_data":"Tea fact","filename":"report.txt"}})
            ),
        )
        .unwrap();
        let result: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(result["fine_read"], "queued");
        let ids: Vec<String> = serde_json::from_value(result["ids"].clone()).unwrap();
        assert_eq!(ids.len(), 1);
        server.join().unwrap();
        let records = memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 2);
        let entry = records.iter().find(|e| e.id == ids[0]).unwrap();
        assert_eq!(entry.embedding_model.as_deref(), Some("file-embed"));
        assert_eq!(entry.embedding_dimension, Some(2));
        assert!(entry.metadata.get("embedding_identity").is_none());
        assert_eq!(
            entry.metadata["sources"][0]["file_info"]["filename"],
            "report.txt"
        );
        let access = memory::memory_access_context(&context, &session);
        let cube = access.workspace_id.clone();
        let path = memory::persistent_memory_database_path(&context);
        memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                let tasks = store
                    .claim_scheduler_tasks_for_labels(
                        &access,
                        "root",
                        &cube,
                        "verify",
                        chrono::Utc::now().timestamp(),
                        30,
                        10,
                        Some(&["mem_read".into()]),
                    )
                    .await?;
                assert_eq!(tasks.len(), 1);
                let task: &serde_json::Value = &tasks[0];
                assert_eq!(task["info"]["input_type"], "doc");
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
    }
}

#[cfg(test)]
mod file_download_tests {
    use super::*;
    use poem_memory::memos_file_content::FilePayload;
    #[test]
    fn actual_http_download_reads_utf8_and_rejects_http_failure() {
        // 断言的是英文错误文本；同进程里有测试会把全局语言切到中文，所以固定当前线程的语言。
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        context.runtime_config.project.sandbox = None;
        let (url, server) = crate::memos_openai_runtime::tests::server(
            200,
            serde_json::json!({"text":"中文 document"}),
        );
        let text = read_file_payload(&context, FilePayload::Remote(url)).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text).unwrap()["text"],
            "中文 document"
        );
        assert!(server.join().unwrap().starts_with("GET "));
        let (url, server) =
            crate::memos_openai_runtime::tests::server(404, serde_json::json!({"error":"missing"}));
        assert!(
            read_file_payload(&context, FilePayload::Remote(url))
                .unwrap_err()
                .contains("404")
        );
        server.join().unwrap();
        assert!(
            read_file_payload(
                &context,
                FilePayload::Remote("http://user:secret@example.test/".into())
            )
            .unwrap_err()
            .contains("unsupported")
        );
    }
}

#[cfg(test)]
mod local_document_tests {
    use super::*;
    #[test]
    fn local_text_reads_and_denials_share_runtime_policy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report.txt");
        std::fs::write(&path, "中文 document").unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        let payload =
            || poem_memory::memos_file_content::FilePayload::Local(path.to_string_lossy().into());
        assert_eq!(
            read_file_payload(&context, payload()).unwrap(),
            "中文 document"
        );
        context
            .runtime_config
            .project
            .permissions
            .deny
            .push("Read(report.txt)".into());
        assert!(read_file_payload(&context, payload()).is_err());
        context.runtime_config.project.permissions.deny.clear();
        context
            .runtime_config
            .project
            .permissions
            .ask
            .push("Read(**)".into());
        assert!(read_file_payload(&context, payload()).is_err());
    }
}
#[cfg(test)]
mod local_sandbox_document_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn read_allow_does_not_override_sandbox_boundary() {
        let workspace = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let path = outside.path().join("report.txt");
        std::fs::write(&path, "document").unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(workspace.path().to_path_buf());
        context
            .additional_working_dirs
            .push(outside.path().to_string_lossy().into());
        context.runtime_config.project.sandbox = Some(json!({"enabled":true}));
        assert!(
            crate::runtime::read_memos_document(&context, &path)
                .unwrap_err()
                .contains("sandbox")
        );
        context.runtime_config.project.sandbox = Some(
            json!({"enabled":true,"filesystem":{"allowRead":[outside.path().to_string_lossy()]}}),
        );
        assert_eq!(
            crate::runtime::read_memos_document(&context, &path).unwrap(),
            b"document"
        );
        context.runtime_config.project.sandbox =
            Some(json!({"enabled":true,"filesystem":{"denyRead":["**"]}}));
        assert!(crate::runtime::read_memos_document(&context, &path).is_err());
    }
}

#[cfg(test)]
mod vision_http_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn image_parts_reach_real_http_and_analysis_is_parsed() {
        let (base, server) = crate::memos_openai_runtime::tests::server(
            200,
            json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"A green tea cup\"}],\"summary\":\"cup\"}"},"finish_reason":"stop"}]}),
        );
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        crate::memos_openai_runtime::tests::select_api(&mut context, &base, "vision-model");
        context.runtime_config.project.sandbox = None;
        let config=poem_config::memos_llm::LlmConfigFactory::parse(&json!({"backend":"openai","config":{"model_name_or_path":"vision-model","api_key":"key","api_base":base,"rate_limit":{"enabled":false}}}),&Default::default()).unwrap();
        let response = analyze_image(
            &context,
            &config,
            &json!({"image_url":{"url":"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aL1sAAAAASUVORK5CYII=","detail":"high"}}),
            &["tea context".into()],
            None,
        )
        .unwrap();
        assert_eq!(response["memory list"][0]["value"], "A green tea cup");
        let request = server.join().unwrap();
        let body: serde_json::Value =
            serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["model"], "vision-model");
        let user = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["role"] == "user")
            .unwrap();
        assert!(
            body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|message| message["role"] == "system")
        );
        assert_eq!(user["content"][1]["image_url"]["detail"], "high");
        assert!(
            user["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("tea context")
        );
    }
}

#[cfg(test)]
mod local_docx_tests {
    use super::*;
    #[test]
    fn guarded_local_docx_reads_table_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("table.docx");
        std::fs::write(
            &path,
            include_bytes!("../../poem-memory/tests/fixtures/table.docx"),
        )
        .unwrap();
        let context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        let text = read_file_payload(
            &context,
            poem_memory::memos_file_content::FilePayload::Local(path.to_string_lossy().into()),
        )
        .unwrap();
        assert_eq!(text, "中文\tvalue\n");
    }
}

#[cfg(test)]
mod remote_pdf_tests {
    use super::*;
    use std::io::{Read, Write};
    fn server(status: u16, length: usize) -> (String, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/report.pdf", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 1024];
            while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                let count = socket.read(&mut buffer).unwrap();
                if count == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..count]);
            }
            let body = include_bytes!("../../poem-memory/tests/fixtures/text.pdf");
            let header = format!(
                "HTTP/1.1 {status} Test\r\nContent-Type: application/pdf\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
            );
            socket.write_all(header.as_bytes()).unwrap();
            let _ = socket.write_all(body);
            String::from_utf8(request).unwrap()
        });
        (url, handle)
    }
    #[test]
    fn remote_pdf_binary_body_routes_to_native_parser_and_size_bound() {
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        context.runtime_config.project.sandbox = None;
        let (url, handle) = server(
            200,
            include_bytes!("../../poem-memory/tests/fixtures/text.pdf").len(),
        );
        let text = read_file_payload(
            &context,
            poem_memory::memos_file_content::FilePayload::Remote(url),
        )
        .unwrap();
        assert!(text.contains("First page tea"));
        assert!(text.contains("Second page coffee"));
        assert!(handle.join().unwrap().starts_with("GET /report.pdf "));
        let (url, handle) = server(200, 11 * 1024 * 1024);
        assert!(
            read_file_payload(
                &context,
                poem_memory::memos_file_content::FilePayload::Remote(url)
            )
            .unwrap_err()
            .contains("10 MiB")
        );
        handle.join().unwrap();
    }
}

/// Shared native fast multimodal extraction; returns staged items, never persists partial batches.
pub fn extract_multimodal_fast(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    messages: &serde_json::Value,
    user_context: Option<&poem_memory::memos_scheduler::UserContext>,
) -> Result<Vec<TextualMemoryItem>, String> {
    extract_multimodal_fast_scoped(context, session, messages, user_context, None)
}
pub(crate) fn extract_multimodal_fast_scoped(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    messages: &serde_json::Value,
    user_context: Option<&poem_memory::memos_scheduler::UserContext>,
    information: Option<&serde_json::Value>,
) -> Result<Vec<TextualMemoryItem>, String> {
    if !context.allow_write {
        return Err("multimodal extraction requires write access".into());
    }
    if memory::memory_mode(context).map_err(|error| error.to_string())? != "memos" {
        return Err("multimodal extraction requires memos mode".into());
    }
    validate_multimodal_sources(context, messages)?;
    let access = memory::memory_access_context(context, session);
    if access.user_id.is_none() {
        return Err("multimodal reader requires authenticated user".into());
    }
    let path = memory::persistent_memory_database_path(context);
    let check = access.clone();
    let cube = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryCubeScope")
        .and_then(|scope| scope["mem_cube_id"].as_str())
        .unwrap_or(&access.workspace_id)
        .to_owned();
    if context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryCubeScope")
        .is_some_and(|scope| scope["user_id"].as_str() != access.user_id.as_deref())
    {
        return Err("multimodal Cube scope owner mismatch".into());
    }
    let mut info = information.cloned().unwrap_or_else(
        || serde_json::json!({"user_id":access.user_id,"session_id":session.as_str()}),
    );
    if !info.is_object()
        || info["user_id"].as_str() != access.user_id.as_deref()
        || info["session_id"].as_str() != Some(session.as_str())
        || info
            .get("mem_cube_id")
            .is_some_and(|value| value.as_str() != Some(&cube))
    {
        return Err("multimodal fast identity mismatch".into());
    }
    if information.is_some() {
        info["mem_cube_id"] = serde_json::json!(cube);
    }
    memory::run_memory_async(
        async move {
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            if !store.memos_cube_access(&check, &cube).await? {
                return Err(poem_db::DatabaseError::InvalidInput(
                    "multimodal reader cube access denied".into(),
                ));
            }
            Ok(())
        },
        context.timeout,
    )
    .map_err(|error| error.to_string())?;
    let structured = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryReader")
        .is_some_and(|reader| reader["backend"] == "multimodal_struct");
    let binding = if structured {
        crate::memos_reader_factory::bind_fast_multimodal(context)?
    } else {
        crate::memos_reader_factory::bind(context)?
    };
    let client = crate::memos_reader_factory::embedding_client(&binding)?;
    let primary_version = if client.is_local() {
        String::new()
    } else {
        let config = memory::embedding_config(&binding.context)
            .map_err(|error| error.to_string())?
            .ok_or("multimodal embedding config missing")?;
        memory::embedding_client(&binding.context, &config)
            .map_err(|error| error.to_string())?
            .1
    };
    let records = std::cell::RefCell::new(std::collections::VecDeque::new());
    let embed = |texts: &[String]| {
        let batch = client.embed(texts)?;
        let version = if batch.used_backup && !batch.version.is_empty() {
            batch.version.clone()
        } else if batch.used_backup {
            return Err(t("cli.memosReader.backupEmbeddingIdentityMissing"));
        } else if client.is_local() {
            batch.version.clone()
        } else {
            primary_version.clone()
        };
        for vector in &batch.vectors {
            records.borrow_mut().push_back((
                serde_json::json!(vector),
                batch.model.clone(),
                version.clone(),
            ));
        }
        Ok(batch.vectors)
    };
    struct Services<'a> {
        binding: &'a crate::memos_reader_factory::ReaderBinding,
        splitters: poem_memory::memos_chunker::DocumentTextSplitters,
        embed: &'a dyn Fn(&[String]) -> Result<Vec<Vec<f64>>, String>,
        need_embedding: bool,
    }
    impl poem_memory::memos_multimodal_dispatch::ParserServices for Services<'_> {
        fn need_embedding(&self) -> bool {
            self.need_embedding
        }
        fn splitters(&self) -> &poem_memory::memos_chunker::DocumentTextSplitters {
            &self.splitters
        }
        fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f64>>, String> {
            (self.embed)(texts)
        }
        fn parse_special(
            &self,
            kind: poem_memory::memos_multimodal_dispatch::ParserKind,
            message: &serde_json::Value,
            info: &serde_json::Value,
            mode: poem_memory::memos_multimodal_dispatch::ParseMode,
        ) -> Result<Vec<TextualMemoryItem>, String> {
            use poem_memory::memos_multimodal_dispatch::{ParseMode, ParserKind};
            if kind == ParserKind::Image {
                let source = poem_memory::memos_image_reader::source(message)?;
                let url = source["url"].as_str().ok_or("image source URL missing")?;
                if url.starts_with("data:image/") {
                    poem_memory::memos_image_reader::validate_data_url(url)?;
                }
                if mode == ParseMode::Fast {
                    return Ok(vec![poem_memory::memos_image_reader::parse_fast(
                        message,
                        info,
                        self.need_embedding,
                        self.embed,
                    )?]);
                }
                let config = self
                    .binding
                    .config
                    .as_ref()
                    .ok_or("image fine parser requires configured reader")?;
                let model = self.binding.factory.get(config.vision_model())?;
                let generate = |messages: &serde_json::Value| match model.generate_for_operation(
                    "memory_extract",
                    messages,
                    &Default::default(),
                )? {
                    poem_memory::memos_openai::Completion::Text(text) => Ok(text),
                    _ => Err("image model returned tool calls".into()),
                };
                let contexts = info
                    .get("reference_context")
                    .and_then(|v| v.as_str())
                    .map(|v| vec![v.to_owned()])
                    .unwrap_or_default();
                let image_embed = |text: &str| {
                    let vectors = (self.embed)(&[text.to_owned()])
                        .map_err(|reason| poem_memory::SideQueryError::RequestFailed { reason })?;
                    let vector = vectors.into_iter().next().ok_or_else(|| {
                        poem_memory::SideQueryError::ParseFailed {
                            reason: "image embedding response empty".into(),
                        }
                    })?;
                    Ok((vector, None))
                };
                return poem_memory::memos_media_fine::image_fine(
                    message,
                    &contexts,
                    None,
                    info,
                    None,
                    Some(&generate),
                    &image_embed,
                );
            }
            Err(format!(
                "special multimodal parser is not bound for {kind:?}"
            ))
        }
    }
    let services = Services {
        binding: &binding,
        splitters: poem_memory::memos_chunker::DocumentTextSplitters::from_environment(
            &std::env::vars().collect(),
        )
        .map_err(str::to_string)?,
        embed: &embed,
        need_embedding: !structured,
    };
    let access = memory::memory_access_context(context, session);
    let expanded = if structured {
        messages
            .as_array()
            .map(|messages| poem_memory::memos_multimodal_windows::expand_messages(messages))
            .transpose()?
            .map(serde_json::Value::Array)
    } else {
        None
    };
    let parse = |message| {
        poem_memory::memos_multimodal_dispatch::parse(
            message,
            &info,
            user_context,
            poem_memory::memos_multimodal_dispatch::ParseMode::Fast,
            &services,
        )
    };
    let mut items = if let Some(serde_json::Value::Array(messages)) = expanded.as_ref() {
        let mut items = Vec::new();
        for (index, message) in messages.iter().enumerate() {
            match parse(message) {
                Ok(parsed) => items.extend(parsed),
                Err(_) => tracing::warn!(
                    message_index = index,
                    "multimodal fast message parsing failed"
                ),
            }
        }
        items
    } else {
        parse(messages)?
    };
    if structured {
        let config = binding
            .config
            .as_ref()
            .ok_or("multimodal reader config missing")?;
        let chunker = poem_memory::memos_chunker_factory::Chunker::from_config(&config.chunker)?;
        items = poem_memory::memos_multimodal_windows::concat(
            items,
            config.chat_window_max_tokens()?,
            None,
            200,
            &poem_memory::memos_multimodal_windows::WindowServices {
                count: &poem_memory::memos_simple_chat::count_tokens,
                chunk: &|text| chunker.chunk(text),
                embed: &embed,
            },
        )?;
    }
    for item in &mut items {
        item.metadata["mem_cube_id"] = serde_json::json!(access.workspace_id);
        if item
            .metadata
            .get("embedding")
            .is_some_and(|embedding| !embedding.is_null())
        {
            let (vector, model, version) = records
                .borrow_mut()
                .pop_front()
                .ok_or("multimodal embedding provenance missing")?;
            if vector != item.metadata["embedding"] {
                return Err("multimodal embedding provenance order mismatch".into());
            }
            item.metadata["embedding_identity"] =
                serde_json::json!({"model":model,"version":version});
        }
    }
    if !records.borrow().is_empty() {
        return Err("multimodal embedding provenance not consumed".into());
    }
    Ok(items)
}
#[cfg(test)]
mod multimodal_runtime_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn configured_multimodal_struct_expands_media_before_text_and_embeds_only_window() {
        let (base, server) = crate::memos_openai_runtime::tests::server(
            200,
            json!({"data":[{"index":0,"embedding":[1.,0.]}]}),
        );
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &base, "shared-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("structured-multimodal").unwrap();
        memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "bootstrap",
            "authorized cube",
            "test",
            None,
            json!({"mem_cube_id":memory::memory_workspace_id(dir.path())}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"multimodal_struct","config":{
            "llm":{"backend":"ollama","config":{"model_name_or_path":"unused-in-fast"}},
            "embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"fixture","base_url":base,"model_name_or_path":"structured-embed","embedding_dims":2}},
            "chunker":{"backend":"sentence","config":{}}
        }}));
        let messages = json!([{"role":"user","message_id":"m1","content":[
            {"type":"text","text":"tea"},
            {"type":"image_url","image_url":{"url":"data:image/png;base64,iVBORw0KGgo="}}
        ]}]);
        let items = extract_multimodal_fast(&context, &session, &messages, None).unwrap();
        assert_eq!(items.len(), 1);
        assert!(
            items[0]
                .memory
                .starts_with("[image_url]: [inline image data]")
        );
        assert!(items[0].memory.ends_with("user: tea\n"));
        assert_eq!(items[0].metadata["sources"][0]["type"], "image");
        assert_eq!(items[0].metadata["sources"][1]["message_id"], "m1");
        assert_eq!(
            items[0].metadata["embedding_identity"]["model"],
            "structured-embed"
        );
        let request = server.join().unwrap();
        let body: serde_json::Value =
            serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["input"], json!([items[0].memory]));
        assert_eq!(
            crate::memos_reader_factory::bind(&context)
                .unwrap()
                .config
                .unwrap()
                .backend,
            "multimodal_struct"
        );
    }
    #[test]
    fn actual_api_embedding_records_ordered_model_provenance() {
        let (base, server) = crate::memos_openai_runtime::tests::server(
            200,
            json!({"data":[{"index":0,"embedding":[1.,0.]}]}),
        );
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &base, "shared-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        context.runtime_config.project.legacy_extra.insert("memoryEmbedding".into(),json!({"provider":"openai","model":"actual-embed","apiKey":"key","baseUrl":base,"dimensions":2}));
        let session = poem_protocol::SessionId::new("native-multimodal").unwrap();
        let saved_embedding = context
            .runtime_config
            .project
            .legacy_extra
            .remove("memoryEmbedding")
            .unwrap();
        memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "bootstrap",
            "authorized cube",
            "test",
            None,
            json!({"mem_cube_id":memory::memory_workspace_id(dir.path())}),
        )
        .unwrap();
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryEmbedding".into(), saved_embedding);
        let items=extract_multimodal_fast(&context,&session,&json!([{"role":"user","content":"tea"},{"role":"tool","content":"result","tool_call_id":"c1"}]),None).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(
            items[0].metadata["embedding_identity"]["model"],
            "actual-embed"
        );
        assert!(items[1].metadata.get("embedding_identity").is_none());
        let request = server.join().unwrap();
        let body: serde_json::Value =
            serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["input"], json!(["user: tea\n"]));
    }
}
#[cfg(test)]
mod multimodal_preflight_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn missing_cube_acl_precedes_embedding_config_or_api() {
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("denied-multimodal").unwrap();
        let error = extract_multimodal_fast(
            &context,
            &session,
            &json!({"role":"user","content":"private"}),
            None,
        )
        .unwrap_err();
        assert!(error.contains("cube access denied"), "{error}");
        context.allow_write = false;
        assert!(
            extract_multimodal_fast(&context, &session, &json!("private"), None)
                .unwrap_err()
                .contains("write access")
        );
    }
}
/// Atomically persist the complete native fast batch and its durable follow-up task.
pub fn ingest_multimodal_fast(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    messages: &serde_json::Value,
    user_context: Option<&poem_memory::memos_scheduler::UserContext>,
) -> Result<Vec<String>, String> {
    let preferences_enabled = source_preferences_enabled(context)?;
    let mut items = extract_multimodal_fast(context, session, messages, user_context)?;
    if items.is_empty() {
        return Ok(Vec::new());
    }
    if preferences_enabled {
        let preferences =
            extract_fast_memory_preferences(context, session, &items, user_context, true)?;
        items.extend(preferences);
    }
    let access = memory::memory_access_context(context, session);
    let cube = access.workspace_id.clone();
    let mut entries = Vec::new();
    for item in items {
        let preference = item.metadata["memory_type"] == "PreferenceMemory";
        let mut entry = poem_db::MemoryEntry::new(
            session.clone(),
            if preference {
                poem_db::MemoryScope::Session
            } else {
                poem_db::MemoryScope::Project
            },
            format!(
                "{}:{}",
                if preference {
                    "preference"
                } else {
                    "multimodal"
                },
                item.id
            ),
            item.memory,
        )
        .with_ownership(
            cube.clone(),
            access.user_id.clone(),
            access.agent_id.clone(),
        )
        .with_source(if preference {
            "preference"
        } else {
            "multimodal_fast"
        });
        entry.id = item.id;
        entry.metadata = item.metadata;
        if entry
            .metadata
            .get("embedding")
            .is_some_and(|value| !value.is_null())
        {
            let identity = &entry.metadata["embedding_identity"];
            let model = identity["model"]
                .as_str()
                .ok_or("multimodal embedding model missing")?
                .to_owned();
            let version = identity["version"]
                .as_str()
                .ok_or("multimodal embedding version missing")?
                .to_owned();
            let vector: Vec<f64> = serde_json::from_value(entry.metadata["embedding"].clone())
                .map_err(|_| "multimodal vector invalid")?;
            let dimension =
                u32::try_from(vector.len()).map_err(|_| "multimodal vector dimension overflow")?;
            entry = entry.with_embedding(&model, &version, dimension, false);
            entry.metadata["embedding_model"] = serde_json::json!(model);
            entry.metadata["embedding_version"] = serde_json::json!(version);
        }
        entry.metadata["version"] = serde_json::json!(1);
        entry.metadata["history"] = serde_json::json!([]);
        entry
            .metadata
            .as_object_mut()
            .ok_or("multimodal metadata missing")?
            .remove("embedding_identity");
        entries.push(entry);
    }
    let ids = entries
        .iter()
        .map(|entry| entry.id.clone())
        .collect::<Vec<_>>();
    let read_ids = entries
        .iter()
        .filter(|entry| entry.source == "multimodal_fast")
        .map(|entry| entry.id.clone())
        .collect::<Vec<_>>();
    let preference_ids = entries
        .iter()
        .filter(|entry| entry.source == "preference")
        .map(|entry| entry.id.clone())
        .collect::<Vec<_>>();
    let task:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":access.user_id,"mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","content":serde_json::to_string(&read_ids).map_err(|error|error.to_string())?,"info":{"input_type":"chat","trigger_source":"Chat"},"user_context":user_context})).map_err(|error|error.to_string())?;
    task.validate()?;
    let mut tasks = vec![serde_json::to_value(&task).map_err(|error| error.to_string())?];
    if !preference_ids.is_empty() {
        let add:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":access.user_id,"mem_cube_id":cube,"session_id":session.as_str(),"label":"add","content":serde_json::to_string(&preference_ids).map_err(|error|error.to_string())?,"user_context":user_context})).map_err(|error|error.to_string())?;
        add.validate()?;
        tasks.push(serde_json::to_value(add).map_err(|error| error.to_string())?);
    }
    let log = poem_db::sqlite_async::MutationLogContext {
        task_id: task.task_id.clone(),
        trigger_source: "Chat".into(),
    };
    let path = memory::persistent_memory_database_path(context);
    let workspace = context.workspace_root.clone();
    let session = session.clone();
    memory::run_memory_async(
        async move {
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            store.ensure_session(&session, &workspace).await?;
            store
                .mutate_memory_batch_with_graph_context(
                    &access,
                    &entries,
                    &[],
                    None,
                    Some(&cube),
                    &tasks,
                    &[],
                    true,
                    Some(&log),
                )
                .await
        },
        context.timeout,
    )
    .map_err(|error| error.to_string())?;
    Ok(ids)
}
#[cfg(test)]
mod multimodal_commit_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn actual_api_batch_commits_vectors_unembedded_tools_and_followup() {
        let (base, server) = crate::memos_openai_runtime::tests::server(
            200,
            json!({"data":[{"index":0,"embedding":[1.,0.]}]}),
        );
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &base, "shared-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("multimodal-commit").unwrap();
        let cube = memory::memory_workspace_id(dir.path());
        memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "bootstrap",
            "authorized",
            "test",
            None,
            json!({"mem_cube_id":cube}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryEmbedding".into(),json!({"provider":"openai","model":"actual-embed","apiKey":"key","baseUrl":base,"dimensions":2}));
        context
            .config
            .insert("currentSessionId".into(), session.as_str().into());
        let output=memory::render_memory_extract(&context,&format!("--messages-json {}",json!([{"role":"user","content":"tea"},{"role":"tool","tool_call_id":"c1","content":"result"}]))).unwrap();
        let result: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(result["fine_read"], "queued");
        let ids: Vec<String> = serde_json::from_value(result["ids"].clone()).unwrap();
        assert_eq!(ids.len(), 2);
        server.join().unwrap();
        let records = memory::list_persistent_memories(&context, &session).unwrap();
        let user = records.iter().find(|entry| entry.id == ids[0]).unwrap();
        assert_eq!(user.embedding_model.as_deref(), Some("actual-embed"));
        let tool = records.iter().find(|entry| entry.id == ids[1]).unwrap();
        assert!(tool.embedding_model.is_none());
        assert_eq!(tool.metadata["sources"][0]["tool_call_id"], "c1");
        let access = memory::memory_access_context(&context, &session);
        let path = memory::persistent_memory_database_path(&context);
        memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                let tasks = store
                    .claim_scheduler_tasks_for_labels(
                        &access,
                        "root",
                        &cube,
                        "verify",
                        chrono::Utc::now().timestamp(),
                        30,
                        10,
                        Some(&["mem_read".into()]),
                    )
                    .await?;
                assert_eq!(tasks.len(), 1);
                let saved: Vec<String> =
                    serde_json::from_str(tasks[0]["content"].as_str().unwrap()).unwrap();
                assert_eq!(saved, ids);
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
    }
}
/// Validate every image reference before any batch database or API side effect.
pub fn validate_multimodal_sources(
    context: &CliContext,
    messages: &serde_json::Value,
) -> Result<(), String> {
    fn visit(context: &CliContext, value: &serde_json::Value, depth: usize) -> Result<(), String> {
        if depth > 64 {
            return Err("multimodal source nesting exceeds limit".into());
        }
        if let Some(values) = value.as_array() {
            for value in values {
                visit(context, value, depth + 1)?;
            }
            return Ok(());
        }
        if value.get("input_audio").is_some() {
            poem_memory::memos_audio_source::validate(value)?;
        }
        if value.get("file").is_some() || value["type"] == "file" {
            poem_memory::memos_file_fast::content_reference(value)?;
        }
        if value.get("image_url").is_some() {
            let source = poem_memory::memos_image_reader::source(value)?;
            let url = source["url"].as_str().ok_or("image source URL missing")?;
            if url.starts_with("data:image/") {
                poem_memory::memos_image_reader::validate_data_url(url)?;
            } else {
                let parsed = reqwest::Url::parse(url).map_err(|_| "invalid image source URL")?;
                if !matches!(parsed.scheme(), "http" | "https")
                    || !parsed.username().is_empty()
                    || parsed.password().is_some()
                {
                    return Err(
                        "image source requires credential-free HTTP(S) or image data URL".into(),
                    );
                }
                crate::runtime::model_api_network_guard(context)
                    .check_url(url)
                    .map_err(|error| error.to_string())?;
            }
        }
        if value["content"].is_array() {
            visit(context, &value["content"], depth + 1)?;
        }
        Ok(())
    }
    visit(context, messages, 0)
}
#[cfg(test)]
mod batch_image_preflight_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn invalid_later_image_fails_before_storage_or_embedding_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("bad-image-batch").unwrap();
        for url in [
            "file:///private.png",
            "https://user:pass@example.com/image.png",
            "data:image/png;base64,bad",
        ] {
            let messages = json!([{"role":"user","content":"first"},{"role":"user","content":[{"type":"image_url","image_url":{"url":url}}]}]);
            assert!(extract_multimodal_fast(&context, &session, &messages, None).is_err());
            assert!(!memory::persistent_memory_database_path(&context).exists());
        }
    }
}
#[cfg(test)]
mod batch_file_preflight_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn invalid_later_file_rejects_before_database_or_api() {
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("bad-file-batch").unwrap();
        for file in [json!([]), json!(null), json!("bad")] {
            let messages = json!([{"role":"user","content":"first"},{"role":"user","content":[{"type":"file","file":file}]}]);
            let error = extract_multimodal_fast(&context, &session, &messages, None).unwrap_err();
            assert!(error.contains("file information"), "{error}");
            assert!(!memory::persistent_memory_database_path(&context).exists());
        }
        let command = format!(
            "--messages-json {}",
            json!([{"type":"text","text":"first"},{"type":"file","file":[]}])
        );
        assert!(matches!(
            memory::render_memory_extract(&context, &command),
            Err(crate::CliError::InvalidInput { .. })
        ));
        assert!(!memory::persistent_memory_database_path(&context).exists());
    }
}
#[cfg(test)]
mod mixed_source_acceptance_tests {
    use super::*;
    use poem_memory::memos_mem_read::MemReadServices;
    use serde_json::json;
    #[test]
    fn text_and_image_fine_outputs_commit_under_one_original_record() {
        mixed_fine_commit(false);
    }
    #[test]
    fn multimodal_struct_records_executor_identities_and_commits_text_and_image() {
        mixed_fine_commit(true);
    }
    fn mixed_fine_commit(multimodal: bool) {
        let (text_api, server) = crate::memos_openai_runtime::tests::routed_server(4, |request| {
            if request.lines().next().unwrap().contains("/embeddings ") {
                (200, json!({"data":[{"index":0,"embedding":[1.,0.]}]}))
            } else if request.contains("image_url") {
                (
                    200,
                    json!({"choices":[{"message":{"content":"{\"summary\": \"image fact\"}"}}]}),
                )
            } else {
                (
                    200,
                    json!({"choices":[{"message":{"content":"{\"memory list\": [{\"value\": \"text fact\", \"key\": \"text\"}], \"summary\": \"text\"}"}}]}),
                )
            }
        });
        let vision_api = text_api.clone();
        let embedding = text_api.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &text_api, "shared-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("mixed-fine").unwrap();
        let cube = memory::memory_workspace_id(dir.path());
        let image = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aL1sAAAAASUVORK5CYII=";
        let source=memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,"mixed","mixed message","test",None,json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"chat","role":"user","content":"text fact"},{"type":"image","url":image,"detail":"auto"}]})).unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"text-model","api_key":"key","api_base":text_api,"rate_limit":{"enabled":false}}},"image_parser_llm":{"backend":"openai","config":{"model_name_or_path":"vision-model","api_key":"vision-key","api_base":vision_api,"rate_limit":{"enabled":false}}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embedding-key","base_url":embedding,"model_name_or_path":"actual-embed","embedding_dims":2}},"chunker":{"backend":"markdown","config":{"save_rawfile":false}},"remove_prompt_example":true}}));
        let task:ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","content":serde_json::to_string(&vec![source.id.clone()]).unwrap(),"info":{"input_type":"chat"}})).unwrap();
        if multimodal {
            context
                .runtime_config
                .project
                .legacy_extra
                .get_mut("memoryReader")
                .unwrap()["backend"] = json!("multimodal_struct");
        }
        let services = CanonicalReaderServices::new(context.clone());
        let original = vec![services.get(&task, &source.id).unwrap().unwrap()];
        let settings = services.settings(&task).unwrap();
        let enhanced = services.fine_transfer(&task, &original).unwrap();
        assert_eq!(enhanced.len(), 1);
        assert_eq!(enhanced[0].len(), 2);
        let mut plan = poem_memory::memos_mem_read::prepare_read_plan(
            &task,
            &original,
            enhanced,
            settings.save_rawfile,
            settings.version_switch,
            settings.reorganize,
        )
        .unwrap();
        if multimodal {
            let metadata = plan.enhanced[0].metadata.clone();
            for (field, value) in [
                ("memory_type", json!("SkillMemory")),
                ("url", json!("https://invented.invalid/skill.zip")),
                ("user_id", json!("foreign")),
            ] {
                plan.enhanced[0].metadata[field] = value;
                assert!(
                    services
                        .commit(&task, &plan)
                        .unwrap_err()
                        .contains("metadata changed")
                );
                assert_eq!(
                    memory::list_persistent_memories(&context, &session).unwrap()[0].id,
                    source.id
                );
                plan.enhanced[0].metadata = metadata.clone();
            }
        }
        services.commit(&task, &plan).unwrap();
        let records = memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 2);
        assert!(records.iter().any(|entry| entry.value == "text fact"));
        assert!(records.iter().any(|entry| entry.value == "image fact"));
        assert!(records.iter().all(|entry| entry.id != source.id
            && entry.embedding_model.as_deref() == Some("actual-embed")));
        let requests = server.join().unwrap();
        let bodies = requests
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(bodies.len(), 4);
        let generation = bodies
            .iter()
            .filter(|body| body.get("messages").is_some())
            .collect::<Vec<_>>();
        assert_eq!(generation.len(), 2);
        assert!(
            generation
                .iter()
                .all(|body| body["model"] == "shared-model")
        );
        assert!(
            generation
                .iter()
                .any(|body| body.to_string().contains("image_url"))
        );
        assert!(
            bodies
                .iter()
                .filter(|body| body.get("input").is_some())
                .all(|body| body["model"] == "actual-embed")
        );
    }
}
#[cfg(test)]
mod mixed_file_acceptance_tests {
    use super::*;
    use poem_memory::memos_mem_read::MemReadServices;
    use serde_json::json;
    #[test]
    fn chat_file_source_uses_document_prompt_with_shared_model() {
        let (text_api, server) = crate::memos_openai_runtime::tests::routed_server(4, |request| {
            if request.lines().next().unwrap().contains("/embeddings ") {
                (200, json!({"data":[{"index":0,"embedding":[1.,0.]}]}))
            } else if request.contains("Document chunk:") {
                (
                    200,
                    json!({"choices":[{"message":{"content":"{\"value\": \"document fact\", \"key\": \"document\"}"}}]}),
                )
            } else {
                (
                    200,
                    json!({"choices":[{"message":{"content":"{\"memory list\": [{\"value\": \"text fact\", \"key\": \"text\"}], \"summary\": \"text\"}"}}]}),
                )
            }
        });
        let vision_api = text_api.clone();
        let embedding = text_api.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &text_api, "shared-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("mixed-fine").unwrap();
        let cube = memory::memory_workspace_id(dir.path());
        let source=memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,"mixed","mixed message","test",None,json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"chat","role":"user","content":"text fact"},{"type":"file","content":"document fact","file_info":{"file_data":"document fact","filename":"doc.txt"}}]})).unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"text-model","api_key":"key","api_base":text_api,"rate_limit":{"enabled":false}}},"document_parser_llm":{"backend":"openai","config":{"model_name_or_path":"document-model","api_key":"vision-key","api_base":vision_api,"rate_limit":{"enabled":false}}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embedding-key","base_url":embedding,"model_name_or_path":"actual-embed","embedding_dims":2}},"chunker":{"backend":"markdown","config":{"save_rawfile":false}},"remove_prompt_example":true}}));
        let task:ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","content":serde_json::to_string(&vec![source.id.clone()]).unwrap(),"info":{"input_type":"chat"}})).unwrap();
        let services = CanonicalReaderServices::new(context.clone());
        let original = vec![services.get(&task, &source.id).unwrap().unwrap()];
        let settings = services.settings(&task).unwrap();
        let enhanced = services.fine_transfer(&task, &original).unwrap();
        assert_eq!(enhanced.len(), 1);
        assert_eq!(enhanced[0].len(), 2);
        let plan = poem_memory::memos_mem_read::prepare_read_plan(
            &task,
            &original,
            enhanced,
            settings.save_rawfile,
            settings.version_switch,
            settings.reorganize,
        )
        .unwrap();
        services.commit(&task, &plan).unwrap();
        let records = memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 2);
        assert!(records.iter().any(|entry| entry.value == "text fact"));
        assert!(records.iter().any(|entry| entry.value == "document fact"));
        assert!(records.iter().all(|entry| entry.id != source.id
            && entry.embedding_model.as_deref() == Some("actual-embed")));
        let requests = server.join().unwrap();
        let bodies = requests
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(bodies.len(), 4);
        let generation = bodies
            .iter()
            .filter(|body| body.get("messages").is_some())
            .collect::<Vec<_>>();
        assert_eq!(generation.len(), 2);
        assert!(
            generation
                .iter()
                .all(|body| body["model"] == "shared-model")
        );
        assert!(
            generation
                .iter()
                .any(|body| body.to_string().contains("Document chunk:"))
        );
        assert!(
            bodies
                .iter()
                .filter(|body| body.get("input").is_some())
                .all(|body| body["model"] == "actual-embed")
        );
    }
}

#[cfg(test)]
mod mixed_failure_acceptance_tests {
    use super::*;
    use poem_memory::memos_mem_read::MemReadServices;
    use serde_json::json;
    #[test]
    fn failed_later_vision_keeps_original_and_discards_staged_text() {
        let (text_api, server) = crate::memos_openai_runtime::tests::routed_server(3, |request| {
            if request.lines().next().unwrap().contains("/embeddings ") {
                (200, json!({"data":[{"index":0,"embedding":[1.,0.]}]}))
            } else if request.contains("image_url") {
                (
                    503,
                    json!({"choices":[{"message":{"content":"{\"summary\": \"image fact\"}"}}]}),
                )
            } else {
                (
                    200,
                    json!({"choices":[{"message":{"content":"{\"memory list\": [{\"value\": \"text fact\", \"key\": \"text\"}], \"summary\": \"text\"}"}}]}),
                )
            }
        });
        let vision_api = text_api.clone();
        let embedding = text_api.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &text_api, "shared-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("mixed-fine").unwrap();
        let cube = memory::memory_workspace_id(dir.path());
        let image = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aL1sAAAAASUVORK5CYII=";
        let source=memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,"mixed","mixed message","test",None,json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"chat","role":"user","content":"text fact"},{"type":"image","url":image,"detail":"auto"}]})).unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"text-model","api_key":"key","api_base":text_api,"rate_limit":{"enabled":false}}},"image_parser_llm":{"backend":"openai","config":{"model_name_or_path":"vision-model","api_key":"vision-key","api_base":vision_api,"rate_limit":{"enabled":false}}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embedding-key","base_url":embedding,"model_name_or_path":"actual-embed","embedding_dims":2}},"chunker":{"backend":"markdown","config":{"save_rawfile":false}},"remove_prompt_example":true}}));
        let task:ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","content":serde_json::to_string(&vec![source.id.clone()]).unwrap(),"info":{"input_type":"chat"}})).unwrap();
        let services = CanonicalReaderServices::new(context.clone());
        let original = vec![services.get(&task, &source.id).unwrap().unwrap()];
        let error = services.fine_transfer(&task, &original).unwrap_err();
        assert!(error.contains("503"), "{error}");
        assert!(services.identities.lock().unwrap().is_empty());
        let records = memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].id, source.id);
        assert_eq!(records[0].value, "mixed message");
        assert_eq!(records[0].metadata["sources"], source.metadata["sources"]);
        let requests = server.join().unwrap();
        let bodies = requests
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(bodies.len(), 3);
        let generation = bodies
            .iter()
            .filter(|body| body.get("messages").is_some())
            .collect::<Vec<_>>();
        assert_eq!(generation.len(), 2);
        assert!(
            generation
                .iter()
                .all(|body| body["model"] == "shared-model")
        );
        assert!(
            generation
                .iter()
                .any(|body| body.to_string().contains("image_url"))
        );
        assert!(
            bodies
                .iter()
                .filter(|body| body.get("input").is_some())
                .all(|body| body["model"] == "actual-embed")
        );
    }
}

#[cfg(test)]
mod audio_storage_acceptance_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn audio_command_stores_original_part_without_sending_bytes_to_embedding() {
        let (base, server) = crate::memos_openai_runtime::tests::server(
            200,
            json!({"data":[{"index":0,"embedding":[1.,0.]}]}),
        );
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &base, "shared-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("audio-storage").unwrap();
        let cube = memory::memory_workspace_id(dir.path());
        memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "bootstrap",
            "authorized",
            "test",
            None,
            json!({"mem_cube_id":cube}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryEmbedding".into(),json!({"provider":"openai","model":"actual-embed","apiKey":"key","baseUrl":base,"dimensions":2}));
        context
            .config
            .insert("currentSessionId".into(), session.as_str().into());
        use base64::Engine;
        let wave = [
            82, 73, 70, 70, 38, 0, 0, 0, 87, 65, 86, 69, 102, 109, 116, 32, 16, 0, 0, 0, 1, 0, 1,
            0, 64, 31, 0, 0, 128, 62, 0, 0, 2, 0, 16, 0, 100, 97, 116, 97, 2, 0, 0, 0, 0, 0,
        ];
        let data = base64::engine::general_purpose::STANDARD.encode(wave);
        let part = json!({"type":"input_audio","input_audio":{"data":data,"format":"wav"},"custom":{"source_id":"audio-1"}});
        let message = json!({"role":"user","message_id":"m1","content":[{"type":"text","text":"remember audio"},part.clone()]});
        let output =
            memory::render_memory_extract(&context, &format!("--messages-json {message}")).unwrap();
        let result: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(result["saved"], 1);
        let id = result["ids"][0].as_str().unwrap();
        let records = memory::list_persistent_memories(&context, &session).unwrap();
        let record = records.iter().find(|record| record.id == id).unwrap();
        assert!(!record.value.contains(&data));
        assert_eq!(record.embedding_model.as_deref(), Some("actual-embed"));
        let source = record.metadata["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|source| source["type"] == "input_audio")
            .unwrap();
        assert_eq!(source["message_id"], "m1");
        assert_eq!(
            poem_memory::memos_multimodal_dispatch::rebuild(source).unwrap(),
            part
        );
        let request = server.join().unwrap();
        assert!(!request.contains(&data));
        assert!(request.contains("remember audio"));
        assert!(request.contains("input_audio: wav"));
        let saved_embedding = context
            .runtime_config
            .project
            .legacy_extra
            .remove("memoryEmbedding")
            .unwrap();
        let recalled = memory::load_selected_memory_section(&context, &session, "remember audio")
            .unwrap()
            .unwrap();
        assert!(recalled.contains("remember audio"));
        assert!(!recalled.contains(&data));
        assert!(!recalled.contains("source_id"));
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryEmbedding".into(), saved_embedding);
    }
}
#[cfg(test)]
mod audio_fine_acceptance_tests {
    use super::*;
    use poem_memory::memos_mem_read::MemReadServices;
    use serde_json::json;
    #[test]
    fn audio_transcription_extraction_embedding_and_sqlite_commit() {
        let (audio_api, audio_server) =
            crate::multimodal::memory_audio_test_server(r#"{"text":"user likes tea"}"#);
        let (model_api, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![(
                200,
                json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"User likes tea\",\"key\":\"tea\"}],\"summary\":\"tea\"}"}}]}),
            )],
            vec![(200, json!({"data":[{"index":0,"embedding":[1.,0.]}]}))],
        );
        let embedding = model_api.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &model_api, "memory-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("audio-fine").unwrap();
        let cube = memory::memory_workspace_id(dir.path());
        use base64::Engine;
        let wave = [
            82, 73, 70, 70, 38, 0, 0, 0, 87, 65, 86, 69, 102, 109, 116, 32, 16, 0, 0, 0, 1, 0, 1,
            0, 64, 31, 0, 0, 128, 62, 0, 0, 2, 0, 16, 0, 100, 97, 116, 97, 2, 0, 0, 0, 0, 0,
        ];
        let part = json!({"type":"input_audio","input_audio":{"data":base64::engine::general_purpose::STANDARD.encode(wave),"format":"wav"}});
        let source=memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,"audio","[input_audio]","test",None,json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"input_audio","role":"user","content":"[input_audio]","content_part":part}]})).unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"memory-model","api_key":"key","api_base":model_api,"rate_limit":{"enabled":false}}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embed-key","base_url":embedding,"model_name_or_path":"actual-embed","embedding_dims":2}},"chunker":{"backend":"markdown","config":{"save_rawfile":false}},"remove_prompt_example":true}}));
        let task:ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","content":serde_json::to_string(&vec![source.id.clone()]).unwrap()})).unwrap();
        let mut services = CanonicalReaderServices::new(context.clone());
        services.audio_profiles = Some(vec![
            json!({"id":"audio","kind":"audio","model":"whisper-test","api_key":"audio-key","base_url":audio_api}),
        ]);
        let original = vec![services.get(&task, &source.id).unwrap().unwrap()];
        let settings = services.settings(&task).unwrap();
        let enhanced = services.fine_transfer(&task, &original).unwrap();
        let plan = poem_memory::memos_mem_read::prepare_read_plan(
            &task,
            &original,
            enhanced,
            settings.save_rawfile,
            settings.version_switch,
            settings.reorganize,
        )
        .unwrap();
        services.commit(&task, &plan).unwrap();
        let records = memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].value, "User likes tea");
        assert_eq!(records[0].embedding_model.as_deref(), Some("actual-embed"));
        assert_eq!(
            poem_memory::memos_multimodal_dispatch::rebuild(&records[0].metadata["sources"][0])
                .unwrap(),
            part
        );
        assert!(
            records[0].metadata["sources"][0]["transcript"]
                .as_str()
                .unwrap()
                .contains("user likes tea")
        );
        let model_request = model_server.join().unwrap();
        assert!(model_request.contains("user likes tea"));
        assert!(!model_request.contains("UklGR"));
        audio_server.join().unwrap();
        assert_eq!(
            model_request
                .lines()
                .filter(|line| line.starts_with("POST "))
                .count(),
            2
        );
    }
}
#[cfg(test)]
mod audio_failure_acceptance_tests {
    use super::*;
    use poem_memory::memos_mem_read::MemReadServices;
    use serde_json::json;
    #[test]
    fn audio_error_preserves_original_and_prevents_extraction_calls() {
        // 这个测试断言的是中文文案（"失败状态"），测试进程默认是英文，所以这里显式声明语言。
        // 转写错误是在其它线程里生成的，线程局部的 scoped_language 管不到，所以用进程全局设置并在结束时恢复。
        struct RestoreLanguage(poem_i18n::Locale);
        impl Drop for RestoreLanguage {
            fn drop(&mut self) {
                poem_i18n::set_language(self.0);
            }
        }
        let _restore = RestoreLanguage(poem_i18n::get_language());
        poem_i18n::set_language(poem_i18n::Locale::Zh);
        let (audio_api, audio_server) = crate::multimodal::memory_audio_test_server(
            r#"{"text":"false success","error":{"message":"failed"}}"#,
        );
        let model_api = "http://127.0.0.1:1/v1";
        let embedding = "http://127.0.0.1:2/v1";
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, model_api, "memory-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("audio-fine").unwrap();
        let cube = memory::memory_workspace_id(dir.path());
        use base64::Engine;
        let wave = [
            82, 73, 70, 70, 38, 0, 0, 0, 87, 65, 86, 69, 102, 109, 116, 32, 16, 0, 0, 0, 1, 0, 1,
            0, 64, 31, 0, 0, 128, 62, 0, 0, 2, 0, 16, 0, 100, 97, 116, 97, 2, 0, 0, 0, 0, 0,
        ];
        let part = json!({"type":"input_audio","input_audio":{"data":base64::engine::general_purpose::STANDARD.encode(wave),"format":"wav"}});
        let source=memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,"audio","[input_audio]","test",None,json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"input_audio","role":"user","content":"[input_audio]","content_part":part}]})).unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"memory-model","api_key":"key","api_base":model_api,"rate_limit":{"enabled":false}}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embed-key","base_url":embedding,"model_name_or_path":"actual-embed","embedding_dims":2}},"chunker":{"backend":"markdown","config":{"save_rawfile":false}},"remove_prompt_example":true}}));
        let task:ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","content":serde_json::to_string(&vec![source.id.clone()]).unwrap()})).unwrap();
        let mut services = CanonicalReaderServices::new(context.clone());
        services.audio_profiles = Some(vec![
            json!({"id":"audio","kind":"audio","model":"whisper-test","api_key":"audio-key","base_url":audio_api}),
        ]);
        let original = vec![services.get(&task, &source.id).unwrap().unwrap()];
        let error = services.fine_transfer(&task, &original).unwrap_err();
        assert!(error.contains("失败状态"), "{error}");
        assert!(services.identities.lock().unwrap().is_empty());
        let records = memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].id, source.id);
        assert_eq!(records[0].value, "[input_audio]");
        assert_eq!(records[0].metadata["sources"], source.metadata["sources"]);
        audio_server.join().unwrap();
    }
}

/// Stage source-filtered preferences through shared configured model/embedding APIs.
pub fn extract_fast_memory_preferences(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    items: &[TextualMemoryItem],
    user_context: Option<&poem_memory::memos_scheduler::UserContext>,
    enabled: bool,
) -> Result<Vec<TextualMemoryItem>, String> {
    if !enabled || items.is_empty() {
        return Ok(Vec::new());
    }
    if !context.allow_write {
        return Err("preference processing requires write access".into());
    }
    if memory::memory_mode(context).map_err(|error| error.to_string())? != "memos" {
        return Err("preference processing requires memos mode".into());
    }
    let access = memory::memory_access_context(context, session);
    let path = memory::persistent_memory_database_path(context);
    let check = access.clone();
    let cube = access.workspace_id.clone();
    memory::run_memory_async(
        async move {
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            if !store.memos_cube_access(&check, &cube).await? {
                return Err(poem_db::DatabaseError::InvalidInput(
                    "preference processor cube access denied".into(),
                ));
            }
            Ok(())
        },
        context.timeout,
    )
    .map_err(|error| error.to_string())?;
    for item in items {
        if item.metadata["user_id"]
            .as_str()
            .is_some_and(|user| Some(user) != access.user_id.as_deref())
            || item.metadata["mem_cube_id"]
                .as_str()
                .is_some_and(|cube| cube != access.workspace_id)
        {
            return Err("preference processor source ownership mismatch".into());
        }
    }
    let binding = crate::memos_reader_factory::bind(context)?;
    let provider = crate::memos_reader_factory::preference_provider(&binding, session)?;
    let client = crate::memos_reader_factory::embedding_client(&binding)?;
    let primary_version = if client.is_local() {
        String::new()
    } else {
        let config = memory::embedding_config(&binding.context)
            .map_err(|error| error.to_string())?
            .ok_or("preference embedding config missing")?;
        memory::embedding_client(&binding.context, &config)
            .map_err(|error| error.to_string())?
            .1
    };
    let embed = |text: &str| {
        let batch = client
            .embed(&[text.to_owned()])
            .map_err(|reason| poem_memory::SideQueryError::RequestFailed { reason })?;
        let vector = batch.vectors.into_iter().next().ok_or_else(|| {
            poem_memory::SideQueryError::ParseFailed {
                reason: "preference embedding response empty".into(),
            }
        })?;
        let version = if batch.used_backup && !batch.version.is_empty() {
            batch.version.clone()
        } else if batch.used_backup {
            return Err(poem_memory::SideQueryError::RequestFailed {
                reason: "backup embedding identity is missing".into(),
            });
        } else if client.is_local() {
            batch.version.clone()
        } else {
            primary_version.clone()
        };
        Ok((
            vector,
            Some(serde_json::json!({"model":batch.model,"version":version})),
        ))
    };
    let info = serde_json::json!({"user_id":access.user_id,"session_id":session.as_str(),"mem_cube_id":access.workspace_id});
    let mut memories = poem_memory::memos_preference_processor::process_with_embedding(
        items,
        &info,
        user_context,
        true,
        provider.as_ref(),
        &embed,
    )
    .map_err(|error| error.to_string())?;
    for memory in &mut memories {
        memory.metadata["mem_cube_id"] = serde_json::json!(access.workspace_id);
    }
    Ok(memories)
}
#[cfg(test)]
mod preference_processor_http_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn configured_preference_model_receives_only_filtered_user_sources() {
        let response = json!({"choices":[{"message":{"content":"[{\"explicit_preference\":\"tea\",\"implicit_preference\":\"tea\",\"context_summary\":\"tea preference\"}]"}}]});
        let (model_api, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![(200, response.clone()), (200, response)],
            vec![
                (200, json!({"data":[{"index":0,"embedding":[1.,0.]}]})),
                (200, json!({"data":[{"index":0,"embedding":[0.,1.]}]})),
            ],
        );
        let embedding = model_api.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(
            &mut context,
            &model_api,
            "preference-model",
        );
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("filtered-pref").unwrap();
        let cube = memory::memory_workspace_id(dir.path());
        memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "bootstrap",
            "authorized",
            "test",
            None,
            json!({"mem_cube_id":cube}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"unused","api_key":"key","api_base":"http://127.0.0.1:1/v1","rate_limit":{"enabled":false}}},"preference_extractor_llm":{"backend":"openai","config":{"model_name_or_path":"preference-model","api_key":"pref-key","api_base":model_api,"rate_limit":{"enabled":false}}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embed-key","base_url":embedding,"model_name_or_path":"actual-embed","embedding_dims":2}},"chunker":{"backend":"markdown","config":{}}}}));
        let mut item = TextualMemoryItem::new("combined should not leak");
        item.metadata = json!({"user_id":"root","mem_cube_id":cube,"sources":[{"role":"user","content":"## 用户消息：喜欢茶"},{"role":"assistant","content":"invented preference"}]});
        let items =
            extract_fast_memory_preferences(&context, &session, &[item], None, true).unwrap();
        assert_eq!(items.len(), 2);
        assert!(
            items.iter().all(
                |item| item.metadata["embedding_identity"]["model"] == "actual-embed"
                    && item.metadata["sources"].as_array().unwrap().len() == 1
            )
        );
        let request = model_server.join().unwrap();
        assert!(request.contains("preference-model"));
        assert!(request.contains("喜欢茶"));
        assert!(!request.contains("invented preference"));
        assert_eq!(
            request
                .lines()
                .filter(|line| line.starts_with("POST "))
                .count(),
            4
        );
    }
}
/// Extract and atomically persist native source-filtered preferences with actual provenance.
pub fn ingest_fast_memory_preferences(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    items: &[TextualMemoryItem],
    user_context: Option<&poem_memory::memos_scheduler::UserContext>,
    enabled: bool,
) -> Result<Vec<String>, String> {
    let memories = extract_fast_memory_preferences(context, session, items, user_context, enabled)?;
    if memories.is_empty() {
        return Ok(Vec::new());
    }
    let access = memory::memory_access_context(context, session);
    let cube = access.workspace_id.clone();
    let mut entries = Vec::new();
    for item in memories {
        let kind = item.metadata["preference_type"]
            .as_str()
            .ok_or("preference kind missing")?;
        if !matches!(kind, "explicit_preference" | "implicit_preference") {
            return Err("invalid preference kind".into());
        }
        let mut entry = poem_db::MemoryEntry::new(
            session.clone(),
            poem_db::MemoryScope::Session,
            format!("preference:{}", item.id),
            item.memory,
        )
        .with_ownership(
            cube.clone(),
            access.user_id.clone(),
            access.agent_id.clone(),
        )
        .with_source("preference");
        entry.id = item.id;
        entry.metadata = item.metadata;
        if entry
            .metadata
            .get("embedding")
            .is_some_and(|vector| !vector.is_null())
        {
            let vector: Vec<f64> = serde_json::from_value(entry.metadata["embedding"].clone())
                .map_err(|_| "preference vector invalid")?;
            let identity = &entry.metadata["embedding_identity"];
            let model = identity["model"]
                .as_str()
                .ok_or("preference model identity missing")?
                .to_owned();
            let version = identity["version"]
                .as_str()
                .ok_or("preference version identity missing")?
                .to_owned();
            entry = entry.with_embedding(
                &model,
                &version,
                u32::try_from(vector.len()).map_err(|_| "preference dimension overflow")?,
                false,
            );
            entry.metadata["embedding_model"] = serde_json::json!(model);
            entry.metadata["embedding_version"] = serde_json::json!(version);
        }
        entry.metadata["version"] = serde_json::json!(1);
        entry.metadata["history"] = serde_json::json!([]);
        entry.metadata["updated_at"] = serde_json::json!(chrono::Utc::now().to_rfc3339());
        entry.metadata["mem_cube_id"] = serde_json::json!(cube);
        entry
            .metadata
            .as_object_mut()
            .ok_or("preference metadata missing")?
            .remove("embedding_identity");
        entries.push(entry);
    }
    let ids = entries
        .iter()
        .map(|entry| entry.id.clone())
        .collect::<Vec<_>>();
    let task:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":access.user_id,"mem_cube_id":cube,"session_id":session.as_str(),"label":"add","content":serde_json::to_string(&ids).map_err(|error|error.to_string())?,"info":{"trigger_source":"Preference"},"user_context":user_context})).map_err(|error|error.to_string())?;
    task.validate()?;
    let tasks = vec![serde_json::to_value(&task).map_err(|error| error.to_string())?];
    let log = poem_db::sqlite_async::MutationLogContext {
        task_id: task.task_id.clone(),
        trigger_source: "Preference".into(),
    };
    let path = memory::persistent_memory_database_path(context);
    let workspace = context.workspace_root.clone();
    let session = session.clone();
    memory::run_memory_async(
        async move {
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            store.ensure_session(&session, &workspace).await?;
            store
                .mutate_memory_batch_with_graph_context(
                    &access,
                    &entries,
                    &[],
                    None,
                    Some(&cube),
                    &tasks,
                    &[],
                    true,
                    Some(&log),
                )
                .await
        },
        context.timeout,
    )
    .map_err(|error| error.to_string())?;
    Ok(ids)
}
#[cfg(test)]
mod preference_processor_commit_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn filtered_preference_api_results_commit_actual_models_and_sources() {
        let response = json!({"choices":[{"message":{"content":"[{\"explicit_preference\":\"tea\",\"implicit_preference\":\"tea\",\"context_summary\":\"tea preference\"}]"}}]});
        let (model_api, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![(200, response.clone()), (200, response)],
            vec![
                (200, json!({"data":[{"index":0,"embedding":[1.,0.]}]})),
                (200, json!({"data":[{"index":0,"embedding":[0.,1.]}]})),
            ],
        );
        let embedding = model_api.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(
            &mut context,
            &model_api,
            "preference-model",
        );
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("filtered-pref").unwrap();
        let cube = memory::memory_workspace_id(dir.path());
        memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "bootstrap",
            "authorized",
            "test",
            None,
            json!({"mem_cube_id":cube}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"unused","api_key":"key","api_base":"http://127.0.0.1:1/v1","rate_limit":{"enabled":false}}},"preference_extractor_llm":{"backend":"openai","config":{"model_name_or_path":"preference-model","api_key":"pref-key","api_base":model_api,"rate_limit":{"enabled":false}}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embed-key","base_url":embedding,"model_name_or_path":"actual-embed","embedding_dims":2}},"chunker":{"backend":"markdown","config":{}}}}));
        let mut item = TextualMemoryItem::new("combined should not leak");
        item.metadata = json!({"user_id":"root","mem_cube_id":cube,"sources":[{"role":"user","content":"## 用户消息：喜欢茶"},{"role":"assistant","content":"invented preference"}]});
        let ids = ingest_fast_memory_preferences(&context, &session, &[item], None, true).unwrap();
        assert_eq!(ids.len(), 2);
        let entries = memory::list_persistent_memories(&context, &session).unwrap();
        let saved = entries
            .iter()
            .filter(|entry| ids.contains(&entry.id))
            .collect::<Vec<_>>();
        assert_eq!(saved.len(), 2);
        assert!(saved.iter().all(
            |entry| entry.embedding_model.as_deref() == Some("actual-embed")
                && entry.metadata["sources"].as_array().unwrap().len() == 1
                && entry.metadata.get("embedding_identity").is_none()
        ));
        assert!(
            saved
                .iter()
                .any(|entry| entry.metadata["preference_type"] == "explicit_preference")
        );
        assert!(
            saved
                .iter()
                .any(|entry| entry.metadata["preference_type"] == "implicit_preference")
        );
        let access = memory::memory_access_context(&context, &session);
        let services = crate::memos_scheduler_runtime::SqliteAddServices::new(
            memory::persistent_memory_database_path(&context),
            access,
            cube.clone(),
            context.timeout,
        )
        .unwrap();
        let mut handlers = std::collections::BTreeMap::<
            String,
            std::sync::Arc<dyn poem_memory::memos_dispatcher::MessageHandler>,
        >::new();
        handlers.insert(
            "add".into(),
            std::sync::Arc::new(poem_memory::memos_add_handler::AddMessageHandler::new(
                std::sync::Arc::new(services),
            )),
        );
        let queue = crate::memos_scheduler_runtime::DurableSchedulerQueue::new(
            context.clone(),
            session.clone(),
        );
        let outcomes = queue.dispatch_registered(30, 10, &handlers).unwrap();
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes.iter().all(|outcome| outcome.error.is_none()));
        let after = memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(
            after.iter().filter(|entry| ids.contains(&entry.id)).count(),
            2
        );
        let request = model_server.join().unwrap();
        assert!(request.contains("preference-model"));
        assert!(request.contains("喜欢茶"));
        assert!(!request.contains("invented preference"));
        assert_eq!(
            request
                .lines()
                .filter(|line| line.starts_with("POST "))
                .count(),
            4
        );
    }
}

pub fn source_preferences_enabled(context: &CliContext) -> Result<bool, String> {
    match context
        .runtime_config
        .project
        .legacy_extra
        .get("memorySourcePreferences")
    {
        None => Ok(false),
        Some(serde_json::Value::Bool(enabled)) => Ok(*enabled),
        _ => Err("memorySourcePreferences must be boolean".into()),
    }
}
#[cfg(test)]
mod auto_source_preference_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn enabled_source_preferences_commit_one_atomic_batch_and_partition_tasks() {
        let response = json!({"choices":[{"message":{"content":json!([{"explicit_preference":" ","implicit_preference":" ","context_summary":"skip summary"},{"explicit_preference":" tea ","implicit_preference":" tea ","context_summary":" tea preference "}]).to_string()}}]});
        let (model_api, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![(200, response.clone()), (200, response)],
            vec![
                (200, json!({"data":[{"index":0,"embedding":[1.,0.]}]})),
                (200, json!({"data":[{"index":0,"embedding":[0.,1.]}]})),
                (200, json!({"data":[{"index":0,"embedding":[1.,1.]}]})),
            ],
        );
        let embedding = model_api.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(
            &mut context,
            &model_api,
            "preference-model",
        );
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("filtered-pref").unwrap();
        let cube = memory::memory_workspace_id(dir.path());
        memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "bootstrap",
            "authorized",
            "test",
            None,
            json!({"mem_cube_id":cube}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"unused","api_key":"key","api_base":"http://127.0.0.1:1/v1","rate_limit":{"enabled":false}}},"preference_extractor_llm":{"backend":"openai","config":{"model_name_or_path":"preference-model","api_key":"pref-key","api_base":model_api,"rate_limit":{"enabled":false}}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embed-key","base_url":embedding,"model_name_or_path":"actual-embed","embedding_dims":2}},"chunker":{"backend":"markdown","config":{}}}}));
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memorySourcePreferences".into(), json!(true));
        let ids = ingest_multimodal_fast(
            &context,
            &session,
            &json!({"role":"user","content":"I prefer tea"}),
            None,
        )
        .unwrap();
        assert_eq!(ids.len(), 3);
        let requests = model_server.join().unwrap();
        assert_eq!(
            requests
                .lines()
                .filter(|line| line.starts_with("POST "))
                .count(),
            5
        );
        assert!(!requests.contains("skip summary"));
        let records = memory::list_persistent_memories(&context, &session).unwrap();
        let imported = records
            .iter()
            .filter(|entry| ids.contains(&entry.id))
            .collect::<Vec<_>>();
        assert_eq!(imported.len(), 3);
        assert_eq!(
            imported
                .iter()
                .filter(|entry| entry.source == "preference")
                .count(),
            2
        );
        assert!(
            imported
                .iter()
                .all(|entry| entry.embedding_model.as_deref() == Some("actual-embed"))
        );
        assert!(
            imported
                .iter()
                .filter(|entry| entry.source == "preference")
                .all(|entry| entry.value == "tea preference"
                    && entry.metadata["preference"] == "tea"
                    && entry.metadata["created_at"].is_string()
                    && entry.metadata["reasoning"] == ""
                    && entry
                        .metadata
                        .get("internal_info")
                        .is_some_and(serde_json::Value::is_null)
                    && entry
                        .metadata
                        .get("is_fast")
                        .is_some_and(serde_json::Value::is_null)
                    && entry.metadata["file_ids"] == json!([]))
        );
        let fast = imported
            .iter()
            .find(|entry| entry.source == "multimodal_fast")
            .unwrap()
            .id
            .clone();
        let access = memory::memory_access_context(&context, &session);
        let path = memory::persistent_memory_database_path(&context);
        memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                let tasks = store
                    .claim_scheduler_tasks_for_labels(
                        &access,
                        "root",
                        &cube,
                        "verify",
                        chrono::Utc::now().timestamp(),
                        30,
                        10,
                        Some(&["mem_read".into(), "add".into()]),
                    )
                    .await?;
                assert_eq!(tasks.len(), 2);
                for task in tasks {
                    let task: ScheduleMessageItem = serde_json::from_value(task).unwrap();
                    let task_ids: Vec<String> = serde_json::from_str(&task.content).unwrap();
                    if task.label == "mem_read" {
                        assert_eq!(task_ids, vec![fast.clone()]);
                    } else {
                        assert_eq!(task.label, "add");
                        assert_eq!(task_ids.len(), 2);
                        assert!(!task_ids.contains(&fast));
                    }
                }
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
    }
}

#[cfg(test)]
mod auto_source_preference_failure_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn failed_preference_response_leaves_no_fast_records_or_tasks() {
        let response = json!({"choices":[{"message":{"content":"invalid preference json"}}]});
        let (model_api, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![(200, response.clone()), (200, response)],
            vec![(200, json!({"data":[{"index":0,"embedding":[1.,0.]}]}))],
        );
        let embedding = model_api.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        crate::memos_openai_runtime::tests::select_api(
            &mut context,
            &model_api,
            "preference-model",
        );
        let session = poem_protocol::SessionId::new("filtered-pref").unwrap();
        let cube = memory::memory_workspace_id(dir.path());
        memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "bootstrap",
            "authorized",
            "test",
            None,
            json!({"mem_cube_id":cube}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"unused","api_key":"key","api_base":"http://127.0.0.1:1/v1","rate_limit":{"enabled":false}}},"preference_extractor_llm":{"backend":"openai","config":{"model_name_or_path":"preference-model","api_key":"pref-key","api_base":model_api,"rate_limit":{"enabled":false}}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embed-key","base_url":embedding,"model_name_or_path":"actual-embed","embedding_dims":2}},"chunker":{"backend":"markdown","config":{}}}}));

        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memorySourcePreferences".into(), json!(true));
        let error = ingest_multimodal_fast(
            &context,
            &session,
            &json!({"role":"user","content":"I prefer tea"}),
            None,
        )
        .unwrap_err();
        assert!(!error.is_empty());
        model_server.join().unwrap();
        let records = memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].key, "bootstrap");
        let access = memory::memory_access_context(&context, &session);
        let path = memory::persistent_memory_database_path(&context);
        memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                let tasks = store
                    .claim_scheduler_tasks_for_labels(
                        &access,
                        "root",
                        &cube,
                        "verify",
                        chrono::Utc::now().timestamp(),
                        30,
                        10,
                        Some(&["mem_read".into(), "add".into()]),
                    )
                    .await?;
                assert!(tasks.is_empty());
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
    }
}

/// Stage configured synchronous chat extraction before one canonical transaction.
pub fn ingest_chat_fine(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    messages: &serde_json::Value,
) -> Result<Vec<String>, String> {
    use serde_json::json;
    if !context.allow_write {
        return Err("chat extraction requires write access".into());
    }
    if memory::memory_mode(context).map_err(|error| error.to_string())? != "memos" {
        return Err("chat extraction requires memos mode".into());
    }
    let list = messages
        .as_array()
        .ok_or("chat input must be a message or scene array")?;
    let scenes = if list.iter().all(serde_json::Value::is_object) {
        json!([messages])
    } else {
        messages.clone()
    };
    struct NoFiles;
    impl poem_memory::memos_scene::SceneFileParser for NoFiles {
        fn parse_local_if_present(&self, _: &str) -> Result<Option<String>, String> {
            Err("chat input cannot read files".into())
        }
    }
    let scenes = json!(poem_memory::memos_scene::coerce_scene_data(
        &scenes,
        "chat",
        &chrono::Utc::now().to_rfc3339(),
        &NoFiles
    )?);
    let access = memory::memory_access_context(context, session);
    if access.user_id.is_none() {
        return Err("chat reader requires authenticated user".into());
    }
    let cube = access.workspace_id.clone();
    let check = access.clone();
    let check_cube = cube.clone();
    let path = memory::persistent_memory_database_path(context);
    memory::run_memory_async(
        async move {
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            if !store.memos_cube_access(&check, &check_cube).await? {
                return Err(poem_db::DatabaseError::InvalidInput(
                    "chat reader cube access denied".into(),
                ));
            }
            Ok(())
        },
        context.timeout,
    )
    .map_err(|error| error.to_string())?;
    let binding = crate::memos_reader_factory::bind(context)?;
    let client = crate::memos_reader_factory::embedding_client(&binding)?;
    let primary_version = if client.is_local() {
        String::new()
    } else {
        let config = memory::embedding_config(&binding.context)
            .map_err(|error| error.to_string())?
            .ok_or("chat embedding configuration missing")?;
        memory::embedding_client(&binding.context, &config)
            .map_err(|error| error.to_string())?
            .1
    };
    let embed = |text: &str| {
        let batch = client
            .embed(&[text.to_owned()])
            .map_err(|reason| poem_memory::SideQueryError::RequestFailed { reason })?;
        let version = if batch.used_backup && !batch.version.is_empty() {
            batch.version.clone()
        } else if batch.used_backup {
            return Err(poem_memory::SideQueryError::RequestFailed {
                reason: "backup embedding identity is missing".into(),
            });
        } else if client.is_local() {
            batch.version.clone()
        } else {
            primary_version.clone()
        };
        Ok((
            batch.vectors[0].clone(),
            Some(json!({"model":batch.model,"version":version})),
        ))
    };
    let info = json!({"user_id":access.user_id,"session_id":session.as_str(),"mem_cube_id":cube});
    let groups = crate::memos_reader_factory::read_chat_scene_with_embedding(
        &binding,
        session,
        &scenes,
        &info,
        None,
        crate::memos_reader_factory::ChatReadMode::Fine,
        None,
        None,
        &embed,
    )?;
    let mut entries = Vec::new();
    for item in groups.into_iter().flatten() {
        let mut entry = poem_db::MemoryEntry::new(
            session.clone(),
            poem_db::MemoryScope::Project,
            format!("chat:{}", item.id),
            item.memory,
        )
        .with_ownership(
            cube.clone(),
            access.user_id.clone(),
            access.agent_id.clone(),
        )
        .with_source("chat_fine");
        entry.id = item.id;
        entry.metadata = item.metadata;
        entry.metadata["mem_cube_id"] = json!(cube);
        let model = entry.metadata["embedding_identity"]["model"]
            .as_str()
            .ok_or("chat embedding model identity missing")?
            .to_owned();
        let version = entry.metadata["embedding_identity"]["version"]
            .as_str()
            .ok_or("chat embedding version missing")?
            .to_owned();
        let vector: Vec<f64> = serde_json::from_value(entry.metadata["embedding"].clone())
            .map_err(|_| "chat vector invalid")?;
        if vector.is_empty() || vector.iter().any(|number| !number.is_finite()) {
            return Err("chat vector must be finite and nonempty".into());
        }
        let dimension =
            u32::try_from(vector.len()).map_err(|_| "chat vector dimension overflow")?;
        entry = entry.with_embedding(&model, &version, dimension, false);
        entry.metadata["embedding_model"] = json!(model);
        entry.metadata["embedding_version"] = json!(version);
        entry
            .metadata
            .as_object_mut()
            .ok_or("chat metadata must be object")?
            .remove("embedding_identity");
        entries.push(entry);
    }
    let ids = entries
        .iter()
        .map(|entry| entry.id.clone())
        .collect::<Vec<_>>();
    if ids.is_empty() {
        return Ok(ids);
    }
    let task:ScheduleMessageItem=serde_json::from_value(json!({"user_id":access.user_id,"mem_cube_id":cube,"session_id":session.as_str(),"label":"add","content":serde_json::to_string(&ids).map_err(|error|error.to_string())?,"info":{"trigger_source":"Chat"}})).map_err(|error|error.to_string())?;
    task.validate()?;
    let tasks = vec![serde_json::to_value(&task).map_err(|error| error.to_string())?];
    let log = poem_db::sqlite_async::MutationLogContext {
        task_id: task.task_id,
        trigger_source: "Chat".into(),
    };
    let path = memory::persistent_memory_database_path(context);
    let workspace = context.workspace_root.clone();
    let session = session.clone();
    memory::run_memory_async(
        async move {
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            store.ensure_session(&session, &workspace).await?;
            store
                .mutate_memory_batch_with_graph_context(
                    &access,
                    &entries,
                    &[],
                    None,
                    Some(&cube),
                    &tasks,
                    &[],
                    true,
                    Some(&log),
                )
                .await
        },
        context.timeout,
    )
    .map_err(|error| error.to_string())?;
    Ok(ids)
}

#[cfg(test)]
mod chat_command_acceptance_tests {
    use super::*;
    use serde_json::json;
    fn run(fail: bool, backend: &str) {
        let response = |value: &str| json!({"choices":[{"message":{"content":json!({"memory list":[{"value":value,"key":value}],"summary":"summary"}).to_string()}}]});
        let embedding_response = json!({"data":[{"index":0,"embedding":[1.,0.]}]});
        let (model_api, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![
                (200, response("first fact")),
                (
                    200,
                    if fail {
                        json!({"choices":[{"message":{"content":"invalid JSON"}}]})
                    } else {
                        response("second fact")
                    },
                ),
            ],
            if fail {
                vec![(200, embedding_response)]
            } else {
                vec![(200, embedding_response.clone()), (200, embedding_response)]
            },
        );
        let embedding_api = model_api.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_owned());
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        crate::memos_openai_runtime::tests::select_api(
            &mut context,
            &model_api,
            "configured-reader",
        );
        let session = poem_protocol::SessionId::new("chat-command").unwrap();
        context
            .config
            .insert("currentSessionId".into(), session.as_str().into());
        let cube = memory::memory_workspace_id(dir.path());
        memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "bootstrap",
            "authorized",
            "test",
            None,
            json!({"mem_cube_id":cube}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":backend,"config":{"llm":{"backend":"openai","config":{"model_name_or_path":"chat-reader","api_key":"fixture-key","api_base":model_api,"rate_limit":{"enabled":false}}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"fixture-key","base_url":embedding_api,"model_name_or_path":"actual-embed","embedding_dims":2}},"chunker":{"backend":"markdown","config":{}},"chat_window_max_tokens":8,"chat_chunker":{"backend":"ignored","config":{"chunk_type":"default","chunk_session":3,"chunk_overlap":0}},"remove_prompt_example":true}}));
        let messages = json!([{"role":"user","content":"I drink green tea every morning before I go to work."},{"role":"assistant","content":"You enjoy tea before work."}]);
        let result = memory::render_memory_extract(&context, &format!("--chat-json {messages}"));
        model_server.join().unwrap();
        let records = memory::list_persistent_memories(&context, &session).unwrap();
        let imported = records
            .iter()
            .filter(|entry| entry.source == "chat_fine")
            .collect::<Vec<_>>();
        if fail {
            assert!(result.is_err());
            assert_eq!(records.len(), 1);
        } else {
            let result: serde_json::Value = serde_json::from_str(&result.unwrap()).unwrap();
            assert_eq!(result["saved"], 2);
            assert_eq!(result["fine_read"], "completed");
            assert_eq!(imported.len(), 2);
            assert!(imported.iter().all(|entry| entry.embedding_model.as_deref()
                == Some("actual-embed")
                && entry.metadata.get("embedding_identity").is_none()
                && entry.metadata["sources"].is_array()));
            assert!(imported.iter().any(|entry| entry.value == "first fact"));
            assert!(imported.iter().any(|entry| entry.value == "second fact"));
        }
        let path = memory::persistent_memory_database_path(&context);
        let access = memory::memory_access_context(&context, &session);
        memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                let tasks = store
                    .claim_scheduler_tasks_for_labels(
                        &access,
                        "root",
                        &cube,
                        "verify",
                        chrono::Utc::now().timestamp(),
                        30,
                        10,
                        Some(&["add".into()]),
                    )
                    .await?;
                assert_eq!(tasks.len(), if fail { 0 } else { 1 });
                if !fail {
                    let ids: Vec<String> =
                        serde_json::from_str(tasks[0]["content"].as_str().unwrap()).unwrap();
                    assert_eq!(ids.len(), 2);
                }
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
    }
    #[test]
    fn shared_chat_command_stores_configured_windows_and_real_vectors() {
        run(false, "simple_struct");
    }
    #[test]
    fn strategy_chat_command_stores_real_vectors() {
        run(false, "strategy_struct");
    }
    #[test]
    fn strategy_later_window_failure_is_atomic() {
        run(true, "strategy_struct");
    }
    #[test]
    fn later_chat_window_failure_leaves_no_records_or_tasks() {
        run(true, "simple_struct");
    }
}
