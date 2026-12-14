//! Append-only, encrypted server retention while desktop/mobile sharing is enabled.
use std::{collections::{HashMap, HashSet}, sync::Arc, time::{Duration, Instant}};
use poem_android::session::HappySession;
use poem_gui_core::runtime::GuiRuntime;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const PART_BYTES: usize = 128 * 1024;
const MAX_PARTS: usize = 256;
fn hash(bytes: &[u8]) -> String { format!("{:x}", Sha256::digest(bytes)) }

fn chunks(raw: &str) -> Vec<&str> {
    let mut result = Vec::new();
    let mut start = 0;
    while start < raw.len() {
        let mut end = (start + PART_BYTES).min(raw.len());
        while !raw.is_char_boundary(end) { end -= 1; }
        result.push(&raw[start..end]);
        start = end;
    }
    result
}

fn message_entries(message: &Value, position: usize) -> Result<(String, Vec<Value>), String> {
    let id = message["id"].as_str().filter(|s| !s.is_empty()).ok_or("message id missing")?;
    let raw = serde_json::to_string(message).map_err(|_| "message serialization failed")?;
    let revision = hash(raw.as_bytes());
    let parts = chunks(&raw);
    if parts.len() > MAX_PARTS { return Err("message exceeds 32 MiB archival limit; local original retained".into()); }
    let entries = parts.iter().enumerate().map(|(part, data)| json!({
        "id":id, "position":position, "revision":revision,
        "part":part, "parts":parts.len(), "data":data,
    })).collect();
    Ok((format!("{}:{revision}", hash(id.as_bytes())), entries))
}

async fn send(session: &HappySession, metadata: &Value, entries: &[Value], probe: bool) -> Result<Value, String> {
    let response = session.archive_history(&json!({"session":metadata,"entries":entries,"probe":probe})).await
        .map_err(|_| "encrypted history upload failed; will retry")?;
    if response["ok"] != true { return Err("history archive acknowledgement missing".into()); }
    // Initial backfill must not monopolize bandwidth or the relay rate limiter.
    tokio::time::sleep(Duration::from_millis(160)).await;
    Ok(response)
}

pub async fn run(session: Arc<HappySession>, runtime: Arc<GuiRuntime>) {
    let mut known = HashSet::<String>::new();
    let mut probed = HashSet::<String>::new();
    let mut summaries = HashMap::<String, String>::new();
    let mut full_scan = Instant::now();
    loop {
        let handler = runtime.session_handler.clone();
        let list = tokio::task::spawn_blocking(move || crate::commands::session::list_sessions_blocking(&handler)).await;
        let force = full_scan.elapsed() >= Duration::from_secs(300);
        if force { full_scan = Instant::now(); }
        if let Ok(list) = list {
            for summary in list {
                let id = summary.id.clone();
                let Ok(metadata) = serde_json::to_value(&summary) else { continue };
                let signature = hash(metadata.to_string().as_bytes());
                if !force && summary.status != "running" && summaries.get(&id) == Some(&signature) { continue; }
                if !probed.contains(&id) {
                    match send(&session, &metadata, &[], true).await {
                        Ok(response) => {
                            if let Some(keys) = response["known"].as_array() {
                                for key in keys.iter().filter_map(Value::as_str) { known.insert(format!("{id}:{key}")); }
                            }
                            probed.insert(id.clone());
                        }
                        Err(_) => { poem_android::session::relay_log("服务器会话留存暂不可用，保留本地记录并稍后重试"); break; }
                    }
                }
                let handler = runtime.session_handler.clone();
                let read_id = id.clone();
                let loaded = tokio::task::spawn_blocking(move || crate::commands::session::get_session_messages_by_id_blocking(&handler, &read_id)).await;
                let Ok(Ok(messages)) = loaded else { continue };
                let Ok(messages) = serde_json::to_value(messages) else { continue };
                let Some(messages) = messages.as_array() else { continue };
                let mut pending = Vec::new();
                let mut acknowledged = Vec::new();
                let mut bytes = 0;
                let mut failed = false;
                let mut oversized = false;
                for (position, message) in messages.iter().enumerate() {
                    let (key, entries) = match message_entries(message, position) {
                        Ok(value) => value,
                        Err(error) => { poem_android::session::relay_log(&error); oversized = true; continue; }
                    };
                    let key = format!("{id}:{key}");
                    if known.contains(&key) { continue; }
                    for entry in entries {
                        let size = entry.to_string().len();
                        if !pending.is_empty() && (pending.len() >= 100 || bytes + size > 600_000) {
                            if send(&session, &metadata, &pending, false).await.is_err() { failed = true; break; }
                            pending.clear(); bytes = 0;
                        }
                        bytes += size;
                        pending.push(entry);
                    }
                    if failed { break; }
                    acknowledged.push(key);
                }
                if !failed && send(&session, &metadata, &pending, false).await.is_ok() {
                    known.extend(acknowledged);
                    // Keep retrying the exceptional item, without blocking other messages.
                    if !oversized { summaries.insert(id, signature); }
                }
                else { poem_android::session::relay_log("会话留存未完成，已保留本地原文，下轮补传未确认内容"); }
            }
        }
        tokio::time::sleep(Duration::from_secs(15)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chunks_preserve_unicode_and_full_tool_payloads() {
        let message = json!({"id":"m1","role":"assistant","content":"你好😀".repeat(40_000),
            "thinking":"推理", "tool_uses":[{"tool_name":"read_file","result":{"text":"完整输出"}}]});
        let (key, entries) = message_entries(&message, 7).unwrap();
        assert!(entries.len() > 1);
        assert!(entries.iter().all(|v| v["data"].as_str().unwrap().len() <= PART_BYTES));
        let raw: String = entries.iter().map(|v| v["data"].as_str().unwrap()).collect();
        assert_eq!(serde_json::from_str::<Value>(&raw).unwrap(), message);
        assert!(key.ends_with(&hash(raw.as_bytes())));
        assert_eq!(message_entries(&message, 7).unwrap().0, key);
    }
    #[test]
    fn edits_get_a_new_revision() {
        assert_ne!(message_entries(&json!({"id":"a","content":"old"}),0).unwrap().0,
            message_entries(&json!({"id":"a","content":"new"}),0).unwrap().0);
    }
}
