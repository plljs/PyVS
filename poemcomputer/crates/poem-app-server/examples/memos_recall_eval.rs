//! Deterministic Recall@10 runner for normalized LoCoMo/LongMemEval evidence.
use poem_app_server::memos_retrieval::SearchOptions;
use poem_app_server::{MemoryApi, MemoryIdentity, SearchMemoryRequest};
use poem_db::{MemoryEntry, MemoryScope, MemoryStore};
use serde::Deserialize;
use std::collections::HashSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Dataset {
    cases: Vec<Case>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    memories: Vec<Fact>,
    questions: Vec<Question>,
    #[serde(default)]
    edges: Vec<[String; 2]>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fact {
    id: String,
    text: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Question {
    query: String,
    relevant_ids: Vec<String>,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("usage: memos_recall_eval <normalized-dataset.json> [hops 0..3]")?;
    let hops = std::env::args()
        .nth(2)
        .map(|s| s.parse::<u32>())
        .transpose()?
        .unwrap_or(3);
    let options = SearchOptions {
        graph_max_hops: hops,
        rerank: false,
        ..Default::default()
    };
    options.validate()?;
    let dataset: Dataset = serde_json::from_slice(&std::fs::read(path)?)?;
    let directory = tempfile::tempdir()?;
    let mut count = 0;
    let mut total_recall = 0.0;
    for (index, case) in dataset.cases.into_iter().enumerate() {
        let api = MemoryApi::open(directory.path().join(format!("case-{index}.sqlite"))).await?;
        let identity = MemoryIdentity {
            workspace_id: "eval".into(),
            cube_id: "eval".into(),
            user_id: Some("eval".into()),
            agent_id: None,
            session_id: Some("eval".into()),
        };
        let session = poem_protocol::SessionId::new("eval")?;
        let store = api.sqlite_store();
        store.ensure_session(&session, directory.path()).await?;
        let mut ids = HashSet::new();
        for fact in case.memories {
            if fact.id.is_empty() || !ids.insert(fact.id.clone()) {
                return Err("empty or duplicate fact ID".into());
            }
            let mut entry = MemoryEntry::new(
                session.clone(),
                MemoryScope::Project,
                fact.id.clone(),
                fact.text,
            )
            .with_ownership("eval", Some("eval".into()), None);
            entry.id = fact.id;
            entry.created_at = 1;
            entry.updated_at = 1;
            entry.metadata["mem_cube_id"] = "eval".into();
            entry.metadata["memory_mode"] = "memos".into();
            store.save_memory(entry).await?;
        }
        for [source, target] in case.edges {
            if !ids.contains(&source) || !ids.contains(&target) {
                return Err("edge references unknown fact".into());
            }
            store
                .add_memory_edge(
                    &poem_db::MemoryAccessContext::system(),
                    &source,
                    &target,
                    "RELATED",
                )
                .await?;
        }
        for question in case.questions {
            let relevant = question.relevant_ids.into_iter().collect::<HashSet<_>>();
            if relevant.is_empty() || !relevant.is_subset(&ids) {
                return Err("question must reference existing evidence".into());
            }
            let result = api
                .search_with_options(
                    SearchMemoryRequest {
                        identity: identity.clone(),
                        query: question.query,
                        limit: 10,
                    },
                    options.clone(),
                )
                .await?;
            let hits = result
                .memories
                .iter()
                .filter(|m| relevant.contains(&m.id))
                .count();
            total_recall += hits as f64 / relevant.len() as f64;
            count += 1;
        }
    }
    if count == 0 {
        return Err("dataset contains no questions".into());
    }
    println!(
        "{}",
        serde_json::json!({"backend":"sqlite-lexical-graph", "k":10, "graph_max_hops":hops, "questions":count, "recall_at_10":total_recall/count as f64})
    );
    Ok(())
}
