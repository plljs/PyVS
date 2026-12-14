//! Searcher._retrieve_paths scheduling: five workers, submitted-path result order.
use serde_json::{Map, Value};
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchPath {
    Working,
    LongTermAndUser,
    Internet,
    Keyword,
    Tool,
    Skill,
    Preference,
}
pub trait MemoryPathBackend: Sync {
    fn recall(
        &self,
        scope: &str,
        top_k: usize,
    ) -> Result<Vec<crate::memos::TextualMemoryItem>, String>;
    fn rerank(
        &self,
        items: Vec<crate::memos::TextualMemoryItem>,
        top_k: usize,
    ) -> Result<Vec<(crate::memos::TextualMemoryItem, f64)>, String>;
    fn summary_edges(&self, id: &str) -> Result<Vec<Value>, String>;
}
pub fn execute_memory_path(
    backend: &dyn MemoryPathBackend,
    path: SearchPath,
    memory_type: &str,
    top_k: usize,
    rerank: bool,
) -> Result<Vec<(crate::memos::TextualMemoryItem, f64)>, String> {
    let scopes = memory_scopes(path, memory_type, top_k)?;
    if scopes.is_empty() && path != SearchPath::Tool {
        return Ok(vec![]);
    }
    let batches = std::thread::scope(|scope| {
        let tasks = scopes
            .iter()
            .map(|(name, quota)| scope.spawn(move || backend.recall(name, *quota)))
            .collect::<Vec<_>>();
        // Join every submitted task before propagating an error.
        let results = tasks
            .into_iter()
            .map(|task| {
                task.join()
                    .unwrap_or_else(|_| Err("memory path recall panicked".into()))
            })
            .collect::<Vec<_>>();
        results.into_iter().collect::<Result<Vec<_>, String>>()
    })?;
    let rank = |items: Vec<crate::memos::TextualMemoryItem>| {
        if rerank {
            backend.rerank(items, top_k)
        } else {
            Ok(items
                .into_iter()
                .take(top_k)
                .map(|item| (item, 0.0))
                .collect())
        }
    };
    if path == SearchPath::Tool {
        let mut schema = Vec::new();
        let mut trajectory = Vec::new();
        for batch in batches {
            match batch
                .first()
                .map(|item| item.metadata["memory_type"].as_str())
            {
                Some(Some("ToolSchemaMemory")) => schema.extend(batch),
                Some(Some("ToolTrajectoryMemory")) => trajectory.extend(batch),
                _ => {}
            }
        }
        let mut result = rank(schema)?;
        result.extend(rank(trajectory)?);
        return Ok(result);
    }
    let items = batches.into_iter().flatten().collect();
    let items = if path == SearchPath::LongTermAndUser {
        filter_intermediate_content(deduplicate_rawfiles(items, |id| backend.summary_edges(id)))
    } else {
        items
    };
    rank(items)
}
/// Scope expansion before COT/recall/reranking within a memory path.
pub fn memory_scopes(
    path: SearchPath,
    memory_type: &str,
    top_k: usize,
) -> Result<Vec<(&'static str, usize)>, String> {
    let doubled = top_k.checked_mul(2).ok_or("search path quota overflow")?;
    let candidates: &[(&str, &[&str])] = match path {
        SearchPath::Working => &[("WorkingMemory", &["All", "WorkingMemory"])],
        SearchPath::LongTermAndUser => &[
            (
                "LongTermMemory",
                &["All", "AllSummaryMemory", "LongTermMemory"],
            ),
            ("UserMemory", &["All", "AllSummaryMemory", "UserMemory"]),
            ("RawFileMemory", &["RawFileMemory"]),
        ],
        SearchPath::Tool => &[
            ("ToolSchemaMemory", &["All", "ToolSchemaMemory"]),
            ("ToolTrajectoryMemory", &["All", "ToolTrajectoryMemory"]),
        ],
        SearchPath::Skill => &[("SkillMemory", &["All", "SkillMemory"])],
        SearchPath::Preference => &[("PreferenceMemory", &["All", "PreferenceMemory"])],
        _ => return Err("external/keyword paths require their own retrieval provider".into()),
    };
    Ok(candidates
        .iter()
        .filter(|(_, types)| types.contains(&memory_type))
        .map(|(scope, _)| {
            (
                *scope,
                if path == SearchPath::Working {
                    top_k
                } else {
                    doubled
                },
            )
        })
        .collect())
}
pub fn filter_intermediate_content(
    items: Vec<crate::memos::TextualMemoryItem>,
) -> Vec<crate::memos::TextualMemoryItem> {
    items
        .into_iter()
        .filter(|item| {
            !["File URL:", "File ID:", "Filename:"]
                .iter()
                .any(|marker| item.memory.contains(marker))
        })
        .collect()
}
/// Remove summaries linked by outgoing SUMMARY edges from returned raw files.
/// A failed edge read is best-effort, as in the upstream Searcher helper.
pub fn deduplicate_rawfiles(
    items: Vec<crate::memos::TextualMemoryItem>,
    edges: impl Fn(&str) -> Result<Vec<Value>, String> + Sync,
) -> Vec<crate::memos::TextualMemoryItem> {
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    let ids = items
        .iter()
        .filter(|m| m.metadata["memory_type"] == "RawFileMemory")
        .map(|m| m.id.as_str())
        .collect::<Vec<_>>();
    if ids.is_empty() {
        return items;
    }
    let next = AtomicUsize::new(0);
    let removed = Mutex::new(std::collections::HashSet::<String>::new());
    std::thread::scope(|scope| {
        for _ in 0..ids.len().min(10) {
            let (ids, next, edges, removed) = (&ids, &next, &edges, &removed);
            scope.spawn(move || {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= ids.len() {
                        break;
                    }
                    if let Ok(Ok(edges)) =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| edges(ids[index])))
                    {
                        let targets = edges
                            .iter()
                            .filter_map(|edge| edge["to"].as_str())
                            .filter(|id| !id.is_empty())
                            .map(str::to_owned);
                        removed.lock().unwrap().extend(targets);
                    }
                }
            });
        }
    });
    let removed = removed.into_inner().unwrap();
    items
        .into_iter()
        .filter(|item| !removed.contains(&item.id))
        .collect()
}
#[derive(serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PathOptions {
    pub top_k: usize,
    pub fulltext: bool,
    pub tool: bool,
    pub tool_top_k: usize,
    pub skill: bool,
    pub skill_top_k: usize,
    pub preference: bool,
    pub preference_top_k: usize,
}
impl Default for PathOptions {
    fn default() -> Self {
        Self {
            top_k: 5,
            fulltext: false,
            tool: false,
            tool_top_k: 6,
            skill: false,
            skill_top_k: 3,
            preference: false,
            preference_top_k: 6,
        }
    }
}
pub fn retrieve<T: Send, F>(
    options: &PathOptions,
    info: &Value,
    execute: F,
) -> Result<Vec<T>, String>
where
    F: Fn(SearchPath, usize, &Map<String, Value>) -> Result<Vec<T>, String> + Sync,
{
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    };
    let info = info.as_object().ok_or("search info must be an object")?;
    let id_filter = ["user_id", "session_id"]
        .into_iter()
        .filter_map(|key| {
            info.get(key)
                .filter(|v| !v.is_null())
                .map(|value| (key.to_owned(), value.clone()))
        })
        .collect::<Map<_, _>>();
    let mut paths = vec![
        (SearchPath::Working, options.top_k),
        (SearchPath::LongTermAndUser, options.top_k),
        (SearchPath::Internet, options.top_k),
    ];
    for (enabled, path, quota) in [
        (options.fulltext, SearchPath::Keyword, options.top_k),
        (options.tool, SearchPath::Tool, options.tool_top_k),
        (options.skill, SearchPath::Skill, options.skill_top_k),
        (
            options.preference,
            SearchPath::Preference,
            options.preference_top_k,
        ),
    ] {
        if enabled {
            paths.push((path, quota));
        }
    }
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let (sender, receiver) = mpsc::channel();
        for _ in 0..paths.len().min(5) {
            let (sender, paths, next, execute, id_filter) =
                (sender.clone(), &paths, &next, &execute, &id_filter);
            scope.spawn(move || {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= paths.len() {
                        break;
                    }
                    let (path, quota) = paths[index];
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        execute(path, quota, id_filter)
                    }))
                    .unwrap_or_else(|_| Err("search path worker panicked".into()));
                    if sender.send((index, result)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(sender);
        let mut results = (0..paths.len()).map(|_| None).collect::<Vec<_>>();
        for (index, result) in receiver {
            results[index] = Some(result);
        }
        let mut output = Vec::new();
        for result in results {
            output.extend(result.ok_or("search path result missing")??);
        }
        Ok(output)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn executable_paths_split_tool_buckets_and_filter_only_long_path() {
        struct Backend;
        impl MemoryPathBackend for Backend {
            fn recall(
                &self,
                scope: &str,
                quota: usize,
            ) -> Result<Vec<crate::memos::TextualMemoryItem>, String> {
                assert!(quota == 2 || quota == 1);
                Ok(["normal", "Filename: intermediate"]
                    .into_iter()
                    .map(|text| {
                        let mut item = crate::memos::TextualMemoryItem::new(text);
                        item.metadata = json!({"memory_type":scope});
                        item
                    })
                    .collect())
            }
            fn rerank(
                &self,
                items: Vec<crate::memos::TextualMemoryItem>,
                quota: usize,
            ) -> Result<Vec<(crate::memos::TextualMemoryItem, f64)>, String> {
                Ok(items
                    .into_iter()
                    .take(quota)
                    .map(|item| (item, 0.8))
                    .collect())
            }
            fn summary_edges(&self, _: &str) -> Result<Vec<Value>, String> {
                Ok(vec![])
            }
        }
        let tools = execute_memory_path(&Backend, SearchPath::Tool, "All", 1, true).unwrap();
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].0.metadata["memory_type"], "ToolSchemaMemory");
        assert_eq!(tools[1].0.metadata["memory_type"], "ToolTrajectoryMemory");
        assert_eq!(tools[0].1, 0.8);
        let long =
            execute_memory_path(&Backend, SearchPath::LongTermAndUser, "All", 1, false).unwrap();
        assert_eq!(long.len(), 1);
        assert_eq!(long[0].0.memory, "normal");
        assert_eq!(long[0].1, 0.0);
        assert!(
            execute_memory_path(&Backend, SearchPath::Skill, "WorkingMemory", 1, true)
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn rawfiles_remove_linked_summaries_with_best_effort_edge_failures() {
        let items = [
            ("raw-a", "RawFileMemory"),
            ("summary", "LongTermMemory"),
            ("raw-b", "RawFileMemory"),
            ("keep", "UserMemory"),
            ("raw-error", "RawFileMemory"),
        ]
        .into_iter()
        .map(|(id, kind)| {
            let mut item = crate::memos::TextualMemoryItem::new(id);
            item.id = id.into();
            item.metadata = json!({"memory_type":kind});
            item
        })
        .collect();
        let calls = std::sync::Mutex::new(Vec::new());
        let result = deduplicate_rawfiles(items, |id| {
            calls.lock().unwrap().push(id.to_owned());
            match id {
                "raw-a" => Ok(vec![
                    json!({"to":"summary"}),
                    json!({"to":"missing"}),
                    json!({"to":null}),
                ]),
                "raw-b" => Ok(vec![json!({"to":"summary"})]),
                _ => Err("backend failed".into()),
            }
        });
        assert_eq!(
            result.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["raw-a", "raw-b", "keep", "raw-error"]
        );
        let mut calls = calls.into_inner().unwrap();
        calls.sort();
        assert_eq!(calls, vec!["raw-a", "raw-b", "raw-error"]);
        assert!(deduplicate_rawfiles(vec![], |_| panic!("no edge lookup")).is_empty());
    }
    #[test]
    fn scope_expansion_matches_upstream_memory_paths() {
        let reference: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-search-scopes-reference.json"
        ))
        .unwrap();
        for case in reference["cases"].as_array().unwrap() {
            let path = match case["path"].as_str().unwrap() {
                "Working" => SearchPath::Working,
                "LongTermAndUser" => SearchPath::LongTermAndUser,
                "Tool" => SearchPath::Tool,
                "Skill" => SearchPath::Skill,
                _ => SearchPath::Preference,
            };
            let result = memory_scopes(path, case["memory_type"].as_str().unwrap(), 7).unwrap();
            assert_eq!(serde_json::to_value(result).unwrap(), case["expected"]);
        }
        assert!(memory_scopes(SearchPath::Tool, "All", usize::MAX).is_err());
        let nodes = [
            "normal",
            "File URL: private",
            "File ID: 42",
            "Filename: file",
            "file url: allowed",
        ]
        .into_iter()
        .map(|text| {
            let mut item = crate::memos::TextualMemoryItem::new(text);
            item.memory = text.into();
            item
        })
        .collect();
        assert_eq!(
            filter_intermediate_content(nodes)
                .iter()
                .map(|m| m.memory.as_str())
                .collect::<Vec<_>>(),
            vec!["normal", "file url: allowed"]
        );
    }
    #[test]
    fn upstream_path_combinations() {
        let reference: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-search-paths-reference.json"
        ))
        .unwrap();
        for case in reference["cases"].as_array().unwrap() {
            let options: PathOptions = serde_json::from_value(case["options"].clone()).unwrap();
            let result = retrieve(
                &options,
                &json!({"user_id":"u","session_id":null}),
                |path, quota, _| Ok(vec![json!([format!("{path:?}"), quota])]),
            )
            .unwrap();
            assert_eq!(serde_json::to_value(result).unwrap(), case["expected"]);
        }
    }
    #[test]
    fn paths_preserve_submission_order_and_identity_filter() {
        let options = PathOptions {
            fulltext: true,
            tool: true,
            skill: true,
            preference: true,
            ..Default::default()
        };
        let result = retrieve(
            &options,
            &json!({"user_id":"user","session_id":null,"other":"ignored"}),
            |path, quota, filter| {
                assert_eq!(
                    filter,
                    &json!({"user_id":"user"}).as_object().unwrap().clone()
                );
                Ok(vec![(path, quota)])
            },
        )
        .unwrap();
        assert_eq!(
            result,
            vec![
                (SearchPath::Working, 5),
                (SearchPath::LongTermAndUser, 5),
                (SearchPath::Internet, 5),
                (SearchPath::Keyword, 5),
                (SearchPath::Tool, 6),
                (SearchPath::Skill, 3),
                (SearchPath::Preference, 6)
            ]
        );
        let calls = AtomicUsize::new(0);
        let result = retrieve::<(), _>(&options, &json!({}), |path, _, _| {
            calls.fetch_add(1, Ordering::Relaxed);
            if path == SearchPath::Working {
                Err("failed".into())
            } else {
                Ok(vec![])
            }
        });
        assert!(result.is_err());
        assert_eq!(calls.load(Ordering::Relaxed), 7);
    }
    use std::sync::atomic::{AtomicUsize, Ordering};
}
