//! Cube-bound feedback preparation. Never reads the workspace SQLite substitute.
use crate::{CliContext, memos_service_runtime::MosFacade};
use poem_config::memos_cube_config::{GeneralMemCubeConfig, TreeMemoryConfig, TreeSettings};
use poem_config::memos_graph_config::GraphDBConfigFactory;
use poem_i18n::t;
use poem_memory::memos_openai::{Completion, Overrides};
use poem_memory::memos_scheduler::{FeedbackTaskPayload, ScheduleMessageItem};
use poem_memory::{
    memos::TextualMemoryItem,
    memos_cube::{GeneralMemCube, SearchContext},
};
use serde_json::{Map, Value, json};

pub struct FeedbackGraphRuntime {
    context: CliContext,
    cube: GeneralMemCube,
    config: GeneralMemCubeConfig,
    reader: crate::memos_reader_factory::ReaderBinding,
}

#[derive(serde::Serialize)]
pub struct FeedbackGraphPlan {
    pub task_id: String,
    pub cube_id: String,
    pub candidates: Vec<Value>,
    pub judgements: Vec<Value>,
    pub extracted: Vec<TextualMemoryItem>,
    pub feedback: String,
    pub feedback_time: Option<String>,
    pub session_id: String,
    pub history: Vec<Value>,
}

impl FeedbackGraphRuntime {
    /// Match a user supplied document/file scope against source metadata. The
    /// upstream implementation uses filename reranking; this deterministic
    /// fallback preserves the safety property by requiring the scope literal
    /// to occur in a source/filename/path field (or the node's source text).
    fn matches_doc_scope(node: &Value, scope: &str) -> bool {
        if scope.eq_ignore_ascii_case("NONE") || scope.trim().is_empty() {
            return true;
        }
        fn walk(value: &Value, needle: &str) -> bool {
            match value {
                Value::String(text) => text.to_ascii_lowercase().contains(needle),
                Value::Array(values) => values.iter().any(|v| walk(v, needle)),
                Value::Object(map) => map.iter().any(|(k, v)| {
                    // Restrict matching to provenance fields so an unrelated
                    // memory body cannot accidentally satisfy a file scope.
                    let key = k.to_ascii_lowercase();
                    [
                        "source",
                        "sources",
                        "file",
                        "filename",
                        "filepath",
                        "document",
                        "doc_scope",
                        "path",
                    ]
                    .iter()
                    .any(|part| key.contains(part))
                        && walk(v, needle)
                }),
                _ => false,
            }
        }
        walk(
            node.get("metadata").unwrap_or(node),
            &scope.to_ascii_lowercase(),
        )
    }

    pub fn new(context: &CliContext, config: GeneralMemCubeConfig) -> Result<Self, String> {
        if config.text_mem.backend != "mem_feedback" {
            return Err(t("cli.feedbackGraph.bindingRequiresConfig"));
        }
        crate::memory::validate_graph_scope_access(
            context,
            &config.settings.user_id,
            &config.settings.cube_id,
            false,
        )?;
        let feedback = config
            .text_mem
            .feedback
            .as_ref()
            .ok_or_else(|| t("cli.feedbackGraph.settingsMissing"))?;
        let extractor = config
            .text_mem
            .extractor_llm
            .clone()
            .ok_or_else(|| t("cli.feedbackGraph.extractorMissing"))?;
        let embedding = config
            .text_mem
            .embedder
            .as_ref()
            .ok_or_else(|| t("cli.feedbackGraph.embedderMissing"))?;
        if feedback.mem_reader.embedder.to_value() != embedding.to_value() {
            return Err(t("cli.feedbackGraph.vectorSpaceMismatch"));
        }
        let mut execution = context.clone();
        let extra = &mut execution.runtime_config.project.legacy_extra;
        extra.insert("memoryGraph".into(), feedback.graph_db.to_value());
        extra.insert(
            "memoryCubeScope".into(),
            json!({"user_id":config.settings.user_id,"mem_cube_id":config.settings.cube_id}),
        );
        extra.insert(
            "memoryCubeExtractionReader".into(),
            feedback.mem_reader.to_value(),
        );
        extra.insert("memoryReader".into(), feedback.mem_reader.to_value());
        extra.remove("memoryInternet");
        extra.remove("memoryEmbedding");
        extra.insert("memoryRecallLlm".into(), extractor.to_value());
        extra.insert("memoryReranker".into(), feedback.reranker.as_ref().map(|reranker| reranker.to_value()).unwrap_or_else(|| json!({"backend":"cosine_local","config":{"level_weights":{"topic":1.0,"concept":1.0,"fact":1.0},"level_field":"background"}})));
        let reader = crate::memos_reader_factory::bind(&execution)?;
        execution = reader.context.clone();
        let mut mapped = config.clone();
        mapped.text_mem.backend = "simple_tree_text".into();
        mapped.text_mem.tree = Some(Box::new(TreeMemoryConfig {
            dispatcher_llm: extractor,
            graph_db: feedback.graph_db.clone(),
            reranker: feedback.reranker.clone(),
            internet_retriever: None,
            settings: TreeSettings {
                reorganize: feedback.settings.reorganize,
                memory_size: feedback.settings.memory_size.clone(),
                include_embedding: Some(true),
                ..Default::default()
            },
        }));
        mapped.text_mem.feedback = None;
        mapped.pref_mem = Default::default();
        mapped.act_mem = Default::default();
        mapped.para_mem = Default::default();
        let cube = crate::memos_cube_runtime::from_config(&execution, mapped)?;
        Ok(Self {
            context: execution,
            cube,
            config,
            reader,
        })
    }

