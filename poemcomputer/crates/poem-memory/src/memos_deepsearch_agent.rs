//! Upstream DeepSearchMemAgent's rewrite, reflection and raw-source pipeline.
use crate::memos::TextualMemoryItem;
use serde_json::Value;
use std::collections::HashSet;

const REWRITE: &str = include_str!("deepsearch_prompts/query_rewrite_prompt.txt");
const REFLECTION: &str = include_str!("deepsearch_prompts/reflection_prompt.txt");
const FINAL: &str = include_str!("deepsearch_prompts/final_generation_prompt.txt");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeepSearchPhase {
    QueryRewrite,
    Reflection,
    FinalAnswer,
}

impl DeepSearchPhase {
    pub fn operation(self) -> &'static str {
        match self {
            Self::QueryRewrite => "memory_query_rewrite",
            Self::Reflection => "memory_reflection",
            Self::FinalAnswer => "memory_answer",
        }
    }
}

pub trait DeepSearchBackend: Send + Sync {
    fn generate(&self, prompt: &str) -> Result<String, String>;
    fn generate_for_phase(&self, _phase: DeepSearchPhase, prompt: &str) -> Result<String, String> {
        self.generate(prompt)
    }
    /// The upstream agent searches FAST, passing history and optional user scope.
    fn search(
        &self,
        query: &str,
        history: &[String],
        top_k: usize,
    ) -> Result<Vec<TextualMemoryItem>, String>;
}

#[derive(Debug)]
pub struct DeepSearchRun {
    pub memories: Vec<TextualMemoryItem>,
    pub answer: Option<String>,
    pub iterations: usize,
}

// Format placeholders without recursively replacing braces in user content.
fn prompt(template: &str, fields: &[(&str, &str)]) -> String {
    // Python's source loader normalizes CRLF even on Windows.
    let template = template.replace("\r\n", "\n");
    let mut out = String::new();
    let mut rest = template.as_str();
    while !rest.is_empty() {
        if let Some(tail) = rest.strip_prefix("{{") {
            out.push('{');
            rest = tail;
        } else if let Some(tail) = rest.strip_prefix("}}") {
            out.push('}');
            rest = tail;
        } else if rest.starts_with('{') {
            if let Some(end) = rest.find('}') {
                if let Some((_, value)) = fields.iter().find(|(key, _)| *key == &rest[1..end]) {
                    out.push_str(value);
                    rest = &rest[end + 1..];
                    continue;
                }
            }
            out.push('{');
            rest = &rest[1..];
        } else {
            let ch = rest.chars().next().unwrap();
            out.push(ch);
            rest = &rest[ch.len_utf8()..];
        }
    }
    out
}

/// JSONResponseParser: fenced JSON first, then the outermost brace span.
pub fn parse_response(text: &str) -> Result<Value, String> {
    let mut text = text.trim();
    if let Some(tail) = text.strip_prefix("```") {
        text = tail;
        if text
            .get(..4)
            .is_some_and(|s| s.eq_ignore_ascii_case("json"))
        {
            text = &text[4..];
        }
        text = text.trim_start();
    }
    if let Some(head) = text.strip_suffix("```") {
        text = head.trim_end();
    }
    serde_json::from_str(text)
        .or_else(|_| match (text.find('{'), text.rfind('}')) {
            (Some(start), Some(end)) if start <= end => serde_json::from_str(&text[start..=end]),
            _ => serde_json::from_str(""),
        })
        .map_err(|e| e.to_string())
}

fn history_repr(history: &[String]) -> String {
    let values = history
        .iter()
        .map(|text| {
            let quote = if text.contains('\'') && !text.contains('"') {
                '"'
            } else {
                '\''
            };
            let mut value = String::from(quote);
            for ch in text.chars() {
                match ch {
                    '\\' => value.push_str("\\\\"),
                    '\n' => value.push_str("\\n"),
                    '\r' => value.push_str("\\r"),
                    '\t' => value.push_str("\\t"),
                    ch if ch == quote => {
                        value.push('\\');
                        value.push(ch);
                    }
                    ch if ch.is_control() && (ch as u32) <= 255 => {
                        value.push_str(&format!("\\x{:02x}", ch as u32))
                    }
                    ch => value.push(ch),
                }
            }
            value.push(quote);
            value
        })
        .collect::<Vec<_>>();
    format!("[{}]", values.join(", "))
}

