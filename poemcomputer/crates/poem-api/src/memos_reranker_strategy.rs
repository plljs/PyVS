//! Document preparation and reconstruction for MemOS BGE strategies.
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strategy {
    SingleTurn,
    SingleTurnOutMem,
    ConcatBackground,
    ConcatDocSource,
}
impl Strategy {
    pub fn parse(name: &str) -> Result<Self, String> {
        match name {
            "single_turn" => Ok(Self::SingleTurn),
            "singleturn_outmem" => Ok(Self::SingleTurnOutMem),
            "concat_background" => Ok(Self::ConcatBackground),
            "concat_docsource" => Ok(Self::ConcatDocSource),
            _ => Err("unknown BGE reranker strategy".into()),
        }
    }
    pub fn prepare(self, items: &[Value]) -> PreparedDocuments {
        let mut result = PreparedDocuments {
            strategy: self,
            documents: vec![],
            originals: vec![],
            reconstructed: vec![],
        };
        let mut seen = HashSet::new();
        for item in items {
            let memory = super::memos_reranker::strip_tag(item["memory"].as_str().unwrap_or(""));
            match self {
                Self::SingleTurn | Self::SingleTurnOutMem => {
                    if let Some(sources) = item["metadata"]["sources"].as_array() {
                        for pair in sources.chunks(2) {
                            let user = content(&pair[0]);
                            let assistant = pair.get(1).map(content).unwrap_or_else(|| "{}".into());
                            if user.is_empty() && assistant.is_empty() {
                                continue;
                            }
                            let time = pair[0]["chat_time"].as_str().unwrap_or("");
                            let combined =
                                format!("[{time}]: \nuser: {user}\nassistant: {assistant}");
                            let mut reconstructed = item.clone();
                            reconstructed["memory"] =
                                format!("{memory}\n\nsources-dialogue-pairs{combined}").into();
                            result.push(
                                format!("{memory}\n\n{combined}"),
                                item.clone(),
                                reconstructed,
                            );
                        }
                    }
                }
                Self::ConcatBackground => {
                    let background = item["metadata"]["background"].as_str().unwrap_or("");
                    let document = format!("{memory}\n{background}");
                    let mut reconstructed = item.clone();
                    reconstructed["memory"] =
                        format!("{}\n{document}", item["memory"].as_str().unwrap_or("")).into();
                    result.push(document, item.clone(), reconstructed);
                }
                Self::ConcatDocSource => {
                    let source = item["metadata"]["sources"]
                        .as_array()
                        .map(|sources| {
                            sources
                                .iter()
                                .filter(|s| s["type"] == "file")
                                .filter_map(|s| s["content"].as_str())
                                .collect::<String>()
                        })
                        .unwrap_or_default();
                    if !source.is_empty() && !seen.insert(source.clone()) {
                        continue;
                    }
                    let document = if source.is_empty() {
                        memory.into()
                    } else {
                        format!("{memory}\n\n[Sources]:\n{source}")
                    };
                    let mut reconstructed = item.clone();
                    reconstructed["memory"] = document.clone().into();
                    result.push(document, item.clone(), reconstructed);
                }
            }
        }
        result
    }
}
pub struct PreparedDocuments {
    strategy: Strategy,
    pub documents: Vec<String>,
    originals: Vec<Value>,
    reconstructed: Vec<Value>,
}
impl PreparedDocuments {
    fn push(&mut self, document: String, original: Value, reconstructed: Value) {
        self.documents.push(document);
        self.originals.push(original);
        self.reconstructed.push(reconstructed);
    }
    /// Indices refer to prepared documents, including expanded dialogue pairs.
    pub fn reconstruct(
        &self,
        scores: &[(usize, f64)],
        top_k: usize,
    ) -> Result<Vec<(Value, f64)>, String> {
        let mut result = Vec::new();
        let mut positions = HashMap::new();
        for &(index, score) in scores {
            if !score.is_finite() {
                return Err("nonfinite strategy score".into());
            }
            if index >= self.documents.len() {
                continue;
            }
            if self.strategy == Strategy::SingleTurnOutMem {
                let item = &self.originals[index];
                let key = item["id"].as_str().ok_or("strategy memory id missing")?;
                if let Some(&position) = positions.get(key) {
                    let (_, current): &mut (Value, f64) = &mut result[position];
                    *current = current.max(score);
                } else {
                    positions.insert(key.to_owned(), result.len());
                    result.push((item.clone(), score));
                }
            } else {
                result.push((self.reconstructed[index].clone(), score));
            }
        }
        result.sort_by(|a, b| b.1.total_cmp(&a.1));
        result.truncate(top_k);
        Ok(result)
    }
}
fn content(value: &Value) -> String {
    value
        .as_str()
        .or_else(|| value["content"].as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn upstream_python_strategy_reference() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-reranker-reference.json"
        ))
        .unwrap();
        for case in fixture["strategies"].as_array().unwrap() {
            let prepared = Strategy::parse(case["strategy"].as_str().unwrap())
                .unwrap()
                .prepare(case["items"].as_array().unwrap());
            assert_eq!(
                serde_json::to_value(&prepared.documents).unwrap(),
                case["documents"]
            );
            let scores: Vec<(usize, f64)> = serde_json::from_value(case["scores"].clone()).unwrap();
            let output = prepared
                .reconstruct(&scores, 10)
                .unwrap()
                .into_iter()
                .map(|(item, score)| json!({"id":item["id"],"memory":item["memory"],"score":score}))
                .collect::<Vec<_>>();
            assert_eq!(
                serde_json::to_value(output).unwrap(),
                case["expected"],
                "{}",
                case["strategy"]
            );
        }
    }
    #[test]
    fn dialogue_expansion_and_max_aggregation() {
        let item = json!({"id":"m","memory":"[tag] summary","metadata":{"sources":[{"content":"one","chat_time":"now"},{"content":"two"},{"content":"three"}]}});
        let prepared = Strategy::SingleTurn.prepare(&[item.clone()]);
        assert_eq!(prepared.documents.len(), 2);
        assert_eq!(
            prepared.documents[0],
            "summary\n\n[now]: \nuser: one\nassistant: two"
        );
        assert!(prepared.documents[1].ends_with("assistant: {}"));
        let output = prepared.reconstruct(&[(1, 0.9), (0, 0.4)], 2).unwrap();
        assert!(
            output[0].0["memory"]
                .as_str()
                .unwrap()
                .contains("user: three")
        );
        let grouped = Strategy::SingleTurnOutMem
            .prepare(&[item.clone()])
            .reconstruct(&[(0, 0.4), (1, 0.9)], 2)
            .unwrap();
        assert_eq!(grouped, vec![(item, 0.9)]);
    }
    #[test]
    fn deduplicated_sources_preserve_original_mapping() {
        let items = vec![
            json!({"id":"a","memory":"A","metadata":{"sources":[{"type":"file","content":"same"}]}}),
            json!({"id":"b","memory":"B","metadata":{"sources":[{"type":"file","content":"same"}]}}),
            json!({"id":"c","memory":"C"}),
        ];
        let prepared = Strategy::ConcatDocSource.prepare(&items);
        assert_eq!(prepared.documents, vec!["A\n\n[Sources]:\nsame", "C"]);
        assert_eq!(
            prepared.reconstruct(&[(1, 0.8)], 1).unwrap()[0].0["id"],
            "c"
        );
        let bg = Strategy::ConcatBackground
            .prepare(&[json!({"id":"d","memory":"[tag] D","metadata":{"background":"context"}})]);
        assert_eq!(bg.documents, vec!["D\ncontext"]);
        assert_eq!(
            bg.reconstruct(&[(0, 1.0)], 1).unwrap()[0].0["memory"],
            "[tag] D\nD\ncontext"
        );
    }
}
