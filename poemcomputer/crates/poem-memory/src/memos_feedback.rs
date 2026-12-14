use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The result shape emitted by Python MemFeedback's judgement prompt.  Keeping
/// the model's string booleans as strings is intentional: that is the upstream
/// wire contract, even though it is a slightly unusual JSON representation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeedbackJudgement {
    pub validity: String,
    pub user_attitude: String,
    #[serde(default)]
    pub corrected_info: String,
    #[serde(default)]
    pub key: Option<Value>,
    /// Python only checks that the `tags` key exists during judgement
    /// filtering; keep its value and presence separate so `tags: []` remains
    /// distinguishable from an omitted field.
    #[serde(default)]
    pub tags: Option<Value>,
}

impl FeedbackJudgement {
    /// Python process_feedback_core only retains valid=true judgements with a
    /// corrected statement and the `key` and `tags` fields present. The key
    /// value itself may be empty, and an empty tags array still counts as
    /// present.
    pub fn is_actionable(&self) -> bool {
        self.validity.eq_ignore_ascii_case("true")
            && !self.corrected_info.trim().is_empty()
            && self.key.is_some()
            && self.tags.is_some()
    }
}

/// Parse the final JSON object/list emitted by a prompted model while
/// accepting surrounding prose and fenced output, as the Python helper does.
pub fn parse_feedback_judgements(text: &str) -> Result<Vec<FeedbackJudgement>, String> {
    let text = text.trim();
    let start = text
        .char_indices()
        .find(|(_, ch)| *ch == '[' || *ch == '{')
        .map(|(index, _)| index)
        .ok_or("feedback model output has no JSON object or array")?;
    // First try the largest suffix beginning at the first JSON delimiter. If
    // explanatory text follows it, progressively trim to balanced endings.
    let suffix = &text[start..];
    if let Ok(value) = serde_json::from_str::<Value>(suffix) {
        return decode_judgements(value);
    }
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escaped = false;
    for (offset, ch) in suffix.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '[' | '{' => depth += 1,
            ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    if let Ok(value) =
                        serde_json::from_str::<Value>(&suffix[..offset + ch.len_utf8()])
                    {
                        return decode_judgements(value);
                    }
                }
            }
            _ => {}
        }
    }
    Err("feedback model output contains invalid JSON".into())
}

fn decode_judgements(value: Value) -> Result<Vec<FeedbackJudgement>, String> {
    let entries = match value {
        Value::Array(entries) => entries,
        Value::Object(_) => vec![value],
        _ => return Err("feedback judgement must be an object or array".into()),
    };
    entries
        .into_iter()
        .map(|entry| {
            let object = entry
                .as_object()
                .ok_or("feedback judgement entry must be an object")?;
            // Preserve Python's field checks; missing fields make the
            // judgement non-actionable instead of fabricating their values.
            let validity = object
                .get("validity")
                .and_then(Value::as_str)
                .ok_or("feedback judgement validity must be text")?;
            let attitude = object
                .get("user_attitude")
                .and_then(Value::as_str)
                .ok_or("feedback judgement user_attitude must be text")?;
            let corrected_info = object
                .get("corrected_info")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let key = object.get("key").cloned();
            let tags = object.get("tags").cloned();
            Ok(FeedbackJudgement {
                validity: validity.to_owned(),
                user_attitude: attitude.to_owned(),
                corrected_info: corrected_info.to_owned(),
                key,
                tags,
            })
        })
        .collect()
}

/// Python feedback helper's approximate token count, used to keep graph update
/// prompts below their fixed 500-token chunk budget.
pub fn estimate_feedback_tokens(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    let chinese = text
        .chars()
        .filter(|ch| ('\u{4e00}'..='\u{9fff}').contains(ch))
        .count();
    let words = text
        .split_whitespace()
        .filter(|part| {
            !part
                .chars()
                .any(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch))
                && part.chars().any(char::is_alphabetic)
        })
        .count();
    let other = text.chars().count().saturating_sub(chinese);
    ((chinese as f64 * 1.5 + words as f64 * 1.33 + other as f64 * 0.5) as usize).max(1)
}

