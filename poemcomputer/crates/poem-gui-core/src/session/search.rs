use super::{MessageData, ProcessItemData, ToolResultData};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub(super) enum SearchMatcher {
    Plain(String),
    Pattern(regex::Regex),
}

impl SearchMatcher {
    pub(super) fn new(query: &str) -> Option<Self> {
        let query = query.trim();
        if query.is_empty() {
            return None;
        }

        if let Some(pattern) = regex_query(query) {
            return regex::RegexBuilder::new(pattern)
                .case_insensitive(true)
                .build()
                .ok()
                .map(Self::Pattern);
        }

        if has_wildcards(query) {
            let pattern = wildcard_to_regex(query);
            return regex::RegexBuilder::new(&pattern)
                .case_insensitive(true)
                .build()
                .ok()
                .map(Self::Pattern);
        }

        Some(Self::Plain(query.to_lowercase()))
    }

    pub(super) fn find(&self, haystack: &str) -> Option<usize> {
        match self {
            Self::Plain(query) => {
                let lower = haystack.to_lowercase();
                let byte_index = lower.find(query)?;
                Some(lower[..byte_index].chars().count())
            }
            Self::Pattern(regex) => {
                let matched = regex.find(haystack)?;
                Some(haystack[..matched.start()].chars().count())
            }
        }
    }

    pub(super) fn find_all(&self, haystack: &str) -> Vec<usize> {
        match self {
            Self::Plain(query) => plain_find_all(haystack, query),
            Self::Pattern(regex) => regex
                .find_iter(haystack)
                .filter(|matched| !matched.as_str().is_empty())
                .map(|matched| haystack[..matched.start()].chars().count())
                .collect(),
        }
    }
}

fn plain_find_all(haystack: &str, query: &str) -> Vec<usize> {
    if query.is_empty() {
        return Vec::new();
    }

    let lower = haystack.to_lowercase();
    let mut matches = Vec::new();
    let mut search_start = 0;
    while search_start < lower.len() {
        let Some(relative_index) = lower[search_start..].find(query) else {
            break;
        };
        let byte_index = search_start + relative_index;
        matches.push(lower[..byte_index].chars().count());
        search_start = byte_index + query.len();
    }
    matches
}

fn regex_query(query: &str) -> Option<&str> {
    if let Some(pattern) = query.strip_prefix("re:") {
        return (!pattern.trim().is_empty()).then_some(pattern.trim());
    }
    if query.starts_with('/') && query.ends_with('/') && query.len() > 2 {
        return Some(&query[1..query.len() - 1]);
    }
    None
}

fn has_wildcards(query: &str) -> bool {
    query.contains('*') || query.contains('?')
}

fn wildcard_to_regex(query: &str) -> String {
    let mut pattern = String::from("(?s)");
    for ch in query.chars() {
        match ch {
            '*' => pattern.push_str(".*"),
            '?' => pattern.push('.'),
            _ => pattern.push_str(&regex::escape(&ch.to_string())),
        }
    }
    pattern
}

#[derive(Debug, Clone, Copy)]
pub(super) struct SearchScopeSet {
    pub(super) question: bool,
    pub(super) answer: bool,
    pub(super) thinking: bool,
    pub(super) tool_call: bool,
    pub(super) todo: bool,
}

impl SearchScopeSet {
    fn all() -> Self {
        Self {
            question: true,
            answer: true,
            thinking: true,
            tool_call: true,
            todo: true,
        }
    }

    pub(super) fn from_requested(scopes: Option<&[String]>) -> Self {
        let Some(scopes) = scopes else {
            return Self::all();
        };
        if scopes.is_empty() {
            return Self::all();
        }

        let normalized: HashSet<String> = scopes
            .iter()
            .map(|scope| scope.trim().to_ascii_lowercase())
            .filter(|scope| !scope.is_empty())
            .collect();
        if normalized.is_empty() {
            return Self::all();
        }

        Self {
            question: normalized.contains("question") || normalized.contains("question_text"),
            answer: normalized.contains("answer") || normalized.contains("answer_text"),
            thinking: normalized.contains("thinking") || normalized.contains("thinking_text"),
            tool_call: normalized.contains("tool_call") || normalized.contains("tool_call_text"),
            todo: normalized.contains("todo") || normalized.contains("todo_text"),
        }
    }
}

