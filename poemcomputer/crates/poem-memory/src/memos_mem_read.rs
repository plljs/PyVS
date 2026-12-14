//! MemOS enhanced-reader persistence and cleanup plan.
use crate::{memos::TextualMemoryItem, memos_scheduler::ScheduleMessageItem};
use std::collections::BTreeSet;

#[derive(Clone, Copy)]
pub struct ReaderSettings {
    pub save_rawfile: bool,
    pub version_switch: bool,
    pub reorganize: bool,
}
pub trait MemReadServices: Send + Sync {
    /// Return authorized canonical snapshots; permission failures are errors.
    fn get(
        &self,
        task: &ScheduleMessageItem,
        id: &str,
    ) -> Result<Option<TextualMemoryItem>, String>;
    fn settings(&self, task: &ScheduleMessageItem) -> Result<ReaderSettings, String>;
    /// The original task carries custom tags, history, upload-skill and user context.
    fn fine_transfer(
        &self,
        task: &ScheduleMessageItem,
        original: &[TextualMemoryItem],
    ) -> Result<Vec<Vec<TextualMemoryItem>>, String>;
    /// Atomically apply the plan with ownership/revision checks, durable followup
    /// and logs. Return success only after storage and refresh have completed.
    fn commit(&self, task: &ScheduleMessageItem, plan: &ReadPersistencePlan) -> Result<(), String>;
}
pub struct MemReadHandler {
    services: std::sync::Arc<dyn MemReadServices>,
}
impl MemReadHandler {
    pub fn new(services: std::sync::Arc<dyn MemReadServices>) -> Self {
        Self { services }
    }
    fn ids(task: &ScheduleMessageItem) -> Result<Vec<String>, String> {
        task.validate()?;
        if task.label != "mem_read" {
            return Err("reader handler received another task label".into());
        }
        let ids: Vec<String> = serde_json::from_str(&task.content)
            .map_err(|error| format!("invalid reader task IDs: {error}"))?;
        if ids.iter().any(|id| id.trim().is_empty()) {
            return Err("reader task has an empty memory ID".into());
        }
        Ok(ids)
    }
    fn process(
        &self,
        task: &ScheduleMessageItem,
        ids: &[String],
    ) -> Result<serde_json::Value, String> {
        let mut original = Vec::new();
        let mut missing = Vec::new();
        let mut seen = BTreeSet::new();
        for id in ids {
            if !seen.insert(id) {
                continue;
            }
            match self.services.get(task, id)? {
                Some(item) => {
                    if item.id != *id {
                        return Err("reader service returned a different source ID".into());
                    }
                    original.push(item);
                }
                None => missing.push(id.clone()),
            }
        }
        if original.is_empty() {
            return Ok(
                serde_json::json!({"item_id":task.item_id,"enhanced_ids":[],"missing_ids":missing}),
            );
        }
        let settings = self.services.settings(task)?;
        prepare_read_plan(
            task,
            &original,
            vec![],
            settings.save_rawfile,
            settings.version_switch,
            false,
        )?;
        let processed = self.services.fine_transfer(task, &original)?;
        let plan = prepare_read_plan(
            task,
            &original,
            processed,
            settings.save_rawfile,
            settings.version_switch,
            settings.reorganize,
        )?;
        self.services.commit(task, &plan)?;
        Ok(
            serde_json::json!({"item_id":task.item_id,"enhanced_ids":plan.enhanced.iter().map(|item|&item.id).collect::<Vec<_>>(),"missing_ids":missing}),
        )
    }
}
impl crate::memos_dispatcher::MessageHandler for MemReadHandler {
    fn handle(&self, tasks: &[ScheduleMessageItem]) -> Result<serde_json::Value, String> {
        // All shapes are checked before the first authorized read/model call.
        let inputs = tasks.iter().map(Self::ids).collect::<Result<Vec<_>, _>>()?;
        let mut output = Vec::new();
        let mut failures = Vec::new();
        for chunk in (0..tasks.len()).collect::<Vec<_>>().chunks(8) {
            let results = std::thread::scope(|scope| {
                let workers = chunk
                    .iter()
                    .map(|&index| {
                        let inputs = &inputs;
                        scope.spawn(move || {
                            let result =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    self.process(&tasks[index], &inputs[index])
                                }))
                                .unwrap_or_else(|_| Err("reader task service panicked".into()));
                            (index, result)
                        })
                    })
                    .collect::<Vec<_>>();
                workers
                    .into_iter()
                    .map(|worker| worker.join().expect("reader worker catches service panics"))
                    .collect::<Vec<_>>()
            });
            for (index, result) in results {
                match result {
                    Ok(value) => output.push(value),
                    Err(error) => failures.push(format!("{}: {error}", tasks[index].item_id)),
                }
            }
        }
        if !failures.is_empty() {
            return Err(format!("reader batch failed: {}", failures.join("; ")));
        }
        Ok(serde_json::json!(output))
    }
}