    fn scope(&self) -> Map<String, Value> {
        json!({"user_id":self.config.settings.user_id,"mem_cube_id":self.config.settings.cube_id})
            .as_object()
            .unwrap()
            .clone()
    }

    fn authorize(&self, write: bool) -> Result<(), String> {
        crate::memory::validate_graph_scope_access(
            &self.context,
            &self.config.settings.user_id,
            &self.config.settings.cube_id,
            write,
        )
    }

    fn graph_config(&self) -> &GraphDBConfigFactory {
        &self.config.text_mem.feedback.as_ref().unwrap().graph_db
    }

    fn neo4j(&self) -> Result<poem_api::memos_neo4j::TenantGraph, String> {
        self.authorize(false)?;
        let config = self
            .graph_config()
            .neo4j_config()
            .ok_or_else(|| t("cli.feedbackGraph.notNeo4j"))?;
        let poem_config::memos_graph_config::GraphUri::Single(endpoint) = &config.uri else {
            return Err(t("cli.feedbackGraph.requiresNeo4jEndpoint"));
        };
        poem_api::memos_neo4j::TenantGraph::new(
            poem_api::memos_neo4j::Neo4jHttp::new(
                endpoint,
                &config.db_name,
                config.user.clone(),
                config.password.clone(),
                crate::runtime::model_api_network_guard(&self.context),
                self.context.timeout,
            )?,
            config
                .user_name
                .clone()
                .ok_or_else(|| t("cli.feedbackGraph.neo4jTenantMissing"))?,
        )
    }

    fn call(&self, request: Value) -> Result<Value, String> {
        self.authorize(false)?;
        let output = match self.graph_config() {
            GraphDBConfigFactory::Postgres(_) => {
                crate::memos_postgres_runtime::execute(&self.context, &request.to_string())?
            }
            GraphDBConfigFactory::PolarDB(_) => {
                crate::memos_polardb_runtime::execute(&self.context, &request.to_string())?
            }
            _ => return Err(t("cli.feedbackGraph.jsonGraphRequiresSql")),
        };
        serde_json::from_str(&output).map_err(|error| error.to_string())
    }

    fn nodes(&self, ids: &[String]) -> Result<Vec<Value>, String> {
        if self.graph_config().neo4j_config().is_some() {
            self.neo4j()?.get_nodes_with_snapshots(ids, &self.scope())
        } else {
            let raw = self.call(json!({"operation":"feedback_get","ids":ids}))?;
            raw.as_array()
                .cloned()
                .ok_or_else(|| t("cli.feedbackGraph.getNoNodes"))
        }
    }

    fn feedback_result(&self, task: &str) -> Result<Option<Value>, String> {
        if self.graph_config().neo4j_config().is_some() {
            self.neo4j()?.feedback_result_scoped(task, &self.scope())
        } else {
            let result = self.call(json!({"operation":"feedback_result","task_id":task}))?;
            Ok((!result.is_null()).then_some(result))
        }
    }

