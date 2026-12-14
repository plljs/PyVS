//! MultiModalStruct's tool trajectory fine extraction (upstream Apache-2.0).
//! Optional trajectory failures are isolated per source/record, with diagnostics
//! retained instead of silently presenting failed extraction as successful.
use crate::{
    SideQueryError, SideQueryProvider,
    memos::{ItemMetadataModel, TextualMemoryItem},
    memos_scheduler::UserContext,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolTrajectoryDiagnostic {
    pub source_item_id: String,
    pub stage: String,
    pub error: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ToolTrajectoryReport {
    pub items: Vec<TextualMemoryItem>,
    pub diagnostics: Vec<ToolTrajectoryDiagnostic>,
}
/// Preserve upstream's case-sensitive markers and DOTALL schema matching.
pub fn is_candidate(text: &str) -> bool {
    if text.trim().is_empty() {
        return false;
    }
    text.contains("tool:")
        || text.contains("[tool_calls]:")
        || text
            .find("<tool_schema>")
            .is_some_and(|start| text[start + "<tool_schema>".len()..].contains("</tool_schema>"))
}
pub fn prompt(text: &str) -> String {
    static PROMPTS: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!(
            "../third_party/memos/tool-trajectory-prompts.json"
        ))
        .expect("bundled upstream tool prompts")
    });
    let key = if crate::memos_scene::detect_lang(text) == "zh" {
        "TOOL_TRAJECTORY_PROMPT_ZH"
    } else {
        "TOOL_TRAJECTORY_PROMPT_EN"
    };
    PROMPTS[key]
        .as_str()
        .expect("upstream tool prompt")
        .replace("{messages}", text)
}
/// Upstream removes only literal lowercase ```json and ``` markers, then
/// parses the entire result. No JSON salvage or invented fallback trajectory.
pub fn parse_response(response: &str) -> Result<Vec<Value>, String> {
    let cleaned = response.replace("```json", "").replace("```", "");
    let parsed: Value =
        serde_json::from_str(&cleaned).map_err(|_| "tool trajectory response is not valid JSON")?;
    parsed
        .as_array()
        .cloned()
        .ok_or_else(|| "tool trajectory response must be a JSON array".into())
}
fn key(text: &str) -> String {
    text.trim()
        .split(['。', '！', '？', '!', '?', '\n'])
        .next()
        .unwrap_or("")
        .chars()
        .take(80)
        .collect::<String>()
        .trim()
        .to_owned()
}
fn build_item(
    record: &Value,
    raw: &TextualMemoryItem,
    info: &Value,
    context: Option<&UserContext>,
    embed: &dyn Fn(&str) -> Result<(Vec<f64>, Option<Value>), SideQueryError>,
) -> Result<TextualMemoryItem, String> {
    let record = record
        .as_object()
        .ok_or("tool trajectory record must be an object")?;
    let text = record
        .get("trajectory")
        .map_or(Ok(""), |v| v.as_str().ok_or("trajectory must be text"))?;
    let mut information = info
        .as_object()
        .cloned()
        .ok_or("tool trajectory info must be an object")?;
    let user = information.remove("user_id").unwrap_or_else(|| json!(""));
    let session = information
        .remove("session_id")
        .unwrap_or_else(|| json!(""));
    let sources = match raw.metadata.get("sources") {
        None | Some(Value::Null) => vec![],
        Some(Value::Array(values)) => values.clone(),
        Some(value) => vec![value.clone()],
    };
    let (vector, identity) = embed(text).map_err(|e| e.to_string())?;
    if vector.is_empty() || vector.iter().any(|v| !v.is_finite()) {
        return Err("trajectory embedding must be finite and nonempty".into());
    }
    let mut fields = json!({"user_id":user,"session_id":session,"memory_type":"ToolTrajectoryMemory","status":"activated","tags":[],"key":key(text),"embedding":vector,"usage":[],"sources":sources,"background":"","confidence":0.99,"type":"fact","info":information,"correctness":record.get("correctness").cloned().unwrap_or_else(||json!("")),"experience":record.get("experience").cloned().unwrap_or_else(||json!("")),"tool_used_status":record.get("tool_used_status").cloned().unwrap_or_else(||json!([])),"manager_user_id":context.and_then(|c|c.manager_user_id.as_ref()),"project_id":context.and_then(|c|c.project_id.as_ref())});
    if let Some(identity) = identity {
        fields["embedding_identity"] = identity;
    }
    let mut item = TextualMemoryItem::new(text);
    item.metadata = crate::memos_item_metadata::tree_metadata(
        fields.as_object().expect("trajectory metadata"),
    )?;
    item.metadata_model = ItemMetadataModel::Tree;
    Ok(item)
}
/// Process fast memories with the configured general model and real embedding
/// operation supplied by the host. No source or provider identity is synthesized.
pub fn process_fine(
    fast_items: &[TextualMemoryItem],
    info: &Value,
    context: Option<&UserContext>,
    provider: &dyn SideQueryProvider,
    embed: &dyn Fn(&str) -> Result<(Vec<f64>, Option<Value>), SideQueryError>,
) -> Result<ToolTrajectoryReport, String> {
    if !info.is_object() {
        return Err("tool trajectory info must be an object".into());
    }
    let mut report = ToolTrajectoryReport::default();
    for raw in fast_items.iter().filter(|raw| is_candidate(&raw.memory)) {
        let response = provider
            .query("", &prompt(&raw.memory))
            .map_err(|e| e.to_string())
            .and_then(|response| parse_response(&response));
        let records = match response {
            Ok(records) => records,
            Err(error) => {
                report.diagnostics.push(ToolTrajectoryDiagnostic {
                    source_item_id: raw.id.clone(),
                    stage: "generation_or_json".into(),
                    error,
                });
                continue;
            }
        };
        for record in records {
            match build_item(&record, raw, info, context, embed) {
                Ok(item) => report.items.push(item),
                Err(error) => report.diagnostics.push(ToolTrajectoryDiagnostic {
                    source_item_id: raw.id.clone(),
                    stage: "record_or_embedding".into(),
                    error,
                }),
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_upstream_method_and_pydantic_fixtures() {
        let fixtures: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos_tool_trajectory/upstream.json"
        ))
        .unwrap();
        for case in fixtures["cases"].as_array().unwrap() {
            let calls = std::sync::Mutex::new(vec![]);
            struct Model<'a> {
                case: &'a Value,
                calls: &'a std::sync::Mutex<Vec<Value>>,
            }
            impl SideQueryProvider for Model<'_> {
                fn query(&self, system: &str, user: &str) -> Result<String, SideQueryError> {
                    assert!(system.is_empty());
                    self.calls
                        .lock()
                        .unwrap()
                        .push(json!([{"role":"user","content":user}]));
                    if self.case["response"] == "__MODEL_ERROR__" {
                        return Err(SideQueryError::RequestFailed {
                            reason: "provider down".into(),
                        });
                    }
                    Ok(self.case["response"].as_str().unwrap().into())
                }
            }
            let mut raw = TextualMemoryItem::new(case["text"].as_str().unwrap());
            raw.metadata["sources"] = case["sources"].clone();
            let context: UserContext = serde_json::from_value(case["context"].clone()).unwrap();
            let embed = |text: &str| -> Result<(Vec<f64>, Option<Value>), SideQueryError> {
                if text == "bad embedding" {
                    Err(SideQueryError::RequestFailed {
                        reason: "embedding unavailable".into(),
                    })
                } else {
                    Ok((vec![0.25, 0.75], None))
                }
            };
            let result = process_fine(
                &[raw],
                &case["info"],
                Some(&context),
                &Model {
                    case,
                    calls: &calls,
                },
                &embed,
            )
            .unwrap();
            let mut actual = serde_json::to_value(result.items).unwrap();
            for item in actual.as_array_mut().unwrap() {
                item.as_object_mut().unwrap().remove("id");
                for key in ["created_at", "updated_at"] {
                    item["metadata"].as_object_mut().unwrap().remove(key);
                }
            }
            assert_eq!(actual, case["items"], "fixture {}", case["name"]);
            assert_eq!(
                json!(*calls.lock().unwrap()),
                case["calls"],
                "prompt {}",
                case["name"]
            );
        }
    }
    #[test]
    fn markers_json_and_identity_are_not_rewritten() {
        assert!(is_candidate("<tool_schema>\nread\n</tool_schema>"));
        assert!(!is_candidate("Tool: result"));
        assert!(!is_candidate("<tool_schema>unclosed"));
        assert!(parse_response("```JSON\n[]\n```").is_err());
        assert!(parse_response("comment\n[]").is_err());
        struct Model;
        impl SideQueryProvider for Model {
            fn query(&self, _: &str, _: &str) -> Result<String, SideQueryError> {
                Ok(r#"[{"trajectory":"read file"}]"#.into())
            }
        }
        let mut raw = TextualMemoryItem::new("tool: original result");
        raw.metadata["sources"] =
            json!([{"role":"tool","message_id":"real","content":"result","tool_call_id":"c1"}]);
        let identity = json!({"model":"actual-backup","version":"real-fingerprint"});
        let report = process_fine(&[raw], &json!({"user_id":"alice"}), None, &Model, &|_| {
            Ok((vec![1., 0.], Some(identity.clone())))
        })
        .unwrap();
        assert_eq!(report.items[0].metadata["embedding_identity"], identity);
        assert_eq!(report.items[0].metadata["sources"][0]["tool_call_id"], "c1");
        assert!(report.diagnostics.is_empty());
    }
}