pub fn run(
    backend: &dyn DeepSearchBackend,
    query: &str,
    history: &[String],
    max_iterations: usize,
    generated_answer: bool,
) -> Result<DeepSearchRun, String> {
    let history_text = if history.is_empty() {
        "No previous conversation".into()
    } else {
        history[history.len().saturating_sub(5)..]
            .iter()
            .map(|msg| format!("- {msg}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let mut current_query = backend
        .generate_for_phase(
            DeepSearchPhase::QueryRewrite,
            &prompt(REWRITE, &[("history", &history_text), ("query", query)]),
        )
        .map(|text| text.trim().to_owned())
        .unwrap_or_else(|_| query.into());
    let mut context = Vec::new();
    let mut memories = Vec::new();
    let mut iterations = 0;
    for iteration in 0..max_iterations {
        iterations += 1;
        // Upstream catches retrieval errors and treats them as an empty result.
        let mut batch = backend
            .search(&current_query, history, 10)
            .unwrap_or_default();
        if batch.is_empty() {
            if iteration == 0 {
                current_query = query.into();
            } else {
                break;
            }
            continue;
        }
        let context_batch = batch.iter().map(|m| m.memory.clone()).collect::<Vec<_>>();
        context.extend(context_batch.iter().cloned());
        let summary = context_batch
            .iter()
            .take(10)
            .map(|text| {
                if text.chars().count() > 200 {
                    format!("- {}...", text.chars().take(200).collect::<String>())
                } else {
                    format!("- {text}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let reflection = backend
            .generate_for_phase(
                DeepSearchPhase::Reflection,
                &prompt(
                    REFLECTION,
                    &[("query", &current_query), ("context", &summary)],
                ),
            )
            .and_then(|text| parse_response(&text))
            .unwrap_or_else(|_| serde_json::json!({"status":"sufficient"}));
        match reflection
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("sufficient")
        {
            "sufficient" => {
                memories.extend(batch);
                break;
            }
            "needs_raw" => {
                for memory in &mut batch {
                    let sources = memory.metadata["sources"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|source| source["type"] == "chat")
                        .map(|source| {
                            format!(
                                "{} {}: {}",
                                source["chat_time"].as_str().unwrap_or("None"),
                                source["role"].as_str().unwrap_or("None"),
                                source["content"].as_str().unwrap_or("None")
                            )
                        })
                        .collect::<Vec<_>>();
                    if !sources.is_empty() {
                        memory.memory = sources.join("\n") + "\n";
                    }
                }
                memories.extend(batch);
                break;
            }
            "missing_info" => {
                memories.extend(batch);
                current_query = reflection["new_search_query"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        let entities = reflection["missing_entities"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .take(3)
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(" ");
                        // Upstream resets current_query to None before this fallback.
                        if entities.is_empty() {
                            "None".into()
                        } else {
                            format!("None {entities}")
                        }
                    });
            }
            _ => {}
        }
    }
    let answer = if generated_answer {
        let context = if context.is_empty() {
            "No specific context retrieved".into()
        } else {
            context
                .iter()
                .take(20)
                .map(|text| format!("- {text}"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let sources = if memories.is_empty() {
            "No specific sources".into()
        } else {
            format!("Retrieved {} memory items", memories.len())
        };
        // The final definition overrides an earlier method in the Python class;
        // run passes history positionally into its missing_info parameter.
        let missing_info = if history.is_empty() {
            "None identified".into()
        } else {
            history_repr(history)
        };
        Some(backend.generate_for_phase(DeepSearchPhase::FinalAnswer, &prompt(FINAL, &[("query", query), ("sources", &sources),
            ("context", &context), ("missing_info", &missing_info)]))
            .map(|text| text.trim().to_owned()).unwrap_or_else(|_| format!(
                "I apologize, but I encountered an error while processing your query: {query}. Please try again.")))
    } else {
        None
    };
    if !generated_answer {
        let mut seen = HashSet::new();
        memories.retain(|m| !m.memory.trim().is_empty() && seen.insert(m.memory.trim().to_owned()));
    }
    Ok(DeepSearchRun {
        memories,
        answer,
        iterations,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::VecDeque, sync::Mutex};

    struct FixtureBackend {
        responses: Mutex<VecDeque<Value>>,
        batches: Mutex<VecDeque<Value>>,
        prompts: Mutex<Vec<String>>,
        phases: Mutex<Vec<DeepSearchPhase>>,
        queries: Mutex<Vec<String>>,
    }
    impl DeepSearchBackend for FixtureBackend {
        fn generate_for_phase(
            &self,
            phase: DeepSearchPhase,
            prompt: &str,
        ) -> Result<String, String> {
            self.phases.lock().unwrap().push(phase);
            self.generate(prompt)
        }
        fn generate(&self, prompt: &str) -> Result<String, String> {
            self.prompts.lock().unwrap().push(prompt.into());
            let response = self
                .responses
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected model call");
            response
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| response["error"].to_string())
        }
        fn search(
            &self,
            query: &str,
            _: &[String],
            top_k: usize,
        ) -> Result<Vec<TextualMemoryItem>, String> {
            assert_eq!(top_k, 10);
            self.queries.lock().unwrap().push(query.into());
            let batch = self
                .batches
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected recall");
            Ok(batch
                .as_array()
                .unwrap()
                .iter()
                .map(|value| {
                    let mut item = TextualMemoryItem::new(value["memory"].as_str().unwrap());
                    item.metadata = value["metadata"].clone();
                    item
                })
                .collect())
        }
    }

    #[test]
    fn matches_upstream_prompts_queries_and_branch_results() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/deepsearch_agent_reference.json"
        ))
        .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let backend = FixtureBackend {
                responses: Mutex::new(case["responses"].as_array().unwrap().clone().into()),
                batches: Mutex::new(case["batches"].as_array().unwrap().clone().into()),
                prompts: Default::default(),
                phases: Default::default(),
                queries: Default::default(),
            };
            let history = serde_json::from_value::<Vec<String>>(case["history"].clone()).unwrap();
            let result = run(
                &backend,
                case["query"].as_str().unwrap(),
                &history,
                case["max_iterations"].as_u64().unwrap() as usize,
                case["generated_answer"].as_bool().unwrap(),
            )
            .unwrap();
            let expected = &case["expected"];
            let mut expected_phases =
                vec![DeepSearchPhase::Reflection; expected["prompts"].as_array().unwrap().len()];
            expected_phases[0] = DeepSearchPhase::QueryRewrite;
            if case["generated_answer"].as_bool().unwrap() {
                *expected_phases.last_mut().unwrap() = DeepSearchPhase::FinalAnswer;
            }
            assert_eq!(*backend.phases.lock().unwrap(), expected_phases);
            assert_eq!(
                serde_json::json!(*backend.prompts.lock().unwrap()),
                expected["prompts"],
                "{}",
                case["name"]
            );
            assert_eq!(
                serde_json::json!(*backend.queries.lock().unwrap()),
                expected["searches"],
                "{}",
                case["name"]
            );
            assert_eq!(
                serde_json::json!(result.answer),
                expected["answer"],
                "{}",
                case["name"]
            );
            if expected["memories"].is_array() {
                assert_eq!(
                    serde_json::json!(
                        result
                            .memories
                            .iter()
                            .map(|m| &m.memory)
                            .collect::<Vec<_>>()
                    ),
                    expected["memories"],
                    "{}",
                    case["name"]
                );
            }
        }
    }
}