pub(super) fn make_search_preview(content: &str, match_char_index: usize) -> String {
    let preview_start = match_char_index.saturating_sub(50);
    let preview_len = 100;
    let mut preview: String = content
        .chars()
        .skip(preview_start)
        .take(preview_len)
        .collect();
    if content.chars().count() > preview_start + preview_len {
        preview.push_str("...");
    }
    preview
}

pub(super) fn message_thinking_search_text(message: &MessageData) -> String {
    let mut parts = Vec::new();
    if let Some(thinking) = message.thinking.as_deref() {
        parts.push(thinking.to_string());
    }
    for item in &message.process_items {
        if let ProcessItemData::Text { text } = item {
            parts.push(text.clone());
        }
    }
    parts.join("\n\n")
}

pub(super) fn message_tool_search_text(message: &MessageData, todo_only: bool) -> String {
    let mut parts = Vec::new();
    for item in &message.process_items {
        if let ProcessItemData::Tool { tool } = item {
            push_tool_search_text(&mut parts, tool, todo_only);
        }
    }
    if let Some(tool) = &message.tool_use {
        push_tool_search_text(&mut parts, tool, todo_only);
    }
    for tool in &message.tool_uses {
        push_tool_search_text(&mut parts, tool, todo_only);
    }
    parts.join("\n\n")
}

fn push_tool_search_text(parts: &mut Vec<String>, tool: &ToolResultData, todo_only: bool) {
    let is_todo = is_todo_tool(&tool.tool_name);
    if todo_only != is_todo {
        return;
    }
    parts.push(tool_to_search_text(tool, todo_only));
}

fn is_todo_tool(tool_name: &str) -> bool {
    let normalized = tool_name
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    normalized == "todowrite" || normalized == "todo"
}

fn tool_to_search_text(tool: &ToolResultData, todo_only: bool) -> String {
    let mut parts = Vec::new();
    parts.push(tool.tool_name.clone());
    if let Some(status) = tool.status.as_deref() {
        parts.push(status.to_string());
    }
    if let Some(error) = tool.error.as_deref() {
        parts.push(error.to_string());
    }
    parts.extend(tool.progress.iter().cloned());
    if let Some(input) = &tool.input {
        parts.push(json_to_search_text(input, todo_only));
    }
    parts.push(json_to_search_text(&tool.result, todo_only));
    parts.join("\n")
}

fn json_to_search_text(value: &serde_json::Value, todo_only: bool) -> String {
    if todo_only {
        let mut parts = Vec::new();
        collect_todo_json_text(value, &mut parts);
        if !parts.is_empty() {
            return parts.join("\n");
        }
    }
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

fn collect_todo_json_text(value: &serde_json::Value, parts: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, child) in map {
                let normalized_key = key.to_ascii_lowercase();
                if matches!(
                    normalized_key.as_str(),
                    "todos"
                        | "newtodos"
                        | "oldtodos"
                        | "content"
                        | "activeform"
                        | "status"
                        | "id"
                        | "completed"
                ) {
                    collect_todo_json_text(child, parts);
                } else if child.is_object() || child.is_array() {
                    collect_todo_json_text(child, parts);
                }
            }
        }
        serde_json::Value::Array(values) => {
            for child in values {
                collect_todo_json_text(child, parts);
            }
        }
        serde_json::Value::String(value) => parts.push(value.clone()),
        serde_json::Value::Bool(value) => parts.push(value.to_string()),
        serde_json::Value::Number(value) => parts.push(value.to_string()),
        serde_json::Value::Null => {}
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResult {
    pub session_id: String,
    pub session_title: String,
    pub working_directory: String,
    pub message_id: String,
    pub role: String,
    pub source: String,
    pub match_index: usize,
    pub content_preview: String,
    pub timestamp: i64,
}