    /// Actual configured embedding retrieval, two upstream scopes and thresholds.
    pub fn vector_candidates(&self, query: &str) -> Result<Vec<Value>, String> {
        self.authorize(false)?;
        let batch =
            crate::memos_reader_factory::embedding_client(&self.reader)?.embed(&[query.into()])?;
        let vector = batch
            .vectors
            .first()
            .ok_or_else(|| t("cli.feedbackGraph.embeddingNoVector"))?;
        let mut ids = std::collections::BTreeSet::new();
        for kind in ["UserMemory", "LongTermMemory"] {
            let hits = if self.graph_config().neo4j_config().is_some() {
                self.neo4j()?.search_by_embedding_with_options(
                    vector,
                    10,
                    Some(kind),
                    Some("activated"),
                    None,
                    Some(&Value::Object(self.scope())),
                    &poem_api::memos_neo4j::VectorResultOptions {
                        threshold: Some(0.2),
                        ..Default::default()
                    },
                )?
            } else {
                self.call(
                    json!({"operation":"search","embedding":vector,"top_k":10,"memory_type":kind,
                    "status":"activated","filter":self.scope()}),
                )?
                .as_array()
                .cloned()
                .ok_or_else(|| t("cli.feedbackGraph.vectorInvalidHits"))?
            };
            for hit in hits {
                if hit["score"].as_f64().is_some_and(|score| score >= 0.2) {
                    if let Some(id) = hit["id"].as_str() {
                        ids.insert(id.to_owned());
                    }
                }
            }
        }
        Ok(self
            .nodes(&ids.into_iter().collect::<Vec<_>>())?
            .into_iter()
            .filter(|item| {
                !item["metadata"]["tags"]
                    .as_array()
                    .is_some_and(|tags| tags.iter().any(|tag| tag == "mode:fast"))
            })
            .collect())
    }

    fn without_edges(&self, items: Vec<Value>) -> Result<Vec<Value>, String> {
        if self.graph_config().neo4j_config().is_some() {
            let graph = self.neo4j()?;
            return items
                .into_iter()
                .filter_map(|item| match item["id"].as_str() {
                    None => Some(Err(t("cli.feedbackGraph.itemIdMissing"))),
                    Some(id) => match graph.get_edges_scoped(id, "ANY", "ANY", &self.scope()) {
                        Ok(edges) if edges.is_empty() => Some(Ok(item)),
                        Ok(_) => None,
                        Err(error) => Some(Err(error)),
                    },
                })
                .collect();
        }
        // PostgreSQL/PolarDB export is a bounded scoped API, and fails rather
        // than silently accepting an incomplete graph when its limit is hit.
        let exported = self.call(json!({"operation":"export"}))?;
        let edges = exported["edges"]
            .as_array()
            .ok_or_else(|| t("cli.feedbackGraph.exportEdgesMissing"))?;
        Ok(items
            .into_iter()
            .filter(|item| {
                !edges
                    .iter()
                    .any(|edge| edge["source"] == item["id"] || edge["target"] == item["id"])
            })
            .collect())
    }

    /// Configured native searcher plus graph-edge exclusion. The shared search
    /// context does not yet expose upstream full_recall; this is not that flag.
    pub fn retrieve(&self, query: &str, info: Map<String, Value>) -> Result<Vec<Value>, String> {
        self.authorize(false)?;
        if self.graph_config().neo4j_config().is_some() {
            let output = crate::memory::render_memory_search(&self.context,
                &json!({"query":query,"top_k":20,"mode":"fine","memory_type":"AllSummaryMemory", "info":info,
                    "full_recall":true,"manual_close_internet":true}).to_string()).map_err(|error| error.to_string())?;
            let ranked: Vec<(TextualMemoryItem, f64)> =
                serde_json::from_str(&output).map_err(|error| error.to_string())?;
            let ids = ranked
                .into_iter()
                .filter(|(_, score)| *score > 0.01)
                .map(|(item, _)| item.id)
                .collect::<Vec<_>>();
            return self.without_edges(self.nodes(&ids)?);
        }
        let search = SearchContext {
            info,
            memory_type: Some("AllSummaryMemory".into()),
            include_embedding: Some(true),
            manual_close_internet: Some(true),
            ..Default::default()
        };
        let items = self
            .cube
            .text_mem()
            .ok_or_else(|| t("cli.feedbackGraph.textBackendMissing"))?
            .search_context(query, 20, "fine", &search)?;
        let ids = items.into_iter().map(|item| item.id).collect::<Vec<_>>();
        self.without_edges(self.nodes(&ids)?)
    }