/// Python should_keep_update: skip small changes for short memories and tiny
/// changes for long memories. Character-set similarity (not edit distance) is
/// part of the original behavior and is deliberately retained.
pub fn should_keep_feedback_update(new_text: &str, old_text: &str) -> bool {
    let old_len = estimate_feedback_tokens(old_text);
    let old: std::collections::HashSet<char> = old_text.chars().collect();
    let new: std::collections::HashSet<char> = new_text.chars().collect();
    let union = old.union(&new).count();
    let similarity = if union == 0 {
        1.0
    } else {
        old.intersection(&new).count() as f64 / union as f64
    };
    let change = 1.0 - similarity;
    if change == 0.0 {
        return false;
    }
    if old_len < 200 {
        change < 0.7
    } else {
        change < 0.2
    }
}

/// Build upstream-shaped no-op result for blank feedback or model judgement
/// failures. Callers must not turn this into an invented add/update record.
pub fn empty_feedback_record() -> Value {
    serde_json::json!({"record":{"add":[],"update":[]}})
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatFeedback {
    pub rating: i8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
}

impl ChatFeedback {
    pub fn new(rating: i8, comment: Option<String>) -> Result<Self, String> {
        if !(1..=5).contains(&rating) {
            return Err("feedback rating must be between 1 and 5".into());
        }
        Ok(Self {
            rating,
            comment: comment.and_then(|value| (!value.trim().is_empty()).then_some(value)),
        })
    }
}

pub fn update_feedback(
    result: &mut crate::memos_chat::ChatResult,
    rating: i8,
    comment: Option<String>,
) -> Result<(), String> {
    result.feedback = Some(ChatFeedback::new(rating, comment)?);
    Ok(())
}

pub fn update_feedback_json(
    result: &Value,
    rating: i8,
    comment: Option<String>,
) -> Result<Value, String> {
    let mut result: crate::memos_chat::ChatResult = serde_json::from_value(result.clone())
        .map_err(|error| format!("invalid chat result: {error}"))?;
    update_feedback(&mut result, rating, comment)?;
    serde_json::to_value(result).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memos_chat::aggregate_chat;
    use serde_json::json;

    #[test]
    fn feedback_updates_serializable_chat_result() {
        let mut result = aggregate_chat(&[json!({"role":"user","content":"hi"})], "memos").unwrap();
        update_feedback(&mut result, 5, Some("useful".into())).unwrap();
        let json = serde_json::to_value(&result).unwrap();
        assert_eq!(json["feedback"]["rating"], 5);
        assert_eq!(json["feedback"]["comment"], "useful");
    }

    #[test]
    fn invalid_feedback_is_rejected_without_update() {
        let mut result =
            aggregate_chat(&[json!({"role":"user","content":"hi"})], "native").unwrap();
        assert!(update_feedback(&mut result, 0, None).is_err());
        assert!(result.feedback.is_none());
    }

    #[test]
    fn feedback_judgement_parser_matches_upstream_shape_and_filters_invalid_rows() {
        let rows = parse_feedback_judgements(
            "analysis:\n```json\n[{\"validity\":\"true\",\"user_attitude\":\"dissatisfied\",\"corrected_info\":\"User prefers tea.\",\"key\":\"drink preference\",\"tags\":[\"tea\"]},{\"validity\":\"false\",\"user_attitude\":\"irrelevant\",\"corrected_info\":\"\",\"key\":\"\",\"tags\":[]}]\n```",
        )
        .unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows[0].is_actionable());
        assert!(!rows[1].is_actionable());
        assert!(parse_feedback_judgements("no json here").is_err());
    }

    #[test]
    fn feedback_judgement_actionability_matches_python_field_presence_checks() {
        let rows = parse_feedback_judgements(
            r#"[{"validity":"true","user_attitude":"dissatisfied","corrected_info":"corrected","key":"","tags":[]},{"validity":"true","user_attitude":"dissatisfied","corrected_info":"corrected","key":"key"},{"validity":"true","user_attitude":"dissatisfied","corrected_info":"corrected","tags":[]}]"#,
        )
        .unwrap();
        assert!(rows[0].is_actionable());
        assert!(!rows[1].is_actionable());
        assert!(!rows[2].is_actionable());
    }

    #[test]
    fn feedback_similarity_and_blank_result_follow_python_helpers() {
        assert!(should_keep_feedback_update(
            "The user likes tea",
            "The user likes coffee"
        ));
        let old = "abcdefghijklmnopqrstuvwxyz".repeat(10);
        assert!(!should_keep_feedback_update("0123456789", &old));
        assert_eq!(
            empty_feedback_record(),
            json!({"record":{"add":[],"update":[]}})
        );
        assert_eq!(estimate_feedback_tokens(""), 0);
    }
}
