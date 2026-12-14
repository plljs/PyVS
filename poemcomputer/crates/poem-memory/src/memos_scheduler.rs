//! MemOS scheduler message and running-task contracts, without Python objects.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}
fn trace() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
fn now() -> String {
    Utc::now().to_rfc3339()
}

pub const QUERY_TASK_LABEL: &str = "query";
pub const ANSWER_TASK_LABEL: &str = "answer";
pub const ADD_TASK_LABEL: &str = "add";
pub const MEM_READ_TASK_LABEL: &str = "mem_read";
pub const MEM_ORGANIZE_TASK_LABEL: &str = "mem_organize";
pub const MEM_DREAM_TASK_LABEL: &str = "mem_dream";
pub const MEM_UPDATE_TASK_LABEL: &str = "mem_update";
pub const MEM_ARCHIVE_TASK_LABEL: &str = "mem_archive";
pub const API_MIX_SEARCH_TASK_LABEL: &str = "api_mix_search";
pub const PREF_ADD_TASK_LABEL: &str = "pref_add";
pub const MEM_FEEDBACK_TASK_LABEL: &str = "mem_feedback";

/// Payload carried by the `mem_feedback` scheduler task.  Python's
/// FeedbackMessageHandler accepts a JSON object and forwards these fields to
/// MemFeedback; keeping the wire shape typed prevents silently dropping
/// feedback context when tasks cross the queue boundary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FeedbackTaskPayload {
    #[serde(default, alias = "feedbackContent")]
    pub feedback_content: Option<String>,
    #[serde(default)]
    pub history: Vec<Value>,
    #[serde(default, alias = "retrievedMemoryIds")]
    pub retrieved_memory_ids: Vec<String>,
    #[serde(default, alias = "feedbackTime")]
    pub feedback_time: Option<String>,
    #[serde(default, alias = "sessionId")]
    pub session_id: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub info: Option<Value>,
}