    pub fn prepare(
        &self,
        message: &ScheduleMessageItem,
        payload: &FeedbackTaskPayload,
    ) -> Result<FeedbackGraphPlan, String> {
        if message.user_id != self.config.settings.user_id {
            return Err(t("cli.feedbackGraph.userMismatch"));
        }
        let feedback = payload.feedback_content.as_deref().unwrap_or("").trim();
        let mut plan = FeedbackGraphPlan {
            task_id: payload
                .task_id
                .clone()
                .unwrap_or_else(|| message.item_id.clone()),
            cube_id: self.config.settings.cube_id.clone(),
            candidates: vec![],
            judgements: vec![],
            extracted: vec![],
            feedback: feedback.into(),
            feedback_time: Some(
                payload
                    .feedback_time
                    .clone()
                    .unwrap_or_else(|| chrono::Utc::now().to_rfc3339()),
            ),
            session_id: payload
                .session_id
                .clone()
                .unwrap_or_else(|| message.session_id.clone()),
            history: payload.history.clone(),
        };
        if feedback.is_empty() {
            return Ok(plan);
        }
        let model = crate::memos_llm_factory::ModelLlm::from_context(
            &self.context,
            self.config
                .text_mem
                .extractor_llm
                .clone()
                .ok_or_else(|| t("cli.feedbackGraph.extractorMissing"))?,
        )?;
        let classifier_prompt = format!(
            r#"Determine whether the user explicitly requests a literal word/phrase replacement.
Return only one JSON object with fields if_keyword_replace (string true or false), original, target, doc_scope.
Extract exact original and target literals including spaces. target may be empty for explicit deletion.
Extract doc_scope only if the user explicitly identifies a document or file; otherwise use NONE.
For requests other than literal replacement use false and null for original/target/doc_scope.
User input: {feedback}"#
        );
        let Completion::Text(classification) = model.generate_for_operation(
            "memory_feedback_classify",
            &json!([{"role":"user","content":classifier_prompt}]),
            &Overrides::default(),
        )?
        else {
            return Err(t("cli.feedbackGraph.classifierToolCalls"));
        };
        let start = classification
            .find('{')
            .ok_or_else(|| t("cli.feedbackGraph.classifierNoObject"))?;
        let end = classification
            .rfind('}')
            .filter(|end| *end >= start)
            .ok_or_else(|| t("cli.feedbackGraph.classifierIncompleteObject"))?;
        let mut keyword: Value = serde_json::from_str(&classification[start..=end])
            .map_err(|error| error.to_string())?;
        if keyword["if_keyword_replace"]
            .as_str()
            .is_some_and(|value| value.eq_ignore_ascii_case("true"))
        {
            keyword["kind"] = json!("keyword_replace");
            keyword["validity"] = json!("true");
            // The shared validator intentionally rejects document scopes for
            // local SQLite processing. Graph runtime has source-aware scope
            // filtering, so validate the operation shape with scope disabled
            // and retain the original literal for the graph candidate pass.
            let mut validation_keyword = keyword.clone();
            validation_keyword["doc_scope"] = json!("NONE");
            crate::memos_feedback_runtime::validate_judgements(
                &[validation_keyword],
                &Default::default(),
            )?;
            let original = keyword["original"]
                .as_str()
                .ok_or_else(|| t("cli.feedbackGraph.keywordOriginalMissing"))?;
            let all = self
                .cube
                .text_mem()
                .ok_or_else(|| t("cli.feedbackGraph.textBackendMissing"))?
                .get_all()?;
            let scope = keyword["doc_scope"].as_str().unwrap_or("NONE");
            let ids = all
                .into_iter()
                .filter(|item| {
                    item.memory.contains(original)
                        && (scope.eq_ignore_ascii_case("NONE")
                            || Self::matches_doc_scope(
                                &serde_json::to_value(item).unwrap_or(Value::Null),
                                scope,
                            ))
                })
                .map(|item| item.id)
                .collect::<Vec<_>>();
            plan.candidates = self.nodes(&ids)?;
            plan.judgements = vec![keyword];
            return Ok(plan);
        }
        let info = json!({"user_id":self.config.settings.user_id,"session_id":plan.session_id,"chat_history":payload.history});
        if payload.history.is_empty() {
            plan.extracted = self.extract_feedback(&plan, &info)?;
            return Ok(plan);
        }
        let mut candidates = if payload.retrieved_memory_ids.is_empty() {
            self.vector_candidates(feedback)?
        } else {
            self.nodes(&payload.retrieved_memory_ids)?
                .into_iter()
                .filter(|item| {
                    !item["metadata"]["tags"]
                        .as_array()
                        .is_some_and(|tags| tags.iter().any(|tag| tag == "mode:fast"))
                })
                .collect()
        };
        let supplemental = self.retrieve(feedback, info.as_object().unwrap().clone())?;
        let mut ids = candidates
            .iter()
            .filter_map(|item| item["id"].as_str().map(str::to_owned))
            .collect::<std::collections::BTreeSet<_>>();
        candidates.extend(
            supplemental
                .into_iter()
                .filter(|item| item["id"].as_str().is_some_and(|id| ids.insert(id.into()))),
        );
        candidates = self
            .without_edges(candidates)?
            .into_iter()
            .filter(|item| {
                !item["metadata"]["tags"]
                    .as_array()
                    .is_some_and(|tags| tags.iter().any(|tag| tag == "mode:fast"))
            })
            .collect();
        let prompt_values = candidates.iter().map(|item| json!({"id":item["id"],"memory":item["memory"],"key":item["metadata"]["key"]})).collect::<Vec<_>>();
        let prompt = crate::memos_feedback_runtime::judgement_prompt(
            &payload.history,
            feedback,
            payload.feedback_time.as_deref(),
            &prompt_values,
        );

        let Completion::Text(response) = model.generate_for_operation(
            "memory_feedback",
            &json!([{"role":"user","content":prompt}]),
            &Overrides::default(),
        )?
        else {
            return Err(t("cli.feedbackGraph.judgementToolCalls"));
        };
        let judgements = crate::memos_feedback_runtime::parse_json_array(&response)?;
        let allowed = candidates
            .iter()
            .filter_map(|item| item["id"].as_str())
            .collect();
        crate::memos_feedback_runtime::validate_judgements(&judgements, &allowed)?;
        if judgements.first().and_then(|item| item["kind"].as_str()) == Some("keyword_replace") {
            let original = judgements[0]["original"]
                .as_str()
                .ok_or_else(|| t("cli.feedbackGraph.keywordOriginalMissing"))?;
            let all = self
                .cube
                .text_mem()
                .ok_or_else(|| t("cli.feedbackGraph.textBackendMissing"))?
                .get_all()?;
            let ids = all
                .into_iter()
                .filter(|item| item.memory.contains(original))
                .map(|item| item.id)
                .collect::<Vec<_>>();
            candidates = self.nodes(&ids)?;
        } else if payload.history.is_empty()
            || judgements.first().is_some_and(|item| {
                item["validity"]
                    .as_str()
                    .is_some_and(|value| value.eq_ignore_ascii_case("false"))
                    && item["user_attitude"]
                        .as_str()
                        .is_some_and(|value| value.eq_ignore_ascii_case("irrelevant"))
            })
        {
            plan.extracted = self.extract_feedback(&plan, &info)?;
        }
        plan.candidates = candidates;
        plan.judgements = judgements;
        Ok(plan)
    }

