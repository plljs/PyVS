//! MultiModalStruct's four fine branches followed by per-source media transfer.
//! Returns staged records; the caller owns the final authorized memory commit.
use crate::memos_reader_factory::ReaderBinding;
use poem_i18n::t;
use poem_memory::{
    SideQueryError, SideQueryProvider, memos::TextualMemoryItem, memos_scheduler::UserContext,
};
use serde_json::{Value, json};
pub type Embed<'a> = dyn Fn(&str) -> Result<(Vec<f64>, Option<Value>), SideQueryError> + Sync + 'a;
pub struct Options<'a> {
    pub is_upload_skill: bool,
    pub complete_skill_memory: bool,
    pub rewrite_skill_query: bool,
    pub history: &'a [Value],
    pub preferences_enabled: bool,
}
impl Default for Options<'_> {
    fn default() -> Self {
        Self {
            is_upload_skill: false,
            complete_skill_memory: true,
            rewrite_skill_query: true,
            history: &[],
            preferences_enabled: std::env::var("ENABLE_PREFERENCE_MEMORY")
                .is_ok_and(|value| value.to_lowercase() == "true"),
        }
    }
}
struct Model(std::sync::Arc<crate::memos_llm_factory::ModelLlm>);
impl SideQueryProvider for Model {
    fn query(&self, system: &str, user: &str) -> Result<String, SideQueryError> {
        let mut messages = Vec::new();
        if !system.is_empty() {
            messages.push(json!({"role":"system","content":system}));
        }
        messages.push(json!({"role":"user","content":user}));
        match self
            .0
            .generate_for_operation("memory_extract", &json!(messages), &Default::default())
            .map_err(|reason| SideQueryError::RequestFailed { reason })?
        {
            poem_memory::memos_openai::Completion::Text(text) => Ok(text),
            _ => Err(SideQueryError::ParseFailed {
                reason: t("cli.multimodalPipeline.skillExtractionRequiresText"),
            }),
        }
    }
}
fn file_url_only(item: &TextualMemoryItem) -> bool {
    item.metadata["sources"].as_array().is_some_and(|sources| {
        !sources.is_empty()
            && sources.iter().all(|source| {
                source["type"] == "file"
                    && poem_memory::memos_source_filter::truthy(&source["file_info"])
            })
    })
}
fn check_access(
    binding: &ReaderBinding,
    session: &poem_protocol::SessionId,
    info: &Value,
) -> Result<(String, String, String), String> {
    let context = &binding.context;
    if !context.allow_write {
        return Err(t("cli.multimodalPipeline.fineRequiresWriteAccess"));
    }
    let access = crate::memory::memory_access_context(context, session);
    let user = access
        .user_id
        .as_deref()
        .ok_or_else(|| t("cli.multimodalPipeline.fineRequiresAuthenticatedUser"))?;
    let scope = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryCubeScope");
    let cube = scope
        .and_then(|scope| scope["mem_cube_id"].as_str())
        .unwrap_or(&access.workspace_id)
        .to_owned();
    if info["user_id"].as_str() != Some(user)
        || info["session_id"].as_str() != Some(session.as_str())
        || info
            .get("mem_cube_id")
            .is_some_and(|value| value.as_str() != Some(&cube))
        || scope.is_some_and(|scope| scope["user_id"].as_str() != Some(user))
    {
        return Err(t("cli.multimodalPipeline.fineIdentityMismatch"));
    }
    let path = crate::memory::persistent_memory_database_path(context);
    let check = access.clone();
    let check_cube = cube.clone();
    crate::memory::run_memory_async(
        async move {
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            if !store.memos_cube_access(&check, &check_cube).await? {
                return Err(poem_db::DatabaseError::InvalidInput(t(
                    "cli.multimodalPipeline.fineCubeAccessDenied",
                )));
            }
            Ok(())
        },
        context.timeout,
    )
    .map_err(|error| error.to_string())?;
    Ok((access.workspace_id.clone(), cube, user.to_owned()))
}
/// Only trusted publication code can register deletion actions. Model metadata
/// and caller supplied URLs never authorize compensation.
#[derive(Default)]
pub(crate) struct PublicationBatch(std::sync::Mutex<Vec<PublicationAction>>);
struct PublicationAction {
    cleanup: Box<dyn FnOnce() -> Result<(), String> + Send>,
    retain: Option<Box<dyn Fn() -> Result<(), String> + Send>>,
}
impl PublicationBatch {
    #[cfg(test)]
    pub(crate) fn register(&self, action: impl FnOnce() -> Result<(), String> + Send + 'static) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(PublicationAction {
                cleanup: Box::new(action),
                retain: None,
            });
    }
    fn register_journal(
        &self,
        cleanup: impl FnOnce() -> Result<(), String> + Send + 'static,
        retain: impl Fn() -> Result<(), String> + Send + 'static,
    ) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(PublicationAction {
                cleanup: Box::new(cleanup),
                retain: Some(Box::new(retain)),
            });
    }
    pub(crate) fn retain(&self) -> Result<(), String> {
        let mut actions = self.0.lock().unwrap_or_else(|e| e.into_inner());
        for action in actions.iter() {
            if let Some(retain) = &action.retain {
                retain()?;
            }
        }
        actions.clear();
        Ok(())
    }
    /// Storage submission may time out with an unknown commit result. Leave
    /// journal intents pending for a transactional receipt or later recovery.
    pub(crate) fn handoff(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
    pub(crate) fn absorb(&self, other: Self) {
        let actions = std::mem::take(&mut *other.0.lock().unwrap_or_else(|e| e.into_inner()));
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend(actions);
    }
}
impl Drop for PublicationBatch {
    fn drop(&mut self) {
        for action in self
            .0
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .rev()
        {
            if let Err(error) = (action.cleanup)() {
                tracing::warn!(error=%error,"{}", t("cli.log.skillCompensationFailed"));
            }
        }
    }
}