/// Upstream uses the first matching working binding per background field.
pub fn extract_working_binding_ids(items: &[TextualMemoryItem]) -> BTreeSet<String> {
    let pattern = regex::Regex::new(r"\[working_binding:([0-9a-fA-F-]{36})\]")
        .expect("constant binding pattern");
    items
        .iter()
        .filter_map(|item| item.metadata["background"].as_str())
        .filter_map(|background| {
            pattern
                .captures(background)
                .map(|capture| capture[1].to_string())
        })
        .collect()
}
pub struct ReadPersistencePlan {
    pub task: ScheduleMessageItem,
    pub source_versions: Vec<(String, u64)>,
    pub enhanced: Vec<TextualMemoryItem>,
    pub raw_files: Vec<TextualMemoryItem>,
    pub delete_ids: Vec<String>,
    pub replacement_ids: Vec<String>,
    pub archive_ids: BTreeSet<String>,
    pub soft_delete: bool,
    pub organize: Option<ScheduleMessageItem>,
    pub edges: Vec<(String, String, String)>,
}
/// MultiModalStructReader raw-file adjacency: stable chunk-index order, with
/// missing indexes last. Keep caller order and all non-raw items unchanged.
pub fn relate_rawfile_memories(items: &mut [TextualMemoryItem]) -> Result<(), String> {
    let mut groups = std::collections::BTreeMap::<String, Vec<(usize, Option<i64>)>>::new();
    for (position, item) in items.iter().enumerate() {
        if item.metadata["memory_type"] != "RawFileMemory" {
            continue;
        }
        let source = &item.metadata["sources"][0];
        // FileContentParser emits top-level chunk_index; older raw-file
        // records can carry it inside file_info instead.
        let nested = &source["file_info"]["chunk_index"];
        let value = if nested.is_null() {
            &source["chunk_index"]
        } else {
            nested
        };
        let index = if value.is_null() {
            None
        } else {
            Some(
                value
                    .as_i64()
                    .ok_or("raw-file chunk_index must be an integer")?,
            )
        };
        groups
            .entry(crate::memos_file_source::document_identity(source)?)
            .or_default()
            .push((position, index));
    }
    for positions in groups.values_mut() {
        for (position, _) in positions.iter() {
            let metadata = items[*position]
                .metadata
                .as_object_mut()
                .ok_or("raw-file metadata must be an object")?;
            metadata.remove("following_id");
            metadata.remove("preceding_id");
        }
        // Option ordering puts absent indices first; explicitly invert that part.
        positions.sort_by_key(|(_, index)| (index.is_none(), index.unwrap_or_default()));
        for pair in positions.windows(2) {
            let current = pair[0].0;
            let next = pair[1].0;
            let current_id = items[current].id.clone();
            let next_id = items[next].id.clone();
            items[current].metadata["following_id"] = serde_json::json!(next_id);
            items[next].metadata["preceding_id"] = serde_json::json!(current_id);
        }
    }
    Ok(())
}
/// TreeTextMemory.add_rawfile_nodes_n_edges: local summaries only, and
/// FOLLOWING/PRECEDING links only between raw chunks in this output batch.
pub fn rawfile_edges(
    raw_files: &[TextualMemoryItem],
    enhanced: &[TextualMemoryItem],
) -> Result<Vec<(String, String, String)>, String> {
    let raw_ids = raw_files
        .iter()
        .map(|item| item.id.as_str())
        .collect::<BTreeSet<_>>();
    let enhanced_ids = enhanced
        .iter()
        .map(|item| item.id.as_str())
        .collect::<BTreeSet<_>>();
    if raw_ids.len() != raw_files.len() || raw_ids.iter().any(|id| id.trim().is_empty()) {
        return Err("invalid raw-file node IDs".into());
    }
    let mut edges = BTreeSet::new();
    for item in raw_files {
        if let Some(value) = item
            .metadata
            .get("summary_ids")
            .filter(|value| !value.is_null())
        {
            let ids = value
                .as_array()
                .ok_or("raw-file summary_ids must be a list")?;
            for id in ids {
                let id = id.as_str().ok_or("raw-file summary ID must be a string")?;
                if enhanced_ids.contains(id) {
                    edges.insert((id.to_string(), item.id.clone(), "MATERIAL".into()));
                    edges.insert((item.id.clone(), id.to_string(), "SUMMARY".into()));
                }
            }
        }
        for (field, relation) in [("following_id", "FOLLOWING"), ("preceding_id", "PRECEDING")] {
            if let Some(value) = item.metadata.get(field).filter(|value| !value.is_null()) {
                let id = value
                    .as_str()
                    .ok_or("raw-file adjacent ID must be a string")?;
                if raw_ids.contains(id) {
                    edges.insert((item.id.clone(), id.to_string(), relation.into()));
                }
            }
        }
    }
    Ok(edges.into_iter().collect())
}
/// Prepare the complete reader output before a storage adapter mutates records.
/// Adapters must authorize every ID and apply revision fences to cleanup.
pub fn prepare_read_plan(
    task: &ScheduleMessageItem,
    original: &[TextualMemoryItem],
    processed: Vec<Vec<TextualMemoryItem>>,
    save_rawfile: bool,
    version_switch: bool,
    reorganize: bool,
) -> Result<ReadPersistencePlan, String> {
    task.validate()?;
    if task.label != "mem_read" {
        return Err("reader plan received another task label".into());
    }
    let requested: Vec<String> = serde_json::from_str(&task.content)
        .map_err(|error| format!("invalid reader task IDs: {error}"))?;
    if requested.iter().any(|id| id.trim().is_empty()) {
        return Err("reader task has an empty memory ID".into());
    }
    if original.iter().any(|item| !requested.contains(&item.id)) {
        return Err("reader input contains an unrequested memory".into());
    }
    let mut source_versions = Vec::new();
    let mut original_ids = BTreeSet::new();
    for item in original {
        if !original_ids.insert(item.id.clone()) {
            return Err("reader input contains duplicate source memories".into());
        }
        let version = item.metadata["version"]
            .as_u64()
            .filter(|version| *version > 0)
            .ok_or("reader source revision is missing or invalid")?;
        source_versions.push((item.id.clone(), version));
    }
    let mut enhanced = Vec::new();
    let mut raw_files = Vec::new();
    let mut replacement_ids = Vec::new();
    let mut archive_ids = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for item in processed.into_iter().flatten() {
        if !item.metadata.is_object() {
            return Err("reader output metadata must be an object".into());
        }
        if original.is_empty() {
            return Err("reader output has no source snapshot".into());
        }
        if item.id.trim().is_empty() || !ids.insert(item.id.clone()) {
            return Err("reader output has an empty or duplicate memory ID".into());
        }
        let kind = item.metadata["memory_type"].as_str();
        if matches!(kind, Some("UserMemory" | "LongTermMemory")) {
            replacement_ids.push(item.id.clone());
        }
        if kind == Some("RawFileMemory") {
            if save_rawfile {
                raw_files.push(item);
            }
            continue;
        }
        if !version_switch {
            match &item.metadata["info"]["merged_from"] {
                serde_json::Value::String(id) if !id.is_empty() => {
                    archive_ids.insert(id.clone());
                }
                serde_json::Value::Array(values) => {
                    for value in values {
                        if let Some(id) = value.as_str().filter(|id| !id.is_empty()) {
                            archive_ids.insert(id.into());
                        }
                    }
                }
                _ => {}
            }
        }
        enhanced.push(item);
    }
    let bindings = extract_working_binding_ids(original);
    let mut delete_ids = Vec::new();
    let mut seen = BTreeSet::new();
    for id in requested
        .into_iter()
        .filter(|id| original_ids.contains(id))
        .chain(bindings)
    {
        if seen.insert(id.clone()) {
            delete_ids.push(id);
        }
    }
    // A replacement must never also be a cleanup target.
    if enhanced
        .iter()
        .chain(&raw_files)
        .any(|item| seen.contains(&item.id))
    {
        return Err("reader replacement conflicts with cleanup target".into());
    }
    let organize = if reorganize && !enhanced.is_empty() {
        let mut followup = task.clone();
        followup.item_id = format!("{}:mem_organize", task.item_id);
        followup.label = "mem_organize".into();
        followup.content =
            serde_json::to_string(&enhanced.iter().map(|item| &item.id).collect::<Vec<_>>())
                .map_err(|error| error.to_string())?;
        Some(followup)
    } else {
        None
    };
    relate_rawfile_memories(&mut raw_files)?;
    let edges = rawfile_edges(&raw_files, &enhanced)?;
    Ok(ReadPersistencePlan {
        task: task.clone(),
        source_versions,
        enhanced,
        raw_files,
        delete_ids,
        replacement_ids,
        archive_ids,
        soft_delete: version_switch,
        organize,
        edges,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memos_dispatcher::MessageHandler;
    use serde_json::json;
    #[test]
    fn raw_file_graph_matches_upstream_directions_and_local_filters() {
        let mut summary = TextualMemoryItem::new("summary");
        summary.id = "summary".into();
        let mut first = TextualMemoryItem::new("chunk one");
        first.id = "first".into();
        first.metadata = json!({"summary_ids":["summary","summary","foreign"],"following_id":"second","preceding_id":"outside"});
        let mut second = TextualMemoryItem::new("chunk two");
        second.id = "second".into();
        second.metadata = json!({"preceding_id":"first","following_id":"outside"});
        let edges = rawfile_edges(&[first.clone(), second], &[summary]).unwrap();
        assert_eq!(
            edges,
            vec![
                ("first".into(), "second".into(), "FOLLOWING".into()),
                ("first".into(), "summary".into(), "SUMMARY".into()),
                ("second".into(), "first".into(), "PRECEDING".into()),
                ("summary".into(), "first".into(), "MATERIAL".into())
            ]
        );
        first.metadata["summary_ids"] = json!("summary");
        assert!(rawfile_edges(&[first], &[]).is_err());
    }
    struct Services {
        reads: std::sync::atomic::AtomicUsize,
        commits: std::sync::Mutex<Vec<String>>,
    }
    impl MemReadServices for Services {
        fn get(
            &self,
            _: &ScheduleMessageItem,
            id: &str,
        ) -> Result<Option<TextualMemoryItem>, String> {
            self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if id == "missing" {
                return Ok(None);
            }
            let mut item = TextualMemoryItem::new("source");
            item.id = id.into();
            item.metadata = json!({"version":5});
            Ok(Some(item))
        }
        fn settings(&self, _: &ScheduleMessageItem) -> Result<ReaderSettings, String> {
            Ok(ReaderSettings {
                save_rawfile: true,
                version_switch: true,
                reorganize: true,
            })
        }
        fn fine_transfer(
            &self,
            task: &ScheduleMessageItem,
            original: &[TextualMemoryItem],
        ) -> Result<Vec<Vec<TextualMemoryItem>>, String> {
            assert_eq!(original.len(), 1);
            assert_eq!(
                task.user_context.as_ref().unwrap().project_id.as_deref(),
                Some("project")
            );
            if task.info.as_ref().unwrap().get("fail") == Some(&json!(true)) {
                return Err("controlled reader failure".into());
            }
            let mut item = TextualMemoryItem::new("enhanced");
            item.id = format!("{}:enhanced", task.item_id);
            item.metadata = json!({"memory_type":"LongTermMemory"});
            Ok(vec![vec![item]])
        }
        fn commit(
            &self,
            task: &ScheduleMessageItem,
            plan: &ReadPersistencePlan,
        ) -> Result<(), String> {
            assert_eq!(plan.source_versions, [("source".into(), 5)]);
            assert_eq!(plan.delete_ids, ["source"]);
            assert!(plan.soft_delete);
            assert_eq!(plan.organize.as_ref().unwrap().session_id, task.session_id);
            self.commits.lock().unwrap().push(task.item_id.clone());
            Ok(())
        }
    }
    fn read_task(index: usize) -> ScheduleMessageItem {
        serde_json::from_value(json!({"item_id":format!("read-{index}"),"user_id":"alice","mem_cube_id":"cube","session_id":"session","label":"mem_read","content":"[\"source\",\"missing\",\"source\"]","info":{},"user_context":{"project_id":"project"}})).unwrap()
    }
    #[test]
    fn reader_handler_validates_whole_batch_and_commits_complete_plan() {
        let services = std::sync::Arc::new(Services {
            reads: 0.into(),
            commits: Default::default(),
        });
        let handler = MemReadHandler::new(services.clone());
        let task = read_task(0);
        let mut invalid = read_task(1);
        invalid.content = "{}".into();
        assert!(handler.handle(&[task.clone(), invalid]).is_err());
        assert_eq!(services.reads.load(std::sync::atomic::Ordering::SeqCst), 0);
        let result = handler.handle(&[task]).unwrap();
        assert_eq!(result[0]["missing_ids"], json!(["missing"]));
        assert_eq!(result[0]["enhanced_ids"], json!(["read-0:enhanced"]));
        assert_eq!(*services.commits.lock().unwrap(), ["read-0"]);
    }
    #[test]
    fn reader_handler_failure_does_not_commit_failed_task_or_skip_siblings() {
        let services = std::sync::Arc::new(Services {
            reads: 0.into(),
            commits: Default::default(),
        });
        let handler = MemReadHandler::new(services.clone());
        let mut tasks = (0..17).map(read_task).collect::<Vec<_>>();
        tasks[0]
            .info
            .as_mut()
            .unwrap()
            .insert("fail".into(), json!(true));
        assert!(
            handler
                .handle(&tasks)
                .unwrap_err()
                .contains("read-0: controlled reader failure")
        );
        let commits = services.commits.lock().unwrap();
        assert_eq!(commits.len(), 16);
        assert!(!commits.contains(&"read-0".into()));
        assert_eq!(services.reads.load(std::sync::atomic::Ordering::SeqCst), 34);
    }
    #[test]
    fn reader_plan_preserves_bindings_versions_and_followup_context() {
        let task:ScheduleMessageItem=serde_json::from_value(json!({"item_id":"read","user_id":"alice","mem_cube_id":"cube","session_id":"session","label":"mem_read","content":"[\"raw\",\"raw\"]","task_id":"business","user_context":{"project_id":"project"}})).unwrap();
        let mut original = TextualMemoryItem::new("raw");
        original.id = "raw".into();
        original.metadata = json!({"version":1,"background":"[working_binding:11111111-1111-1111-1111-111111111111] [working_binding:22222222-2222-2222-2222-222222222222]"});
        let mut enhanced = TextualMemoryItem::new("summary");
        enhanced.id = "enhanced".into();
        enhanced.metadata = json!({"memory_type":"LongTermMemory","info":{"merged_from":["old"]}});
        let mut rawfile = TextualMemoryItem::new("file");
        rawfile.id = "file".into();
        rawfile.metadata = json!({"memory_type":"RawFileMemory"});
        let plan = prepare_read_plan(
            &task,
            &[original.clone()],
            vec![vec![enhanced.clone(), rawfile.clone()]],
            true,
            false,
            true,
        )
        .unwrap();
        assert_eq!(plan.enhanced.len(), 1);
        assert_eq!(plan.raw_files.len(), 1);
        assert_eq!(
            plan.delete_ids,
            ["raw", "11111111-1111-1111-1111-111111111111"]
        );
        assert_eq!(plan.archive_ids, BTreeSet::from(["old".into()]));
        let followup = plan.organize.unwrap();
        assert_eq!(followup.session_id, task.session_id);
        assert_eq!(followup.task_id, task.task_id);
        assert_eq!(followup.user_context, task.user_context);
        assert_eq!(followup.item_id, "read:mem_organize");
        assert_eq!(followup.content, "[\"enhanced\"]");
        let versioned = prepare_read_plan(
            &task,
            &[original],
            vec![vec![enhanced, rawfile]],
            false,
            true,
            false,
        )
        .unwrap();
        assert!(versioned.soft_delete);
        assert!(versioned.archive_ids.is_empty());
        assert!(versioned.raw_files.is_empty());
        assert_eq!(versioned.replacement_ids, ["enhanced"]);
        assert!(versioned.organize.is_none());
    }
    #[test]
    fn reader_plan_rejects_unrequested_duplicate_and_cleanup_conflicts() {
        let task:ScheduleMessageItem=serde_json::from_value(json!({"user_id":"alice","mem_cube_id":"cube","label":"mem_read","content":"[\"original\"]"})).unwrap();
        let mut item = TextualMemoryItem::new("text");
        item.id = "original".into();
        let original = item.clone();
        assert!(
            prepare_read_plan(
                &task,
                &[original.clone()],
                vec![vec![item.clone()]],
                true,
                false,
                true
            )
            .err()
            .unwrap()
            .contains("cleanup target")
        );
        item.id = "foreign".into();
        assert!(prepare_read_plan(&task, &[item.clone()], vec![], true, false, true).is_err());
        assert!(
            prepare_read_plan(
                &task,
                &[original.clone()],
                vec![vec![item.clone(), item.clone()]],
                true,
                false,
                true
            )
            .err()
            .unwrap()
            .contains("duplicate memory ID")
        );
        item.metadata = json!([]);
        assert!(
            prepare_read_plan(&task, &[original], vec![vec![item]], true, false, true)
                .err()
                .unwrap()
                .contains("metadata must be an object")
        );
    }
    #[test]
    fn reader_cleanup_requires_source_revisions_and_skips_missing_ids() {
        let task:ScheduleMessageItem=serde_json::from_value(json!({"user_id":"alice","mem_cube_id":"cube","label":"mem_read","content":"[\"present\",\"missing\"]"})).unwrap();
        let mut source = TextualMemoryItem::new("source");
        source.id = "present".into();
        source.metadata = json!({"version":7});
        let plan =
            prepare_read_plan(&task, &[source.clone()], vec![], false, false, false).unwrap();
        assert_eq!(plan.source_versions, [("present".into(), 7)]);
        assert_eq!(plan.delete_ids, ["present"]);
        source.metadata["version"] = json!(0);
        assert!(prepare_read_plan(&task, &[source.clone()], vec![], false, false, false).is_err());
        source.metadata["version"] = json!("7");
        assert!(prepare_read_plan(&task, &[source], vec![], false, false, false).is_err());
        let empty = prepare_read_plan(&task, &[], vec![], false, false, false).unwrap();
        assert!(empty.delete_ids.is_empty());
    }
}
#[cfg(test)]
mod raw_adjacency_tests {
    use super::*;
    use serde_json::json;
    fn raw(id: &str, index: serde_json::Value) -> TextualMemoryItem {
        let mut item = TextualMemoryItem::new(id);
        item.id = id.into();
        item.metadata =
            json!({"memory_type":"RawFileMemory","sources":[{"file_info":{"chunk_index":index}}]});
        item
    }
    #[test]
    fn stable_chunk_order_preserves_input_positions() {
        let mut items = vec![
            raw("third", json!(3)),
            TextualMemoryItem::new("summary"),
            raw("first", json!(1)),
            raw("equal", json!(1)),
            raw("missing", json!(null)),
        ];
        let before = items[1].clone();
        relate_rawfile_memories(&mut items).unwrap();
        assert_eq!(
            items
                .iter()
                .map(|item| item.memory.as_str())
                .collect::<Vec<_>>(),
            ["third", "summary", "first", "equal", "missing"]
        );
        assert_eq!(items[1].metadata, before.metadata);
        assert_eq!(items[2].metadata["following_id"], "equal");
        assert_eq!(items[3].metadata["following_id"], "third");
        assert_eq!(items[0].metadata["preceding_id"], "equal");
        assert_eq!(items[0].metadata["following_id"], "missing");
        assert_eq!(items[4].metadata["preceding_id"], "third");
        assert!(items[2].metadata["preceding_id"].is_null());
        assert!(items[4].metadata["following_id"].is_null());
        assert_eq!(
            rawfile_edges(
                &[
                    items[0].clone(),
                    items[2].clone(),
                    items[3].clone(),
                    items[4].clone()
                ],
                &[]
            )
            .unwrap()
            .len(),
            6
        );
    }
    #[test]
    fn invalid_index_does_not_partially_mutate() {
        let mut items = vec![raw("first", json!(1)), raw("invalid", json!("2"))];
        assert!(relate_rawfile_memories(&mut items).is_err());
        assert!(items[0].metadata["following_id"].is_null());
    }
}
#[cfg(test)]
mod raw_document_isolation_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn separate_files_never_acquire_cross_document_edges() {
        let mut items = Vec::new();
        for (id, file, index) in [
            ("b1", "b.md", 1),
            ("a0", "a.md", 0),
            ("b0", "b.md", 0),
            ("a1", "a.md", 1),
        ] {
            let mut item = TextualMemoryItem::new(id);
            item.id = id.into();
            item.metadata = json!({"memory_type":"RawFileMemory","following_id":"stale","preceding_id":"stale","sources":[{"type":"file","doc_path":file,"chunk_index":index,"file_info":{"filename":file}}]});
            items.push(item);
        }
        relate_rawfile_memories(&mut items).unwrap();
        assert_eq!(items[1].metadata["following_id"], "a1");
        assert_eq!(items[2].metadata["following_id"], "b1");
        assert!(items[0].metadata["following_id"].is_null());
        assert!(items[1].metadata["preceding_id"].is_null());
        let edges = rawfile_edges(&items, &[]).unwrap();
        assert_eq!(edges.len(), 4);
        assert!(
            !edges
                .iter()
                .any(|(from, to, _)| from.starts_with('a') != to.starts_with('a'))
        );
    }
}
