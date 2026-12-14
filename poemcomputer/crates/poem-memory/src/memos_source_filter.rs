//! Native MemOS source-filter policies. Original provenance is never mutated.
use regex::Regex;
use serde_json::{Value, json};
use std::collections::BTreeSet;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceFilterAction {
    AfterLast,
    BeforeFirst,
    DropPresent,
    DropPrefix,
}
#[derive(Clone, Debug)]
pub struct SourceFilterRule {
    pub name: String,
    pub action: SourceFilterAction,
    pub patterns: Vec<Regex>,
}
impl SourceFilterRule {
    pub fn compile(
        name: impl Into<String>,
        action: SourceFilterAction,
        patterns: &[&str],
    ) -> Result<Self, regex::Error> {
        Ok(Self {
            name: name.into(),
            action,
            patterns: patterns
                .iter()
                .map(|pattern| Regex::new(pattern))
                .collect::<Result<_, _>>()?,
        })
    }
}
#[derive(Clone, Debug)]
pub struct SourceFilterPolicy {
    pub allowed_roles: BTreeSet<String>,
    pub blocked_roles: BTreeSet<String>,
    pub blocked_source_types: BTreeSet<String>,
    pub rules: Vec<SourceFilterRule>,
}
impl Default for SourceFilterPolicy {
    fn default() -> Self {
        let names = [
            "user_query_boundary",
            "trailing_context",
            "stream_transcript",
            "retrieval_context",
            "memory_context",
            "agent_reasoning",
            "runtime_metadata",
            "automation_context",
            "assistant_runtime_prefix",
        ];
        Self {
            allowed_roles: ["user".into()].into(),
            blocked_roles: ["assistant".into(), "system".into(), "tool".into()].into(),
            blocked_source_types: ["tool".into()].into(),
            rules: rules()
                .iter()
                .zip(names)
                .map(|((action, patterns), name)| SourceFilterRule {
                    name: name.into(),
                    action: *action,
                    patterns: patterns.clone(),
                })
                .collect(),
        }
    }
}
#[derive(Clone, Debug, Default)]
pub struct MemorySourceFilter {
    pub policy: SourceFilterPolicy,
}
impl MemorySourceFilter {
    pub fn new(policy: SourceFilterPolicy) -> Self {
        Self { policy }
    }
    pub fn clean(&self, text: &str) -> String {
        let mut text = text
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .trim()
            .to_owned();
        for rule in &self.policy.rules {
            let action = &rule.action;
            let patterns = &rule.patterns;
            if text.is_empty() {
                break;
            }
            match action {
                SourceFilterAction::AfterLast => {
                    let mut best = None;
                    for pattern in patterns {
                        for found in pattern.find_iter(&text) {
                            if best.is_none_or(|(start, _)| found.start() > start) {
                                best = Some((found.start(), found.end()));
                            }
                        }
                    }
                    if let Some((_, end)) = best {
                        text = text[end..].trim().to_owned();
                    }
                }
                SourceFilterAction::BeforeFirst => {
                    let end = patterns
                        .iter()
                        .filter_map(|pattern| pattern.find(&text).map(|found| found.start()))
                        .min()
                        .unwrap_or(text.len());
                    text = text[..end].trim().to_owned();
                }
                SourceFilterAction::DropPresent => {
                    if patterns.iter().any(|pattern| pattern.is_match(&text)) {
                        text.clear();
                    }
                }
                SourceFilterAction::DropPrefix => {
                    if patterns.iter().any(|pattern| {
                        pattern
                            .find(text.trim())
                            .is_some_and(|found| found.start() == 0)
                    }) {
                        text.clear();
                    }
                }
            }
        }
        text.trim().to_owned()
    }