#[derive(Clone)]
struct PublicationJournal {
    path: std::path::PathBuf,
    timeout: std::time::Duration,
    access: poem_db::MemoryAccessContext,
    cube: String,
    publication: String,
}
impl PublicationJournal {
    fn publish_oss(
        &self,
        repository: &std::sync::Arc<crate::memos_skill_oss::OssRepository>,
        skill: &Value,
        info: &Value,
        memory: &str,
        publications: &PublicationBatch,
    ) -> Result<String, String> {
        let published = repository.upload_with_intent(skill, info, |descriptor| {
            let journal = self.clone();
            let mut locator = descriptor.locator();
            locator["intended_memory_id"] = json!(memory);
            // A failed/unknown PUT is not a receipt for a fallback SkillMemory
            // without a URL. Bind to the real memory ID only after success.
            let pending_memory = format!("oss-pending:{}", journal.publication);
            crate::memory::run_memory_async(
                async move {
                    let store = poem_db::sqlite_async::SqliteMemoryStore::new(journal.path).await?;
                    store
                        .register_skill_publication_for_backend(
                            &journal.access,
                            &journal.cube,
                            &pending_memory,
                            &journal.publication,
                            "OSS",
                            &locator,
                        )
                        .await
                },
                self.timeout,
            )
            .map_err(|e| e.to_string())
        })?;
        let journal = self.clone();
        let memory = memory.to_owned();
        let acknowledged = crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(journal.path).await?;
                store
                    .acknowledge_skill_publication(
                        &journal.access,
                        &journal.cube,
                        &journal.publication,
                        &memory,
                    )
                    .await
            },
            self.timeout,
        )
        .map_err(|e| e.to_string())?;
        if !acknowledged {
            return Err(t("cli.multimodalPipeline.ossReclaimedBeforeAck"));
        }
        let cleanup = self.clone();
        let retained = self.clone();
        let cleanup_repository = repository.clone();
        let cleanup_url = published.url.clone();
        publications.register_journal(
            move || {
                if cleanup.transition(true, false)? {
                    cleanup_repository.delete_url(&cleanup_url)?;
                    cleanup.transition(false, false)?;
                }
                Ok(())
            },
            move || {
                if !retained.transition(false, true)? {
                    return Err(t("cli.multimodalPipeline.ossHandoffLostIntent"));
                }
                Ok(())
            },
        );
        Ok(published.url)
    }
    fn publish(
        &self,
        repository: &crate::memos_skill_files::LocalRepository,
        skill: &Value,
        info: &Value,
        memory: &str,
    ) -> Result<crate::memos_skill_files::StoredSkill, String> {
        repository.publish_immutable_with_commit(
            skill,
            info,
            |stored| self.register(memory, stored),
            |file, stored| {
                let journal = self.clone();
                let destination = stored.zip_path.clone();
                crate::memory::run_memory_async(
                    async move {
                        let store =
                            poem_db::sqlite_async::SqliteMemoryStore::new(journal.path).await?;
                        store
                            .publish_skill_publication(
                                &journal.access,
                                &journal.cube,
                                &journal.publication,
                                move || {
                                    file.persist_noclobber(destination).map_err(|e| {
                                        poem_db::DatabaseError::InvalidInput(format!(
                                            "Skill ZIP publication failed: {}",
                                            e.error
                                        ))
                                    })?;
                                    Ok(())
                                },
                            )
                            .await
                    },
                    self.timeout,
                )
                .map_err(|e| e.to_string())
            },
        )
    }
    fn track(
        &self,
        publications: &PublicationBatch,
        repository: crate::memos_skill_files::LocalRepository,
        stored: &crate::memos_skill_files::StoredSkill,
    ) -> Result<(), String> {
        let filename = stored
            .zip_path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| t("cli.multimodalPipeline.invalidPublishedSkillFilename"))?
            .to_owned();
        let cleanup = self.clone();
        let retained = self.clone();
        publications.register_journal(
            move || {
                if cleanup.transition(true, false)? {
                    repository.delete(&filename)?;
                    cleanup.transition(false, false)?;
                }
                Ok(())
            },
            move || {
                if !retained.transition(false, true)? {
                    return Err(t("cli.multimodalPipeline.skillHandoffLostIntent"));
                }
                Ok(())
            },
        );
        Ok(())
    }
    fn register(
        &self,
        memory: &str,
        stored: &crate::memos_skill_files::StoredSkill,
    ) -> Result<(), String> {
        let journal = self.clone();
        let memory = memory.to_owned();
        // Only the trusted repository supplies these paths. Model metadata is
        // never used as cleanup authority.
        let locator = json!({"zip_path":stored.zip_path,"download_path":stored.download_path,"filename":stored.zip_path.file_name().and_then(|s|s.to_str()),"publish_protocol":"sqlite-fenced-v1"});
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(journal.path).await?;
                store
                    .register_skill_publication(
                        &journal.access,
                        &journal.cube,
                        &memory,
                        &journal.publication,
                        &locator,
                    )
                    .await
            },
            self.timeout,
        )
        .map_err(|e| e.to_string())
    }
    fn transition(&self, cleanup_claim: bool, retained: bool) -> Result<bool, String> {
        let journal = self.clone();
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(journal.path).await?;
                if cleanup_claim {
                    store
                        .claim_skill_publication_cleanup(
                            &journal.access,
                            &journal.cube,
                            &journal.publication,
                        )
                        .await
                } else {
                    store
                        .finish_skill_publication(
                            &journal.access,
                            &journal.cube,
                            &journal.publication,
                            retained,
                        )
                        .await
                }
            },
            self.timeout,
        )
        .map_err(|e| e.to_string())
    }
}
fn join_branches<'scope>(
    workers: Vec<std::thread::ScopedJoinHandle<'scope, Result<Vec<TextualMemoryItem>, String>>>,
) -> Result<Vec<TextualMemoryItem>, String> {
    // Join every handle before propagating any error. Otherwise scope may
    // rethrow an unobserved later panic instead of returning a reader error.
    let results = workers
        .into_iter()
        .map(|worker| {
            worker
                .join()
                .map_err(|_| t("cli.multimodalPipeline.branchWorkerPanicked"))
                .and_then(|result| result)
        })
        .collect::<Vec<_>>();
    let mut output = Vec::new();
    for result in results {
        output.extend(result?);
    }
    Ok(output)
}
fn skills(
    binding: &ReaderBinding,
    session: &poem_protocol::SessionId,
    items: &[TextualMemoryItem],
    info: &Value,
    context: Option<&UserContext>,
    options: &Options<'_>,
    embed: &Embed<'_>,
    publications: &PublicationBatch,
) -> Result<Vec<TextualMemoryItem>, String> {
    if options.is_upload_skill {
        return crate::memos_skill_files::process_upload_with_embedding(
            binding, items, info, context, embed,
        );
    }
    if poem_memory::memos_skill_reader::reconstruct(items)
        .iter()
        .filter(|message| message["role"] == "tool")
        .count()
        < 5
    {
        return Ok(Vec::new());
    }
    let backend = std::env::var("SKILLS_REPO_BACKEND")
        .ok()
        .filter(|value| matches!(value.as_str(), "OSS" | "LOCAL"))
        .unwrap_or_else(|| "LOCAL".into());
    crate::memos_skill_files::require_backend(&backend)?;
    let config = binding
        .config
        .as_ref()
        .ok_or_else(|| t("cli.multimodalPipeline.skillReaderConfigMissing"))?;
    let model = Model(binding.factory.get(config.general_model())?);
    let mut schema_config = config.general_model().clone();
    if let Ok(name) = std::env::var("SKILLS_LLM") {
        if !name.is_empty() {
            schema_config.common.model_name_or_path = name;
        }
    }
    let schema_model = Model(binding.factory.get(&schema_config)?);
    let (workspace, cube, user) = check_access(binding, session, info)?;
    let oss_repository = if backend == "OSS" {
        Some(std::sync::Arc::new(
            crate::memos_skill_oss::OssRepository::from_binding(binding, &workspace, &cube, &user)?,
        ))
    } else {
        None
    };
    let recall = |query: &str, info: &Value, cube: &str| {
        let mut context = binding.context.clone();
        context.runtime_config.project.legacy_extra.insert(
            "memoryCubeScope".into(),
            json!({"user_id":user,"mem_cube_id":cube}),
        );
        let result=crate::memory::render_memory_search(&context,&json!({"query":query,"top_k":5,"memory_type":"All","include_skill_memory":true,"manual_close_internet":true,"info":info}).to_string()).map_err(|error|error.to_string())?;
        let items: Vec<(TextualMemoryItem, f64)> =
            serde_json::from_str(&result).map_err(|error| error.to_string())?;
        Ok(items.into_iter().map(|(item, _)| item).collect())
    };
    let extracted = poem_memory::memos_skill_extraction::extract_with_schema_model(
        items,
        info,
        &poem_memory::memos_skill_extraction::Options {
            history: options.history,
            complete_skill_memory: options.complete_skill_memory,
            rewrite_query: options.rewrite_skill_query,
            cube_id: &cube,
        },
        &model,
        &schema_model,
        &recall,
    )?;
    let mut result = Vec::new();
    for mut extracted in extracted {
        check_access(binding, session, info)?;
        // A model may only request replacement of a skill actually recalled
        // from this authorized Cube. Never treat its old_memory_id as authority.
        if poem_memory::memos_source_filter::truthy(&extracted.skill["update"]) {
            let id = extracted.skill["old_memory_id"].as_str().unwrap_or("");
            if !extracted
                .related
                .iter()
                .any(|item| item.id == id && item.metadata["memory_type"] == "SkillMemory")
            {
                return Err(t("cli.multimodalPipeline.skillUpdateTargetUnauthorized"));
            }
        }
        extracted
            .skill
            .as_object_mut()
            .ok_or_else(|| t("cli.multimodalPipeline.skillMustBeObject"))?
            .remove("_task_type");
        extracted.skill["skill_source"] = json!("auto_create");
        // Generated URLs are not publication receipts. Only storage may supply
        // this field; failure must not expose a model-invented download URL.
        extracted.skill["url"] = json!("");
        // Validate and embed before publishing a file. A model/embedding failure
        // must not create an unreferenced object or overwrite an existing ZIP.
        let mut item = match poem_memory::memos_skill_reader::create_item(
            &extracted.skill,
            info.as_object()
                .ok_or_else(|| t("cli.multimodalPipeline.skillInfoMustBeObject"))?,
            &extracted.sources,
            context,
            Some(embed),
        ) {
            Ok(item) => item,
            Err(error) => {
                tracing::warn!(error=%error,"{}", t("cli.log.skillItemConstructionFailed"));
                continue;
            }
        };
        let journal = PublicationJournal {
            path: crate::memory::persistent_memory_database_path(&binding.context),
            timeout: binding.context.timeout,
            access: crate::memory::memory_access_context(&binding.context, session),
            cube: cube.clone(),
            publication: uuid::Uuid::new_v4().to_string(),
        };
        if let Some(repository) = &oss_repository {
            match journal.publish_oss(repository, &extracted.skill, info, &item.id, publications) {
                Ok(url) => {
                    // The durable publication ledger discovers unreferenced
                    // old objects. Do not pin them in new memory with a second
                    // metadata-only cleanup plan containing their old URL.
                    extracted.skill["url"] = json!(url);
                }
                Err(error) => {
                    extracted.skill["url"] = json!("");
                    tracing::warn!(error=%error,"{}", t("cli.log.ossSkillUploadFailed"));
                }
            }
        } else {
            let repository = crate::memos_skill_files::LocalRepository::scoped(
                binding, &workspace, &cube, &user,
            );
            match repository
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|repository| {
                    journal.publish(repository, &extracted.skill, info, &item.id)
                }) {
                Ok(stored) => {
                    journal.track(publications, repository.as_ref().unwrap().clone(), &stored)?;
                    let publication = (|| -> Result<(), String> {
                        if let Some(origin) = binding
                            .context
                            .runtime_config
                            .project
                            .legacy_extra
                            .get("memorySkillServingOrigin")
                            .and_then(Value::as_str)
                        {
                            let mut url =
                                reqwest::Url::parse(&stored.url_for_serving_origin(origin)?)
                                    .map_err(|error| error.to_string())?;
                            let identity = json!({"workspaceId":workspace,"cubeId":cube,"userId":user,"sessionId":session.as_str(),"agentId":crate::memory::memory_access_context(&binding.context,session).agent_id});
                            url.query_pairs_mut()
                                .append_pair("identity", &identity.to_string());
                            extracted.skill["url"] = json!(url.to_string());
                        } else {
                            // No invented accessible URL when no host origin is bound.
                            extracted.skill["url"] = json!("");
                            tracing::warn!("{}", t("cli.log.skillZipNoServingOrigin"));
                        }
                        Ok(())
                    })();
                    if let Err(error) = publication {
                        // Batch drop fences the intent before deleting the ZIP.
                        return Err(error);
                    }
                }
                Err(error) => {
                    tracing::warn!(error=%error,"{}", t("cli.log.skillFileGenerationFailed"))
                }
            }
        }
        item.metadata["url"] = extracted.skill["url"].clone();
        result.push(item);
    }
    Ok(result)
}
/// Input fast windows already carry embeddings and original source provenance.
/// Four workers execute concurrently; result concatenation follows upstream's
/// string/tool/skill/preference order, followed by serial source transfers.
pub fn fine_with_embedding(
    binding: &ReaderBinding,
    session: &poem_protocol::SessionId,
    items: &[TextualMemoryItem],
    info: &Value,
    context: Option<&UserContext>,
    options: &Options<'_>,
    embed: &Embed<'_>,
) -> Result<Vec<TextualMemoryItem>, String> {
    let (items, publications) =
        fine_staged_with_embedding(binding, session, items, info, context, options, embed)?;
    publications.retain()?;
    Ok(items)
}
/// Canonical ingestion retains compensation ownership through plan validation.
pub(crate) fn fine_staged_with_embedding(
    binding: &ReaderBinding,
    session: &poem_protocol::SessionId,
    items: &[TextualMemoryItem],
    info: &Value,
    context: Option<&UserContext>,
    options: &Options<'_>,
    embed: &Embed<'_>,
) -> Result<(Vec<TextualMemoryItem>, PublicationBatch), String> {
    let publications = PublicationBatch::default();
    let (_, cube, user) = check_access(binding, session, info)?;
    for item in items {
        if item
            .metadata
            .get("user_id")
            .is_some_and(|value| value.as_str() != Some(&user))
            || item
                .metadata
                .get("mem_cube_id")
                .is_some_and(|value| value.as_str() != Some(&cube))
        {
            return Err(t("cli.multimodalPipeline.sourceOwnershipMismatch"));
        }
    }
    let mut information = info
        .as_object()
        .cloned()
        .ok_or_else(|| t("cli.multimodalPipeline.fineInfoMustBeObject"))?;
    let tags = information.remove("custom_tags");
    let tags: Vec<String> = match tags {
        None | Some(Value::Null) => Vec::new(),
        Some(value) => serde_json::from_value(value)
            .map_err(|_| t("cli.multimodalPipeline.customTagsNotStringList"))?,
    };
    let info = Value::Object(information);
    let mut string_info = info.clone();
    string_info["custom_tags"] = json!(tags);
    let selected = items
        .iter()
        .filter(|item| !file_url_only(item))
        .cloned()
        .collect::<Vec<_>>();
    let mut output = std::thread::scope(|scope| -> Result<Vec<TextualMemoryItem>, String> {
        let string = scope.spawn(|| {
            crate::memos_multimodal_fine_runtime::extract_with_embedding(
                binding,
                session,
                &selected,
                &string_info,
                context,
                embed,
                &poem_memory::memos_multimodal_fine::NoHooks,
            )
        });
        let tool = scope.spawn(|| {
            crate::memos_tool_trajectory_runtime::extract_with_embedding(
                binding, &selected, &info, context, embed,
            )
            .map(|report| report.items)
        });
        let skill = scope.spawn(|| {
            skills(
                binding,
                session,
                if options.is_upload_skill {
                    items
                } else {
                    &selected
                },
                &info,
                context,
                options,
                embed,
                &publications,
            )
        });
        let preference = scope.spawn(|| {
            if !options.preferences_enabled {
                return Ok(Vec::new());
            }
            let provider = crate::memos_reader_factory::preference_provider(binding, session)?;
            Ok(
                poem_memory::memos_preference_processor::process_preference_fine(
                    &selected,
                    &info,
                    context,
                    Some(provider.as_ref()),
                    Some(embed),
                    &[("ENABLE_PREFERENCE_MEMORY".into(), "true".into())].into(),
                ),
            )
        });
        join_branches(vec![string, tool, skill, preference])
    })?;
    if !options.is_upload_skill {
        for item in items {
            for source in item.metadata["sources"].as_array().into_iter().flatten() {
                output.extend(
                    crate::memos_media_fine_runtime::process_source_with_embedding(
                        binding,
                        session,
                        source,
                        std::slice::from_ref(item),
                        &info,
                        &tags,
                        context,
                        embed,
                    )?,
                );
            }
        }
    }
    check_access(binding, session, &info)?;
    Ok((output, publications))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn oss_journal_compensates_failed_batches_preserves_handoffs_and_resweeps_tombstones() {
        use crate::memos_skill_oss::tests::{binding, environment, server};
        for mode in [
            "failed_batch",
            "delete_error",
            "sdk",
            "storage",
            "retired",
            "put_error",
        ] {
            let statuses = match mode {
                "failed_batch" | "retired" => vec![200, 204, 204],
                "delete_error" => vec![200, 500, 204, 204],
                "put_error" => vec![500, 204],
                _ => vec![200],
            };
            let (endpoint, http) = server(statuses);
            let binding = binding(&endpoint);
            let repository = std::sync::Arc::new(
                crate::memos_skill_oss::OssRepository::from_binding_with_environment(
                    &binding,
                    "workspace",
                    "cube",
                    "alice",
                    &environment(),
                )
                .unwrap(),
            );
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("oss.sqlite");
            let session = poem_protocol::SessionId::new(mode).unwrap();
            let access = poem_db::MemoryAccessContext::for_session(
                "workspace",
                &session,
                Some("alice".into()),
                None,
            );
            let db_path = path.clone();
            let db_session = session.clone();
            let db_access = access.clone();
            crate::memory::run_memory_async(
                async move {
                    let store = poem_db::sqlite_async::SqliteMemoryStore::new(db_path).await?;
                    store
                        .ensure_session(&db_session, std::path::Path::new("."))
                        .await?;
                    store.ensure_memos_identity(&db_access).await?;
                    store
                        .create_memos_cube(&db_access, "cube", "Cube", None)
                        .await?;
                    Ok(())
                },
                std::time::Duration::from_secs(10),
            )
            .unwrap();
            let mut entry = poem_db::MemoryEntry::new(
                session,
                poem_db::MemoryScope::Project,
                mode.into(),
                "generated".into(),
            )
            .with_ownership("workspace", Some("alice".into()), None);
            entry.metadata = json!({"memory_type":"SkillMemory","mem_cube_id":"cube"});
            let journal = PublicationJournal {
                path: path.clone(),
                timeout: std::time::Duration::from_secs(10),
                access: access.clone(),
                cube: "cube".into(),
                publication: uuid::Uuid::new_v4().to_string(),
            };
            let batch = PublicationBatch::default();
            let uploaded = journal.publish_oss(
                &repository,
                &json!({"name":"茶 Skill","description":"test"}),
                &json!({"user_id":"alice"}),
                &entry.id,
                &batch,
            );
            if mode == "put_error" {
                assert!(uploaded.is_err());
            } else {
                entry.metadata["url"] = uploaded.unwrap().into();
            }
            if mode == "sdk" {
                batch.retain().unwrap();
            }
            if matches!(mode, "storage" | "retired") {
                batch.handoff();
            }
            drop(batch);
            let db_path = path.clone();
            let db_access = access.clone();
            let save = crate::memory::run_memory_async(
                async move {
                    let store = poem_db::sqlite_async::SqliteMemoryStore::new(db_path).await?;
                    store
                        .save_memories_in_cube(&db_access, "cube", vec![entry])
                        .await
                },
                std::time::Duration::from_secs(10),
            );
            assert_eq!(
                save.is_ok(),
                !matches!(mode, "failed_batch" | "delete_error")
            );
            if mode == "retired" {
                let mut replacement = save.unwrap().remove(0);
                replacement.metadata["url"] = "https://host/replacement.zip".into();
                let db_path = path.clone();
                let db_access = access.clone();
                crate::memory::run_memory_async(
                    async move {
                        let store = poem_db::sqlite_async::SqliteMemoryStore::new(db_path).await?;
                        store
                            .save_memories_in_cube(&db_access, "cube", vec![replacement])
                            .await
                    },
                    std::time::Duration::from_secs(10),
                )
                .unwrap();
            }
            let db_path = path.clone();
            let db_access = access.clone();
            let recovery = repository.clone();
            let recovered = crate::memory::run_memory_async(
                async move {
                    let store = poem_db::sqlite_async::SqliteMemoryStore::new(db_path).await?;
                    recovery
                        .recover_publications(&store, &db_access, "cube", i64::MAX)
                        .await
                        .map_err(poem_db::DatabaseError::InvalidInput)
                },
                std::time::Duration::from_secs(10),
            )
            .unwrap();
            assert_eq!(
                recovered,
                usize::from(matches!(
                    mode,
                    "failed_batch" | "delete_error" | "put_error" | "retired"
                ))
            );
            if matches!(mode, "delete_error" | "retired") {
                let db_path = path.clone();
                let db_access = access.clone();
                let recovery = repository.clone();
                let repeated = crate::memory::run_memory_async(
                    async move {
                        let store = poem_db::sqlite_async::SqliteMemoryStore::new(db_path).await?;
                        recovery
                            .recover_publications(&store, &db_access, "cube", i64::MAX)
                            .await
                            .map_err(poem_db::DatabaseError::InvalidInput)
                    },
                    std::time::Duration::from_secs(10),
                )
                .unwrap();
                assert_eq!(repeated, 1);
            }
            let requests = http.join().unwrap();
            assert_eq!(
                requests.len(),
                match mode {
                    "failed_batch" | "retired" => 3,
                    "delete_error" => 4,
                    "put_error" => 2,
                    _ => 1,
                }
            );
            assert!(requests[0].0.starts_with("PUT "));
            for (request, _) in requests.iter().skip(1) {
                assert!(request.starts_with("DELETE "));
            }
        }
    }
    #[test]
    fn local_journal_tracks_cleanup_sdk_retention_and_canonical_receipts() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("journal.sqlite");
        let session = poem_protocol::SessionId::new("journal").unwrap();
        let access = poem_db::MemoryAccessContext::for_session(
            "workspace",
            &session,
            Some("alice".into()),
            None,
        );
        let init_path = path.clone();
        let init_session = session.clone();
        let init_access = access.clone();
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(init_path).await?;
                store
                    .ensure_session(&init_session, std::path::Path::new("."))
                    .await?;
                store.ensure_memos_identity(&init_access).await?;
                store
                    .create_memos_cube(&init_access, "cube", "Cube", None)
                    .await?;
                Ok(())
            },
            std::time::Duration::from_secs(10),
        )
        .unwrap();
        let repo = crate::memos_skill_files::LocalRepository::from_config(&json!({"skills_local_tmp_dir":directory.path().join("tmp"),"skills_local_dir":directory.path().join("published")})).unwrap();
        for mode in ["failed", "sdk", "storage"] {
            let mut entry = poem_db::MemoryEntry::new(
                session.clone(),
                poem_db::MemoryScope::Project,
                mode.into(),
                "generated".into(),
            )
            .with_ownership("workspace", Some("alice".into()), None);
            entry.metadata = json!({"memory_type":"SkillMemory","mem_cube_id":"cube"});
            let journal = PublicationJournal {
                path: path.clone(),
                timeout: std::time::Duration::from_secs(10),
                access: access.clone(),
                cube: "cube".into(),
                publication: uuid::Uuid::new_v4().to_string(),
            };
            let stored = journal
                .publish(
                    &repo,
                    &json!({"name":mode,"description":"test"}),
                    &json!({"user_id":"alice"}),
                    &entry.id,
                )
                .unwrap();
            let batch = PublicationBatch::default();
            journal.track(&batch, repo.clone(), &stored).unwrap();
            if mode == "sdk" {
                batch.retain().unwrap();
            }
            if mode == "storage" {
                batch.handoff();
            }
            drop(batch);
            assert_eq!(stored.zip_path.exists(), mode != "failed");
            let db_path = path.clone();
            let db_access = access.clone();
            let result = crate::memory::run_memory_async(
                async move {
                    let store = poem_db::sqlite_async::SqliteMemoryStore::new(db_path).await?;
                    store
                        .save_memories_in_cube(&db_access, "cube", vec![entry])
                        .await
                },
                std::time::Duration::from_secs(10),
            );
            assert_eq!(result.is_ok(), mode != "failed");
            assert!(!journal.transition(true, false).unwrap());
        }
    }
    #[test]
    fn early_error_and_later_worker_panic_return_error_without_scope_unwind() {
        let result = std::panic::catch_unwind(|| {
            std::thread::scope(|scope| {
                let first = scope.spawn(|| Err("first branch failed".to_owned()));
                let later = scope.spawn(|| -> Result<Vec<TextualMemoryItem>, String> {
                    panic!("later branch panic")
                });
                join_branches(vec![first, later])
            })
        });
        assert_eq!(result.unwrap().unwrap_err(), "first branch failed");
        let result = std::thread::scope(|scope| {
            let first = scope.spawn(|| Ok(vec![TextualMemoryItem::new("first")]));
            let later = scope.spawn(|| -> Result<Vec<TextualMemoryItem>, String> {
                panic!("later branch panic")
            });
            join_branches(vec![first, later])
        });
        assert_eq!(result.unwrap_err(), "multimodal branch worker panicked");
    }
    #[test]
    fn failed_parallel_batch_compensates_only_new_publications() {
        let directory = tempfile::tempdir().unwrap();
        let old = directory.path().join("old.zip");
        let new = directory.path().join("new.zip");
        std::fs::write(&old, b"old committed archive").unwrap();
        let run = || -> Result<(), String> {
            let publications = PublicationBatch::default();
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    std::fs::write(&new, b"new archive").unwrap();
                    let path = new.clone();
                    publications
                        .register(move || std::fs::remove_file(path).map_err(|e| e.to_string()));
                });
                // Mirrors another branch failing before the publisher joins.
                Err::<(), String>("another branch failed".into())
            })?;
            publications.retain()?;
            Ok(())
        };
        assert!(run().is_err());
        assert!(!new.exists());
        assert_eq!(std::fs::read(&old).unwrap(), b"old committed archive");
        let publications = PublicationBatch::default();
        std::fs::write(&new, b"successful archive").unwrap();
        let path = new.clone();
        publications.register(move || std::fs::remove_file(path).map_err(|e| e.to_string()));
        publications.retain().unwrap();
        drop(publications);
        assert!(new.exists());
    }
    fn context(
        root: &std::path::Path,
        main: &str,
        general: &str,
        vision: &str,
        embedding: &str,
    ) -> crate::CliContext {
        let mut context =
            crate::CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
                .with_workspace_root(root.to_path_buf());
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context.timeout = std::time::Duration::from_secs(4);
        crate::memos_openai_runtime::tests::select_api(&mut context, main, "shared-memory");
        let model = |name: &str, base: &str| json!({"backend":"openai","config":{"api_key":"test","api_base":base,"model_name_or_path":name,"rate_limit":{"enabled":false}}});
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"multimodal_struct","config":{
            "llm":model("main",main),"general_llm":model("general",general),"image_parser_llm":model("vision",vision),
            "embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embed","base_url":embedding,"model_name_or_path":"actual-window-embed","embedding_dims":2}},"chunker":{"backend":"sentence","config":{}},"remove_prompt_example":true
        }}));
        context
    }
    fn authorize(context: &crate::CliContext, session: &poem_protocol::SessionId) {
        crate::memory::save_persistent_memory_with_metadata(
            context,
            session,
            poem_db::MemoryScope::Project,
            "bootstrap",
            "authorized cube",
            "test",
            None,
            json!({"mem_cube_id":crate::memory::memory_workspace_id(&context.workspace_root)}),
        )
        .unwrap();
    }
    fn completion(content: Value) -> Value {
        json!({"choices":[{"message":{"content":content.to_string()}}]})
    }
    #[test]
    fn four_branch_merge_uses_shared_model_then_source_transfer() {
        let (main, main_server) = crate::memos_openai_runtime::tests::routed_server(3, |request| {
            let body: Value =
                serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert_eq!(body["model"], "shared-memory");
            let content = if request.contains("tool_used_status") {
                json!([{"trajectory":"read document","correctness":"success","experience":"read first","tool_used_status":[]}])
            } else if request.contains("image_url") {
                json!({"memory list":[{"value":"visual fact","memory_type":"LongTermMemory"}]})
            } else {
                json!({"memory list":[{"key":"fact","value":"string fact","memory_type":"UserMemory"}]})
            };
            (200, completion(content))
        });
        let directory = tempfile::tempdir().unwrap();
        let context = context(
            directory.path(),
            &main,
            "http://127.0.0.1:9",
            "http://127.0.0.1:9",
            "http://127.0.0.1:9",
        );
        let session = poem_protocol::SessionId::new("parallel-fine").unwrap();
        authorize(&context, &session);
        let binding = crate::memos_reader_factory::bind(&context).unwrap();
        let mut raw = TextualMemoryItem::new(
            "user: read document\nassistant: [tool_calls]: read(path)\ntool: done",
        );
        raw.metadata = json!({"user_id":"root","sources":[{"type":"chat","role":"user","content":"read document","lang":"en"},{"type":"image","url":"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aL1sAAAAASUVORK5CYII=","content":"image","lang":"en"}],"file_ids":[]});
        let calls = std::sync::Mutex::new(Vec::new());
        let embed = |text: &str| {
            calls.lock().unwrap().push(text.to_owned());
            Ok((
                vec![1., 0.],
                Some(json!({"model":"trusted","version":"v1"})),
            ))
        };
        let output=fine_with_embedding(&binding,&session,&[raw],&json!({"user_id":"root","session_id":session.as_str(),"custom_tags":["tag"],"origin":"trusted"}),None,&Options{preferences_enabled:false,..Default::default()},&embed).unwrap();
        assert_eq!(
            output
                .iter()
                .map(|item| item.memory.as_str())
                .collect::<Vec<_>>(),
            vec!["string fact", "read document", "visual fact"]
        );
        assert_eq!(output[1].metadata["memory_type"], "ToolTrajectoryMemory");
        for item in &output {
            assert_eq!(item.metadata["embedding_identity"]["model"], "trusted");
            assert!(item.metadata["info"].get("custom_tags").is_none());
        }
        assert_eq!(calls.lock().unwrap().len(), 3);
        assert_eq!(main_server.join().unwrap().matches("POST ").count(), 3);
    }
    #[test]
    fn configured_chat_factory_executes_multimodal_fast_then_fine() {
        let (main, server) = crate::memos_openai_runtime::tests::shared_server(
            vec![(
                200,
                completion(
                    json!({"memory list":[{"value":"extracted tea","memory_type":"UserMemory"}]}),
                ),
            )],
            vec![
                (200, json!({"data":[{"index":0,"embedding":[1.,0.]}]})),
                (200, json!({"data":[{"index":0,"embedding":[0.,1.]}]})),
            ],
        );
        let embedding = main.clone();
        let directory = tempfile::tempdir().unwrap();
        let context = context(
            directory.path(),
            &main,
            "http://127.0.0.1:9",
            "http://127.0.0.1:9",
            &embedding,
        );
        let session = poem_protocol::SessionId::new("factory-fine").unwrap();
        authorize(&context, &session);
        let binding = crate::memos_reader_factory::bind(&context).unwrap();
        let client = crate::memos_reader_factory::embedding_client(&binding).unwrap();
        let embed = |text: &str| {
            let batch = client
                .embed(&[text.into()])
                .map_err(|reason| SideQueryError::RequestFailed { reason })?;
            Ok((
                batch.vectors[0].clone(),
                Some(json!({"model":batch.model,"version":"fixture-http"})),
            ))
        };
        let groups = crate::memos_reader_factory::read_chat_scene_with_embedding(
            &binding,
            &session,
            &json!([[{"role":"user","content":"I drink tea"}]]),
            &json!({"user_id":"root","session_id":session.as_str()}),
            None,
            crate::memos_reader_factory::ChatReadMode::Fine,
            None,
            None,
            &embed,
        )
        .unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0][0].memory, "extracted tea");
        assert_eq!(groups[0][0].metadata["embedding"], json!([0., 1.]));
        assert_eq!(
            groups[0][0].metadata["embedding_identity"]["model"],
            "actual-window-embed"
        );
        let requests = server.join().unwrap();
        assert!(requests.contains("I drink tea"));
        assert_eq!(requests.matches("POST ").count(), 3);
        assert!(requests.contains("extracted tea"));
    }
    #[test]
    fn auto_skill_stage_executes_task_rewrite_schema_and_writes_real_scoped_zip() {
        auto_skill_publication(false);
    }
    #[test]
    fn auto_skill_embedding_failure_does_not_publish_archive() {
        auto_skill_publication(true);
    }
    fn auto_skill_publication(fail_skill_embedding: bool) {
        let (main, main_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![
                (
                    200,
                    completion(
                        json!({"memory list":[{"value":"string fact","memory_type":"UserMemory"}]}),
                    ),
                ),
                (
                    200,
                    completion(json!([{"task_name":"report","message_indices":[[0,5]]}])),
                ),
                (
                    200,
                    json!({"choices":[{"message":{"content":"report query"}}]}),
                ),
                (
                    200,
                    completion(
                        json!({"name":"Report Skill","description":"read report reliably","procedure":"Read then summarize","update":false,"scripts":null,"tool":null,"others":{}}),
                    ),
                ),
            ],
            vec![],
        );
        let general = main.clone();
        let directory = tempfile::tempdir().unwrap();
        let mut context = context(
            directory.path(),
            &main,
            &general,
            "http://127.0.0.1:9",
            "http://127.0.0.1:9",
        );
        context
            .runtime_config
            .project
            .legacy_extra
            .get_mut("memoryReader")
            .unwrap()["config"]["skills_dir_config"] = json!({"skills_local_tmp_dir":directory.path().join("tmp"),"skills_local_dir":directory.path().join("skills")});
        context.runtime_config.project.legacy_extra.insert(
            "memorySkillServingOrigin".into(),
            json!("http://localhost:8000"),
        );
        let session = poem_protocol::SessionId::new("auto-skill").unwrap();
        authorize(&context, &session);
        let binding = crate::memos_reader_factory::bind(&context).unwrap();
        let mut sources = vec![
            json!({"type":"chat","role":"user","content":"produce report","message_id":"user-source","lang":"en"}),
        ];
        for index in 0..5 {
            sources.push(json!({"type":"chat","role":"tool","content":format!("step {index}"),"tool_call_id":format!("call-{index}"),"lang":"en"}));
        }
        // Markers belong to reconstructed source messages; a plain raw summary
        // does not independently request an unrelated trajectory extraction.
        let mut raw = TextualMemoryItem::new("summary");
        raw.metadata = json!({"user_id":"root","sources":sources,"file_ids":[]});
        let output = fine_with_embedding(
            &binding,
            &session,
            &[raw],
            &json!({"user_id":"root","session_id":session.as_str()}),
            None,
            &Options {
                preferences_enabled: false,
                ..Default::default()
            },
            &|text| {
                if fail_skill_embedding && text == "read report reliably" {
                    return Ok((vec![], None));
                }
                Ok((
                    vec![1., 0.],
                    Some(json!({"model":"trusted","version":"v1"})),
                ))
            },
        )
        .unwrap();
        if fail_skill_embedding {
            assert_eq!(output.len(), 1);
            let cube = crate::memory::memory_workspace_id(directory.path());
            let repository =
                crate::memos_skill_files::LocalRepository::scoped(&binding, &cube, &cube, "root")
                    .unwrap();
            assert!(repository.read_download("report_skill.zip").is_err());
            let published = directory
                .path()
                .join("skills")
                .join(crate::memos_skill_files::scope_component(&cube).unwrap())
                .join(crate::memos_skill_files::scope_component(&cube).unwrap())
                .join(crate::memos_skill_files::scope_component("root").unwrap());
            assert_eq!(std::fs::read_dir(published).unwrap().count(), 0);
            let requests = main_server.join().unwrap();
            assert!(requests.contains("step 4"));
            assert!(requests.contains("summary"));
            assert_eq!(requests.matches("POST ").count(), 4);
            return;
        }
        assert_eq!(output.len(), 2);
        let skill = &output[1];
        assert_eq!(skill.metadata["memory_type"], "SkillMemory");
        assert_eq!(skill.memory, "read report reliably");
        assert_eq!(skill.metadata["sources"].as_array().unwrap().len(), 6);
        let cube = crate::memory::memory_workspace_id(directory.path());
        let repository =
            crate::memos_skill_files::LocalRepository::scoped(&binding, &cube, &cube, "root")
                .unwrap();
        let url = reqwest::Url::parse(skill.metadata["url"].as_str().unwrap()).unwrap();
        let filename = url.path_segments().unwrap().next_back().unwrap();
        assert!(filename.starts_with("report_skill.") && filename.ends_with(".zip"));
        let zip = repository.read_download(filename).unwrap();
        let parsed = poem_memory::memos_skill_archive::parse_zip(&zip, "fallback").unwrap();
        assert_eq!(parsed["name"], "report_skill");
        let url = reqwest::Url::parse(skill.metadata["url"].as_str().unwrap()).unwrap();
        let identity = url
            .query_pairs()
            .find(|(key, _)| key == "identity")
            .unwrap()
            .1
            .into_owned();
        let identity: Value = serde_json::from_str(&identity).unwrap();
        assert_eq!(identity["cubeId"], cube);
        assert_eq!(identity["userId"], "root");
        let requests = main_server.join().unwrap();
        assert!(requests.contains("step 4"));
        assert!(requests.contains("summary"));
        assert_eq!(requests.matches("POST ").count(), 4);
    }
    #[test]
    fn enabled_preference_branch_uses_filtered_sources_and_keeps_both_kinds() {
        let response = completion(
            json!([{"explicit_preference":"tea","implicit_preference":"tea","context_summary":"preference context"}]),
        );
        let (main, main_server) = crate::memos_openai_runtime::tests::routed_server(
            3,
            move |request| {
                (
                    200,
                    if request.contains("explicit_preference")
                        || request.contains("implicit_preference")
                    {
                        response.clone()
                    } else {
                        completion(
                            json!({"memory list":[{"value":"string fact","memory_type":"UserMemory"}]}),
                        )
                    },
                )
            },
        );
        let general = main.clone();
        let directory = tempfile::tempdir().unwrap();
        let context = context(
            directory.path(),
            &main,
            &general,
            "http://127.0.0.1:9",
            "http://127.0.0.1:9",
        );
        let session = poem_protocol::SessionId::new("fine-preference").unwrap();
        authorize(&context, &session);
        let binding = crate::memos_reader_factory::bind(&context).unwrap();
        let mut raw = TextualMemoryItem::new("summary");
        raw.metadata = json!({"user_id":"root","sources":[{"type":"chat","role":"user","content":"likes tea"},{"type":"chat","role":"assistant","content":"invented coffee"}],"file_ids":[]});
        let output = fine_with_embedding(
            &binding,
            &session,
            &[raw],
            &json!({"user_id":"root","session_id":session.as_str()}),
            None,
            &Options {
                preferences_enabled: true,
                ..Default::default()
            },
            &|_| {
                Ok((
                    vec![1., 0.],
                    Some(json!({"model":"trusted","version":"v1"})),
                ))
            },
        )
        .unwrap();
        assert_eq!(output.len(), 3);
        assert_eq!(output[0].memory, "string fact");
        let kinds = output[1..]
            .iter()
            .map(|item| item.metadata["preference_type"].as_str().unwrap())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(kinds, ["explicit_preference", "implicit_preference"].into());
        for item in &output[1..] {
            assert_eq!(item.metadata["memory_type"], "PreferenceMemory");
            assert_eq!(item.metadata["sources"].as_array().unwrap().len(), 1);
        }
        let request = main_server.join().unwrap();
        let preferences = request
            .lines()
            .filter(|line| {
                line.starts_with('{')
                    && (line.contains("explicit_preference")
                        || line.contains("implicit_preference"))
            })
            .collect::<Vec<_>>();
        assert_eq!(preferences.len(), 2);
        for request in preferences {
            assert!(request.contains("likes tea"));
            assert!(!request.contains("invented coffee"));
        }
    }
}