    fn extract_feedback(
        &self,
        plan: &FeedbackGraphPlan,
        info: &Value,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        let session =
            poem_protocol::SessionId::new(&plan.session_id).map_err(|error| error.to_string())?;
        let embedder = crate::memos_reader_factory::embedding_client(&self.reader)?;
        let embed = |text: &str| {
            let batch = embedder
                .embed(&[text.to_owned()])
                .map_err(|reason| poem_memory::SideQueryError::RequestFailed { reason })?;
            let vector = batch.vectors.into_iter().next().ok_or_else(|| {
                poem_memory::SideQueryError::RequestFailed {
                    reason: t("cli.feedbackGraph.readerEmbeddingMissing"),
                }
            })?;
            Ok((
                vector,
                Some(
                    json!({"model":batch.model,"endpoint":batch.endpoint,"used_backup":batch.used_backup,"version":batch.version}),
                ),
            ))
        };
        Ok(crate::memos_reader_factory::read_chat_scene_with_embedding(
            &self.reader,
            &session,
            &json!([[{"role":"user","content":plan.feedback,"chat_time":plan.feedback_time}]]),
            info,
            None,
            crate::memos_reader_factory::ChatReadMode::Fine,
            None,
            None,
            &embed,
        )?
        .into_iter()
        .flatten()
        .collect())
    }