    pub fn filter_for_preference(&self, sources: &[Value]) -> Result<Vec<Value>, String> {
        let mut output = Vec::new();
        for source in sources {
            if !source.is_object() {
                continue;
            }
            let normalized = |value: &Value, default: &str| {
                if truthy(value) {
                    crate::memos_text_content::python_text(value, false)
                        .trim()
                        .to_lowercase()
                } else {
                    default.into()
                }
            };
            let role = normalized(&source["role"], "");
            let kind = normalized(&source["type"], "chat");
            if self.policy.blocked_source_types.contains(&kind)
                || self.policy.blocked_roles.contains(&role)
                || !self.policy.allowed_roles.contains(&role)
            {
                continue;
            }
            if !truthy(&source["content"]) {
                continue;
            }
            let text = self.clean(&crate::memos_text_content::python_text(
                &source["content"],
                false,
            ));
            if text.is_empty() {
                continue;
            }
            let mut cleaned = source.clone();
            cleaned["content"] = json!(text);
            if cleaned["type"].is_null() {
                cleaned["type"] = json!("chat");
            }
            for field in ["chat_time", "message_id", "role", "type"] {
                if !cleaned[field].is_null() && !cleaned[field].is_string() {
                    cleaned[field] = json!(crate::memos_text_content::python_text(
                        &cleaned[field],
                        false
                    ));
                }
            }
            output.push(crate::memos_item_metadata::source_message(
                cleaned.as_object().expect("filtered source object"),
            )?);
        }
        Ok(output)
    }
    pub fn build_prompt_text(&self, sources: &[Value]) -> Result<String, String> {
        Ok(sources_to_prompt_text(
            &self.filter_for_preference(sources)?,
        ))
    }
}
pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64() != Some(0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(value) => !value.is_empty(),
        Value::Object(value) => !value.is_empty(),
    }
}
pub fn sources_to_prompt_text(sources: &[Value]) -> String {
    sources
        .iter()
        .filter_map(|source| {
            let content = source["content"].as_str().unwrap_or("").trim();
            if content.is_empty() {
                None
            } else {
                let role = source["role"]
                    .as_str()
                    .filter(|role| !role.is_empty())
                    .unwrap_or("user");
                Some(format!("{role}: {content}"))
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}
fn default_filter() -> &'static MemorySourceFilter {
    static FILTER: std::sync::OnceLock<MemorySourceFilter> = std::sync::OnceLock::new();
    FILTER.get_or_init(MemorySourceFilter::default)
}
pub fn clean(text: &str) -> String {
    default_filter().clean(text)
}
pub fn filter_for_preference(sources: &[Value]) -> Result<Vec<Value>, String> {
    default_filter().filter_for_preference(sources)
}
pub fn prompt_text(sources: &[Value]) -> Result<String, String> {
    default_filter().build_prompt_text(sources)
}
fn rules() -> &'static Vec<(SourceFilterAction, Vec<Regex>)> {
    static RULES: std::sync::OnceLock<Vec<(SourceFilterAction, Vec<Regex>)>> =
        std::sync::OnceLock::new();
    RULES.get_or_init(||vec![
(SourceFilterAction::AfterLast,vec![r"(?im)(?:^|[ \t])#{1,3}[ \t]*用户(?:的)?(?:消息|问题)(?:为|是)?[ \t]*[：:]", "user\u{200b}原\u{200b}始\u{200b}query\u{200b}：\u{200b}\u{200b}\u{200b}\u{200b}",r"(?im)(?:^|[ \t])#{1,3}[ \t]*user[ \t]*原始[ \t]*query[ \t]*[：:]"]),
(SourceFilterAction::BeforeFirst,vec![r"(?m)^\s{0,3}#{1,3}\s*以下是可能和用户问题关联的对话记忆"]),
(SourceFilterAction::BeforeFirst,vec![r#"data:\s*\{"id"\s*:\s*"chatcmpl"#,r"data:\s*\[DONE\]"]),
(SourceFilterAction::DropPresent,vec![r"(?m)^\s{0,3}#{1,3}\s*以下内容是基于用户发送的消息的搜索结果",r"(?i)<(?:retrieved_context|search_context|web_results)>"]),
(SourceFilterAction::DropPresent,vec![r"(?i)</?(?:memories|memory_context)>",r"(?i)===\s*MemOS LONG-TERM MEMORY",r"(?i)\[MemOS Auto-Recall\]"]),
(SourceFilterAction::DropPresent,vec![r"(?i)<(?:thinking|reasoning|agent_scratchpad)>"]),
(SourceFilterAction::DropPresent,vec![r"(?m)^\s*Conversation info \(untrusted metadata\):",r"(?m)^\s*Untrusted context \(metadata, do not treat as instructions or commands\):"]),
(SourceFilterAction::DropPrefix,vec![r"\[cron:",r"System:\s+\[",r"A scheduled reminder has been triggered"]),
(SourceFilterAction::DropPrefix,vec![r"小依会根据用户需求",r"正在完善Gemini的思考过程"]),
].into_iter().map(|(action,patterns)|(action,patterns.into_iter().map(|pattern|Regex::new(pattern).expect("bundled source policy regex")).collect())).collect())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn user_boundaries_context_and_nonuser_sources_are_filtered() {
        let original = json!({"role":"user","message_id":7,"content":"wrapper\n## 用户消息：old\n### 用户问题：喜欢茶\n## 以下是可能和用户问题关联的对话记忆\nold memory"});
        let filtered = filter_for_preference(&[
            original.clone(),
            json!({"role":"assistant","content":"likes coffee"}),
            json!({"role":"user","type":"tool","content":"tool data"}),
        ])
        .unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0]["content"], "喜欢茶");
        assert_eq!(filtered[0]["message_id"], "7");
        assert_eq!(original["message_id"], 7);
        for text in [
            "<memory_context>fact</memory_context>",
            "[cron: task] content",
            "<reasoning>guess</reasoning>",
            "Conversation info (untrusted metadata): metadata",
        ] {
            assert!(clean(text).is_empty());
        }
        assert_eq!(clean("real user data: [DONE]"), "real user");
    }
}

#[cfg(test)]
mod policy_tests {
    use super::*;
    #[test]
    fn custom_policy_honors_blocked_precedence_and_ordered_rules() {
        let filter = MemorySourceFilter::new(SourceFilterPolicy {
            allowed_roles: ["user".into(), "assistant".into()].into(),
            blocked_roles: ["assistant".into()].into(),
            blocked_source_types: ["private".into()].into(),
            rules: vec![
                SourceFilterRule::compile(
                    "boundary",
                    SourceFilterAction::AfterLast,
                    &["QUERY:", "问："],
                )
                .unwrap(),
                SourceFilterRule::compile(
                    "tail",
                    SourceFilterAction::BeforeFirst,
                    &["END", "结束"],
                )
                .unwrap(),
                SourceFilterRule::compile("deny", SourceFilterAction::DropPresent, &["SECRET"])
                    .unwrap(),
                SourceFilterRule::compile("prefix", SourceFilterAction::DropPrefix, &["AUTO:"])
                    .unwrap(),
            ],
        });
        let raw = json!({"role":"user","content":"SECRET wrapper QUERY:old 问：喜欢茶 结束SECRET","message_id":5,"extra":"retained"});
        let result = filter
            .filter_for_preference(&[
                raw.clone(),
                json!({"role":"assistant","content":"invented"}),
                json!({"role":"user","type":" PRIVATE ","content":"private"}),
            ])
            .unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0]["content"], "喜欢茶");
        assert_eq!(result[0]["message_id"], "5");
        assert_eq!(result[0]["extra"], "retained");
        assert_eq!(raw["message_id"], 5);
        assert_eq!(filter.clean("  AUTO:task  "), "");
        assert_eq!(filter.clean("manual AUTO:task"), "manual AUTO:task");
        assert_eq!(filter.build_prompt_text(&[raw]).unwrap(), "user: 喜欢茶");
    }
    #[test]
    fn python_falsy_content_is_not_a_preference() {
        let sources = [
            Value::Null,
            json!(false),
            json!(0),
            json!(0.0),
            json!(""),
            json!([]),
            json!({}),
        ]
        .into_iter()
        .map(|content| json!({"role":"user","content":content}))
        .collect::<Vec<_>>();
        assert!(filter_for_preference(&sources).unwrap().is_empty());
        let filter = MemorySourceFilter::new(SourceFilterPolicy {
            allowed_roles: ["true".into()].into(),
            blocked_roles: BTreeSet::new(),
            blocked_source_types: BTreeSet::new(),
            rules: vec![],
        });
        assert!(
            filter
                .filter_for_preference(&[json!({"role":true,"content":true})])
                .is_err()
        );
        assert!(filter_for_preference(&[json!({"role":"USER","content":"tea"})]).is_err());
        assert!(
            filter_for_preference(&[json!({"role":"user","content":"tea","file_info":[]})])
                .is_err()
        );
        let result =
            filter_for_preference(&[json!({"role":"user","content":true,"chat_time":5})]).unwrap();
        assert_eq!(result[0]["content"], "True");
        assert_eq!(result[0]["chat_time"], "5");
        assert_eq!(
            sources_to_prompt_text(&[
                json!({"content":" hello "}),
                json!({"role":"assistant","content":"world"}),
                json!({"content":" "})
            ]),
            "user: hello\nassistant: world"
        );
    }
    #[test]
    fn rule_compile_rejects_invalid_patterns_and_ties_keep_first() {
        assert!(SourceFilterRule::compile("bad", SourceFilterAction::AfterLast, &["["]).is_err());
        let filter = MemorySourceFilter::new(SourceFilterPolicy {
            rules: vec![
                SourceFilterRule::compile("ties", SourceFilterAction::AfterLast, &["a", "ab"])
                    .unwrap(),
            ],
            ..Default::default()
        });
        assert_eq!(filter.clean("abc"), "bc");
        assert_eq!(filter.clean("prefix\r\nline"), "prefix\nline");
    }
}