impl FeedbackTaskPayload {
    /// Decode a scheduler message's JSON content.  Non-object JSON and
    /// malformed payloads are rejected just like the Python handler (which
    /// logs and returns without invoking the feedback server).
    pub fn from_content(content: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(content)
            .map_err(|error| format!("invalid feedback JSON: {error}"))?;
        if !value.is_object() {
            return Err("feedback payload must be a JSON object".into());
        }
        serde_json::from_value(value).map_err(|error| format!("invalid feedback payload: {error}"))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Permission {
    Read,
    Write,
    Delete,
    Execute,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PermissionDict {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<Vec<Permission>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem_cube_id: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UserContext {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem_cube_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manager_user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<Vec<PermissionDict>>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScheduleMessageItem {
    #[serde(default = "id")]
    pub item_id: String,
    #[serde(default)]
    pub redis_message_id: String,
    #[serde(default)]
    pub stream_key: String,
    pub user_id: String,
    #[serde(default = "trace")]
    pub trace_id: String,
    pub mem_cube_id: String,
    #[serde(default)]
    pub session_id: String,
    pub label: String,
    pub content: String,
    #[serde(default = "now")]
    pub timestamp: String,
    #[serde(default)]
    pub user_name: String,
    #[serde(default)]
    pub info: Option<serde_json::Map<String, Value>>,
    #[serde(default)]
    pub api_path: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub chat_history: Option<Vec<Value>>,
    #[serde(default)]
    pub user_context: Option<UserContext>,
}
impl ScheduleMessageItem {
    pub fn validate(&self) -> Result<(), String> {
        if [&self.item_id, &self.user_id, &self.mem_cube_id, &self.label]
            .iter()
            .any(|value| value.trim().is_empty())
        {
            return Err("scheduler identity, user, cube and label must be nonempty".into());
        }
        if DateTime::parse_from_rfc3339(&self.timestamp).is_err()
            && chrono::NaiveDateTime::parse_from_str(&self.timestamp, "%Y-%m-%dT%H:%M:%S%.f")
                .is_err()
        {
            return Err("invalid scheduler timestamp".into());
        }
        Ok(())
    }
    /// MemOS Redis wire contract uses cube_id rather than mem_cube_id and JSON strings.
    pub fn to_stream_fields(&self) -> Result<BTreeMap<String, String>, String> {
        self.validate()?;
        let raw = json!({"item_id":self.item_id,"user_id":self.user_id,"cube_id":self.mem_cube_id,
            "trace_id":self.trace_id,"session_id":self.session_id,"label":self.label,"cube":"Not Applicable",
            "content":self.content,"timestamp":self.timestamp,"user_name":self.user_name,
            "info":self.info.clone().unwrap_or_default(),"task_id":self.task_id.clone().unwrap_or_default(),
            "api_path":self.api_path.clone().unwrap_or_default(),"chat_history":self.chat_history.clone().unwrap_or_default(),
            "user_context":self.user_context});
        Ok(raw
            .as_object()
            .unwrap()
            .iter()
            .map(|(key, value)| {
                (
                    key.clone(),
                    match value {
                        Value::Null => String::new(),
                        Value::String(s) => s.clone(),
                        value => value.to_string(),
                    },
                )
            })
            .collect())
    }
    pub fn from_stream_fields(fields: &BTreeMap<String, String>) -> Result<Self, String> {
        let required = |key: &str| {
            fields
                .get(key)
                .cloned()
                .ok_or_else(|| format!("missing scheduler field: {key}"))
        };
        let mut raw = json!({"user_id":required("user_id")?,"mem_cube_id":required("cube_id")?,"label":required("label")?,"content":required("content")?});
        for key in ["item_id", "trace_id", "session_id", "user_name"] {
            if let Some(value) = fields.get(key) {
                raw[key] = json!(value);
            }
        }
        if let Some(value) = fields.get("timestamp").filter(|v| !v.is_empty()) {
            raw["timestamp"] = json!(value);
        }
        for key in ["info", "chat_history", "user_context"] {
            raw[key] = fields
                .get(key)
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or(Value::Null);
        }
        for key in ["task_id", "api_path"] {
            raw[key] = fields
                .get(key)
                .filter(|s| !s.is_empty())
                .map(|s| json!(s))
                .unwrap_or(Value::Null);
        }
        let message: Self = serde_json::from_value(raw).map_err(|error| error.to_string())?;
        message.validate()?;
        Ok(message)
    }
    pub fn from_utf8_stream_fields(fields: &[(Vec<u8>, Vec<u8>)]) -> Result<Self, String> {
        let mut decoded = BTreeMap::new();
        for (key, value) in fields {
            decoded.insert(
                String::from_utf8(key.clone()).map_err(|_| "invalid stream key UTF-8")?,
                String::from_utf8(value.clone()).map_err(|_| "invalid stream value UTF-8")?,
            );
        }
        Self::from_stream_fields(&decoded)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunningTaskItem {
    #[serde(default = "id")]
    pub item_id: String,
    pub user_id: String,
    pub mem_cube_id: String,
    pub task_info: String,
    pub task_name: String,
    #[serde(default = "Utc::now")]
    pub start_time: DateTime<Utc>,
    #[serde(default)]
    pub end_time: Option<DateTime<Utc>>,
    #[serde(default = "running")]
    pub status: String,
    #[serde(default)]
    pub result: Option<Value>,
    #[serde(default)]
    pub error_message: Option<String>,
    #[serde(default)]
    pub messages: Option<Vec<Value>>,
}
fn running() -> String {
    "running".into()
}
impl RunningTaskItem {
    pub fn validate(&self) -> Result<(), String> {
        if self.user_id.is_empty() || self.mem_cube_id.is_empty() {
            Err("running task user and cube must be nonempty".into())
        } else {
            Ok(())
        }
    }
    pub fn mark_completed(&mut self, result: Option<Value>, at: DateTime<Utc>) {
        self.end_time = Some(at);
        self.status = "completed".into();
        self.result = result;
    }
    pub fn mark_failed(&mut self, error: String, at: DateTime<Utc>) {
        self.end_time = Some(at);
        self.status = "failed".into();
        self.error_message = Some(error);
    }
    pub fn duration_seconds(&self) -> Option<f64> {
        self.end_time
            .map(|end| {
                (end - self.start_time)
                    .num_microseconds()
                    .map(|micros| micros as f64 / 1e6)
            })
            .flatten()
    }
    pub fn execution_info(&self) -> String {
        let duration = self
            .duration_seconds()
            .filter(|s| *s != 0.0)
            .map(|s| format!("{s:.2}s"))
            .unwrap_or_else(|| "ongoing".into());
        format!(
            "Task {} (ID: {}) for user {}, cube {} - Status: {}, Duration: {}",
            self.task_name,
            self.item_id.chars().take(8).collect::<String>(),
            self.user_id,
            self.mem_cube_id,
            self.status,
            duration
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upstream_task_labels_are_available_to_all_local_handlers() {
        assert_eq!(QUERY_TASK_LABEL, "query");
        assert_eq!(ANSWER_TASK_LABEL, "answer");
        assert_eq!(ADD_TASK_LABEL, "add");
        assert_eq!(MEM_READ_TASK_LABEL, "mem_read");
        assert_eq!(MEM_ORGANIZE_TASK_LABEL, "mem_organize");
        assert_eq!(MEM_DREAM_TASK_LABEL, "mem_dream");
        assert_eq!(MEM_UPDATE_TASK_LABEL, "mem_update");
        assert_eq!(MEM_ARCHIVE_TASK_LABEL, "mem_archive");
        assert_eq!(API_MIX_SEARCH_TASK_LABEL, "api_mix_search");
        assert_eq!(PREF_ADD_TASK_LABEL, "pref_add");
        assert_eq!(MEM_FEEDBACK_TASK_LABEL, "mem_feedback");
    }

    #[test]
    fn scheduler_stream_preserves_context_and_unicode_and_checks_shapes() {
        let message:ScheduleMessageItem=serde_json::from_value(json!({"user_id":"alice","mem_cube_id":"cube","label":"add","content":"记住 Rust","timestamp":"2024-07-22T12:00:00+00:00","info":{"nested":[1,2]},"chat_history":[{"role":"user","content":"你好"}],"user_context":{"project_id":"project","custom":true},"task_id":"batch"})).unwrap();
        let fields = message.to_stream_fields().unwrap();
        assert_eq!(fields["cube_id"], "cube");
        assert_eq!(fields["cube"], "Not Applicable");
        assert!(!fields.contains_key("mem_cube_id"));
        let restored = ScheduleMessageItem::from_stream_fields(&fields).unwrap();
        assert_eq!(restored, message);
        let bytes = fields
            .iter()
            .map(|(k, v)| (k.as_bytes().to_vec(), v.as_bytes().to_vec()))
            .collect::<Vec<_>>();
        assert_eq!(
            ScheduleMessageItem::from_utf8_stream_fields(&bytes).unwrap(),
            message
        );
        let mut malformed = fields.clone();
        malformed.insert("info".into(), "not JSON".into());
        assert!(
            ScheduleMessageItem::from_stream_fields(&malformed)
                .unwrap()
                .info
                .is_none()
        );
        malformed.insert("info".into(), "[]".into());
        assert!(ScheduleMessageItem::from_stream_fields(&malformed).is_err());
        malformed = fields.clone();
        malformed.remove("cube_id");
        assert!(ScheduleMessageItem::from_stream_fields(&malformed).is_err());
        malformed = fields.clone();
        malformed.insert(
            "user_context".into(),
            json!({"operation":[{"permissions":["admin"]}]}).to_string(),
        );
        assert!(ScheduleMessageItem::from_stream_fields(&malformed).is_err());
        assert!(ScheduleMessageItem::from_utf8_stream_fields(&[(vec![255], vec![1])]).is_err());
    }
    #[test]
    fn running_task_records_duration_and_result() {
        let mut task:RunningTaskItem=serde_json::from_value(json!({"user_id":"alice","mem_cube_id":"cube","task_info":"reading","task_name":"read","start_time":"2024-01-01T00:00:00Z"})).unwrap();
        task.validate().unwrap();
        assert!(task.duration_seconds().is_none());
        task.mark_completed(
            Some(json!({"count":2})),
            task.start_time + chrono::Duration::milliseconds(1250),
        );
        assert_eq!(task.duration_seconds(), Some(1.25));
        assert!(task.execution_info().ends_with("Duration: 1.25s"));
        task.mark_failed(
            "failed".into(),
            task.start_time + chrono::Duration::seconds(2),
        );
        assert_eq!(task.status, "failed");
        assert_eq!(task.error_message.as_deref(), Some("failed"));
        task.user_id.clear();
        assert!(task.validate().is_err());
    }

    #[test]
    fn feedback_payload_preserves_upstream_context_and_aliases() {
        let payload = FeedbackTaskPayload::from_content(
            r#"{"feedbackContent":"I prefer blue","retrievedMemoryIds":["m1"],"history":[{"role":"user"}],"sessionId":"s1"}"#,
        )
        .unwrap();
        assert_eq!(payload.feedback_content.as_deref(), Some("I prefer blue"));
        assert_eq!(payload.retrieved_memory_ids, vec!["m1"]);
        assert_eq!(payload.session_id.as_deref(), Some("s1"));
        assert!(FeedbackTaskPayload::from_content("[]").is_err());
        assert!(FeedbackTaskPayload::from_content("not-json").is_err());
    }
}