    /// Execute prepared additions and updates with a single graph transaction
    /// and a complete task receipt, including empty/no-op plans.
    pub fn commit_updates(&self, plan: &FeedbackGraphPlan) -> Result<Value, String> {
        self.authorize(true)?;
        if !self.context.allow_write {
            return Err(t("cli.feedbackGraph.writesDisabled"));
        }
        if plan.cube_id != self.config.settings.cube_id {
            return Err(t("cli.feedbackGraph.planCubeMismatch"));
        }
        let allowed = plan
            .candidates
            .iter()
            .filter_map(|candidate| candidate["id"].as_str())
            .collect();
        crate::memos_feedback_runtime::validate_judgements(&plan.judgements, &allowed)?;
        if let Some(record) = self.feedback_result(&plan.task_id)? {
            return Ok(json!({"task_id":plan.task_id,"record":record}));
        }
        let mut updates = Vec::new();
        let mut additions = plan
            .extracted
            .iter()
            .map(|item| serde_json::to_value(item).map_err(|error| error.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        let background = format!(
            "[Feedback update background]: {}\nUser feedback: {}",
            json!(plan.history),
            plan.feedback
        );
        for judgement in plan.judgements.iter().filter(|_| plan.extracted.is_empty()) {
            if !judgement["validity"]
                .as_str()
                .is_some_and(|value| value.eq_ignore_ascii_case("true"))
            {
                continue;
            }
            match judgement["kind"].as_str() {
                Some("keyword_replace") => {
                    let original = judgement["original"]
                        .as_str()
                        .filter(|value| !value.is_empty())
                        .ok_or_else(|| t("cli.feedbackGraph.keywordOriginalMissing"))?;
                    let target = judgement["target"]
                        .as_str()
                        .ok_or_else(|| t("cli.feedbackGraph.keywordTargetMissing"))?;
                    if original == target {
                        continue;
                    }
                    for candidate in &plan.candidates {
                        let old = candidate["memory"]
                            .as_str()
                            .ok_or_else(|| t("cli.feedbackGraph.candidateContentMissing"))?;
                        if !old.contains(original) {
                            continue;
                        }
                        let mut tags = candidate["metadata"]["tags"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default();
                        tags.retain(|tag| tag.as_str() != Some(original));
                        if !target.is_empty()
                            && !tags.iter().any(|tag| tag.as_str() == Some(target))
                        {
                            tags.push(json!(target));
                        }
                        updates.push(json!({"expected":candidate["_source_snapshot"],"allow_edges":true,"fields":{"memory":old.replace(original,target),"tags":tags}}));
                    }
                }
                Some("memory_feedback") => {
                    let Some(text) = judgement["corrected_info"]
                        .as_str()
                        .filter(|text| !text.trim().is_empty())
                    else {
                        continue;
                    };
                    if judgement.get("key").is_none() || judgement.get("tags").is_none() {
                        continue;
                    }
                    if let Some(id) = judgement["target_memory_id"].as_str() {
                        let candidate = plan
                            .candidates
                            .iter()
                            .find(|item| item["id"].as_str() == Some(id))
                            .ok_or_else(|| t("cli.feedbackGraph.targetOutsideCandidates"))?;
                        // PreferenceMemory keeps a denormalized `preference`
                        // field in the upstream graph.  Updating only the
                        // textual body leaves retrieval looking at the old
                        // preference, so carry the corrected value through
                        // the same atomic graph update.
                        let mut fields = json!({"memory":text,"key":judgement["key"],"tags":judgement["tags"],"background":background});
                        if candidate["metadata"]["memory_type"].as_str() == Some("PreferenceMemory")
                        {
                            fields["preference"] = fields["memory"].clone();
                        }
                        updates.push(
                            json!({"expected":candidate["_source_snapshot"],"fields":fields}),
                        );
                    } else {
                        additions.push(json!({"memory":text,"metadata":{"key":judgement["key"],"tags":judgement["tags"],"background":background,
                            "memory_type":"LongTermMemory","status":"activated","type":"fact"}}));
                    }
                }
                Some("irrelevant") => {}
                _ => return Err(t("cli.feedbackGraph.unsupportedOperation")),
            }
        }
        // Upstream default version mode archives non-working memories and
        // creates a replacement; WorkingMemory remains an in-place correction.
        if !self
            .config
            .text_mem
            .feedback
            .as_ref()
            .unwrap()
            .mem_reader
            .memory_version_enabled()
        {
            for update in &mut updates {
                let id = update["expected"]["id"]
                    .as_str()
                    .ok_or_else(|| t("cli.feedbackGraph.snapshotIdMissing"))?;
                let candidate = plan
                    .candidates
                    .iter()
                    .find(|item| item["id"].as_str() == Some(id))
                    .ok_or_else(|| t("cli.feedbackGraph.originalCandidateMissing"))?;
                if candidate["metadata"]["memory_type"].as_str() == Some("WorkingMemory") {
                    continue;
                }
                let mut replacement = candidate.clone();
                replacement
                    .as_object_mut()
                    .ok_or_else(|| t("cli.feedbackGraph.candidateNotObject"))?
                    .remove("_source_snapshot");
                let fields = update["fields"]
                    .as_object()
                    .ok_or_else(|| t("cli.feedbackGraph.updateFieldsMissing"))?;
                replacement["memory"] = fields["memory"].clone();
                for (key, value) in fields {
                    if key != "memory" {
                        replacement["metadata"][key] = value.clone();
                    }
                }
                if candidate["metadata"]["memory_type"].as_str() == Some("PreferenceMemory") {
                    replacement["metadata"]["preference"] = replacement["memory"].clone();
                }
                replacement["metadata"]["covered_history"] = json!(id);
                replacement["metadata"]["status"] = json!("activated");
                replacement["metadata"]
                    .as_object_mut()
                    .unwrap()
                    .remove("created_at");
                replacement["metadata"]
                    .as_object_mut()
                    .unwrap()
                    .remove("updated_at");
                replacement["feedback_replaces"] = json!(id);
                replacement["origin_memory"] = candidate["memory"].clone();
                additions.push(replacement);
                update["fields"] = json!({"memory":candidate["memory"],"status":"archived"});
                update["archive_only"] = json!(true);
            }
        }
        for (index, addition) in additions.iter_mut().enumerate() {
            let identity = json!([
                self.config.settings.user_id,
                self.config.settings.cube_id,
                plan.task_id,
                index
            ]);
            addition["id"] = json!(
                uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, identity.to_string().as_bytes())
                    .to_string()
            );
            let metadata = addition["metadata"]
                .as_object_mut()
                .ok_or_else(|| t("cli.feedbackGraph.additionMetadataMissing"))?;
            for (key, value) in self.scope() {
                metadata.insert(key, value);
            }
            let mut sources = metadata
                .get("sources")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            sources.insert(0,json!({"type":"feedback","role":"user","content":plan.feedback,"chat_time":plan.feedback_time}));
            metadata.insert("sources".into(), json!(sources));
            metadata.insert("background".into(), json!(background));
            metadata.insert("session_id".into(), json!(plan.session_id));
            metadata.entry("status").or_insert(json!("activated"));
            metadata
                .entry("memory_type")
                .or_insert(json!("LongTermMemory"));
        }
        let texts = updates
            .iter()
            .map(|update| &update["fields"]["memory"])
            .chain(additions.iter().map(|item| &item["memory"]))
            .map(|text| {
                text.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| t("cli.feedbackGraph.textMissing"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if texts.iter().any(|text| text.trim().is_empty()) {
            return Err(t("cli.feedbackGraph.emptyReplacement"));
        }
        if !texts.is_empty() {
            let batch =
                crate::memos_reader_factory::embedding_client(&self.reader)?.embed(&texts)?;
            if batch.vectors.len() != texts.len() {
                return Err(t("cli.feedbackGraph.embeddingCountMismatch"));
            }
            let mut vectors = batch.vectors.into_iter();
            for update in &mut updates {
                update["fields"]["embedding"] = json!(vectors.next().unwrap());
                update["fields"]["embedding_model"] = json!(batch.model);
                update["fields"]["embedding_endpoint"] = json!(batch.endpoint);
                update["fields"]["embedding_used_backup"] = json!(batch.used_backup);
            }
            for addition in &mut additions {
                addition["metadata"]["embedding"] = json!(vectors.next().unwrap());
                addition["metadata"]["embedding_model"] = json!(batch.model);
                addition["metadata"]["embedding_endpoint"] = json!(batch.endpoint);
                addition["metadata"]["embedding_used_backup"] = json!(batch.used_backup);
            }
        }
        if !additions.is_empty()
            && self
                .config
                .text_mem
                .feedback
                .as_ref()
                .unwrap()
                .settings
                .reorganize
                .unwrap_or(false)
        {
            return Err(t("cli.feedbackGraph.reorganizeRequired"));
        }
        let session =
            poem_protocol::SessionId::new(&plan.session_id).map_err(|error| error.to_string())?;
        let facade = MosFacade::new(self.context.clone(), session);
        let current = facade
            .configured_cube_config(&self.config.settings.cube_id, true)
            .map_err(|error| error.to_string())?;
        if current.to_value() != self.config.to_value() {
            return Err(t("cli.feedbackGraph.cubeConfigChanged"));
        }
        self.authorize(true)?;
        let record = if self.graph_config().neo4j_config().is_some() {
            self.neo4j()?.apply_feedback_plan_scoped(
                &plan.task_id,
                &updates,
                &additions,
                &self.scope(),
            )?
        } else {
            self.call(json!({"operation":"apply_feedback_plan","task_id":plan.task_id,"data":{"updates":updates,"additions":additions}}))?
        };
        Ok(json!({"task_id":plan.task_id,"record":record}))
    }
}

pub fn prepare_task(
    context: &CliContext,
    message: &ScheduleMessageItem,
) -> Result<FeedbackGraphPlan, String> {
    let payload = FeedbackTaskPayload::from_content(&message.content)?;
    let session = payload
        .session_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
        .unwrap_or(&message.session_id);
    let session = poem_protocol::SessionId::new(session).map_err(|error| error.to_string())?;
    let facade = MosFacade::new(context.clone(), session);
    let config = facade
        .configured_cube_config(&message.mem_cube_id, false)
        .map_err(|error| error.to_string())?;
    FeedbackGraphRuntime::new(context, config)?.prepare(message, &payload)
}

pub fn process_task(context: &CliContext, message: &ScheduleMessageItem) -> Result<Value, String> {
    if !context.allow_write {
        return Err(t("cli.feedbackGraph.writesDisabled"));
    }
    let payload = FeedbackTaskPayload::from_content(&message.content)?;
    let session = payload
        .session_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
        .unwrap_or(&message.session_id);
    let session = poem_protocol::SessionId::new(session).map_err(|error| error.to_string())?;
    let facade = MosFacade::new(context.clone(), session);
    let config = facade
        .configured_cube_config(&message.mem_cube_id, true)
        .map_err(|error| error.to_string())?;
    if message.user_id != config.settings.user_id {
        return Err(t("cli.feedbackGraph.userMismatch"));
    }
    let runtime = FeedbackGraphRuntime::new(context, config)?;
    let task = payload.task_id.as_deref().unwrap_or(&message.item_id);
    if let Some(record) = runtime.feedback_result(task)? {
        return Ok(json!({"task_id":task,"record":record}));
    }
    let plan = runtime.prepare(message, &payload)?;
    let result = runtime.commit_updates(&plan)?;
    // Python's FeedbackMessageHandler emits one knowledgeBaseUpdate web event
    // after a successful semantic commit. Keep the event durable and
    // idempotent so retries after a lease loss cannot duplicate it.
    submit_feedback_web_log(context, message, &result)?;
    Ok(result)
}

fn submit_feedback_web_log(
    context: &CliContext,
    message: &ScheduleMessageItem,
    result: &Value,
) -> Result<(), String> {
    let record = result.get("record").and_then(Value::as_object);
    let mut changes = Vec::new();
    for (operation, key) in [("ADD", "add"), ("UPDATE", "update")] {
        let Some(items) = record.and_then(|r| r.get(key)).and_then(Value::as_array) else {
            continue;
        };
        for item in items {
            let id = item.get("id").and_then(Value::as_str).unwrap_or("");
            let content = item
                .get("memory")
                .or_else(|| item.get("text"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if id.is_empty() || content.is_empty() {
                continue;
            }
            changes.push(json!({
                "log_source":"KNOWLEDGE_BASE_LOG", "trigger_source":"Feedback",
                "operation":operation, "memory_id":id, "content":content,
                "original_content":item.get("origin_memory").or_else(|| item.get("old_memory")),
                "source_doc_id":item.get("source_doc_id")
            }));
        }
    }
    if changes.is_empty() {
        return Ok(());
    }
    let user = message.user_id.clone();
    let cube = message.mem_cube_id.clone();
    let session_id = payload_session(message, result)?;
    let access = crate::memory::memory_access_context(context, &session_id);
    let path = crate::memory::persistent_memory_database_path(context);
    let event_id = format!(
        "{}:web-log",
        result
            .get("task_id")
            .and_then(Value::as_str)
            .unwrap_or(&message.item_id)
    );
    let event = json!({"item_id":event_id,"task_id":message.task_id,"user_id":user,
        "mem_cube_id":cube,"label":"knowledgeBaseUpdate","from_memory_type":"UserInput",
        "to_memory_type":"LongTermMemory","log_content":format!("Knowledge Base Memory Update: {} changes.",changes.len()),
        "memcube_log_content":changes,"metadata":null,"memory_len":changes.len(),
        "timestamp":chrono::Utc::now().to_rfc3339()});
    crate::memory::run_memory_async(
        async move {
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            store
                .submit_memory_events(&access, &user, &cube, &[event])
                .await
        },
        context.timeout,
    )
    .map_err(|e| e.to_string())
}

fn payload_session(
    message: &ScheduleMessageItem,
    result: &Value,
) -> Result<poem_protocol::SessionId, String> {
    let session = result
        .get("session_id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .or_else(|| (!message.session_id.trim().is_empty()).then_some(message.session_id.as_str()))
        .ok_or_else(|| t("cli.feedbackGraph.webLogSessionMissing"))?;
    poem_protocol::SessionId::new(session).map_err(|e| e.to_string())
}
/// Bind the CLI's feedback-as-text-slot convention to the same native graph
/// lifecycle used by Tree memory. Upstream BaseMemFeedback itself only exposes
/// process_feedback; ordinary Cube CRUD here is an explicit local extension,
/// while semantic corrections remain on the feedback task processor.
pub fn textual_from_config(
    context: &CliContext,
    component: &poem_config::memos_cube_config::MemoryConfigFactory,
    owner: &str,
    cube_id: &str,
) -> Result<poem_memory::memos_cube::TextualMemory, String> {
    let config = GeneralMemCubeConfig {
        settings: poem_config::memos_cube_config::CubeSettings {
            user_id: owner.to_owned(),
            cube_id: cube_id.to_owned(),
            ..Default::default()
        },
        text_mem: component.clone(),
        act_mem: Default::default(),
        para_mem: Default::default(),
        pref_mem: Default::default(),
    };
    FeedbackGraphRuntime::new(context, config)?
        .cube
        .text_mem()
        .cloned()
        .ok_or_else(|| t("cli.feedbackGraph.lifecycleBackendMissing"))
}
