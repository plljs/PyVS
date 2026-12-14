//! Encrypted account-scoped cache. The random key stays in the OS credential vault.
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

fn hash(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}
fn root() -> Option<PathBuf> {
    Some(dirs::data_local_dir()?.join("poem").join("sync-cache-v1"))
}
fn key() -> Option<aead::LessSafeKey> {
    static KEY: std::sync::OnceLock<std::sync::Mutex<Option<Vec<u8>>>> = std::sync::OnceLock::new();
    let mut guard = KEY
        .get_or_init(|| std::sync::Mutex::new(None))
        .lock()
        .ok()?;
    if guard.is_none() {
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(std::env::temp_dir().join("poem-sync-cache-key-v1.lock"))
            .ok()?;
        lock.lock().ok()?;
        let vault = poem_config::secure_storage::SecureStorage::new();
        let bytes = match vault.retrieve_named("sync-cache-v1").ok()? {
            Some(encoded) => STANDARD.decode(encoded).ok()?,
            None => {
                let mut bytes = [0u8; 32];
                SystemRandom::new().fill(&mut bytes).ok()?;
                vault
                    .store_named("sync-cache-v1", &STANDARD.encode(bytes))
                    .ok()?;
                bytes.to_vec()
            }
        };
        *guard = Some(bytes);
    }
    Some(aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::AES_256_GCM, guard.as_ref()?).ok()?,
    ))
}

pub fn scope(server: &str, username: &str) -> String {
    hash(&format!("{}\n{}", server.trim_end_matches('/'), username))
}
pub fn read(scope: &str, entry: &str) -> Option<Value> {
    let path = root()?.join(hash(scope)).join(hash(entry));
    if std::fs::metadata(&path).ok()?.len() > 32 * 1024 * 1024 {
        return None;
    }
    let mut bytes = std::fs::read(&path).ok()?;
    if bytes.len() < 28 {
        return None;
    }
    let nonce: [u8; 12] = bytes[..12].try_into().ok()?;
    let aad = format!("{scope}\n{entry}");
    let plain = key()?
        .open_in_place(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(aad.as_bytes()),
            &mut bytes[12..],
        )
        .ok()?;
    serde_json::from_slice(plain).ok()
}
pub fn write(scope: &str, entry: &str, value: &Value) -> Option<()> {
    let dir = root()?.join(hash(scope));
    let mut bytes = serde_json::to_vec(value).ok()?;
    if bytes.len() > 32 * 1024 * 1024 {
        return None;
    }
    let mut nonce = [0u8; 12];
    SystemRandom::new().fill(&mut nonce).ok()?;
    let aad = format!("{scope}\n{entry}");
    key()?
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(aad.as_bytes()),
            &mut bytes,
        )
        .ok()?;
    let mut sealed = nonce.to_vec();
    sealed.extend(bytes);
    std::fs::create_dir_all(&dir).ok()?;
    poem_session::atomic_write_bytes(dir.join(hash(entry)), &sealed).ok()
}
pub fn clear(scope: &str) {
    if let Some(root) = root() {
        let _ = std::fs::remove_dir_all(root.join(hash(scope)));
    }
}

pub fn object_reply(mut value: Value, known: Option<&str>) -> Value {
    let revision = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&value).unwrap_or_default())
    );
    if known == Some(revision.as_str()) {
        json!({"notModified":true,"revision":revision})
    } else {
        value["revision"] = json!(revision);
        value
    }
}

/// Hash each message so an edit/rollback invalidates only this conversation.
pub fn history_reply(messages: &Value, known: Option<&str>) -> Value {
    let bytes = serde_json::to_vec(messages).unwrap_or_default();
    let revision = format!("{:x}", Sha256::digest(bytes));
    if known == Some(revision.as_str()) {
        json!({"notModified":true,"revision":revision})
    } else {
        json!({"messages":messages,"revision":revision})
    }
}

/// Keyset pagination: a newly appended message never shifts an older-page boundary.
/// Fingerprints cover this page only; metadata and unrequested bodies stay local.
pub fn history_page(messages: Vec<Value>, params: &Value) -> Value {
    let limit = params["limit"].as_u64().unwrap_or(30).clamp(1, 50) as usize;
    let end = match params["before"].as_str() {
        Some(id) => match messages.iter().position(|m| m["id"].as_str() == Some(id)) {
            Some(i) => i,
            None => return json!({"cursorInvalid":true,"messages":[],"paginated":true}),
        },
        None => messages.len(),
    };
    let mut start = end.saturating_sub(limit);
    // Leave room for encryption/base64 and Socket.IO framing (server limit 3 MiB).
    while end > start + 1
        && serde_json::to_vec(&messages[start..end])
            .unwrap_or_default()
            .len()
            > 1_200_000
    {
        start += 1;
    }
    if serde_json::to_vec(&messages[start..end])
        .unwrap_or_default()
        .len()
        > 1_200_000
    {
        return json!({"error":"This message is too large for mobile sync; view it on the computer"});
    }
    let page = json!({"messages": &messages[start..end], "paginated":true,
        "hasMore":start > 0, "nextCursor":if start > 0 { messages[start]["id"].clone() } else { Value::Null },
        "startPosition":start});
    object_reply(page, params["known"].as_str())
}

pub fn sessions_page(mut sessions: Vec<Value>, params: &Value) -> Value {
    let limit = params["limit"].as_u64().unwrap_or(20).clamp(1, 50) as usize;
    let query = params["query"].as_str().unwrap_or("").to_lowercase();
    sessions.retain(|s| {
        (query.is_empty()
            || format!(
                "{} {}",
                s["title"].as_str().unwrap_or(""),
                s["working_directory"].as_str().unwrap_or("")
            )
            .to_lowercase()
            .contains(&query))
            && (params["active"].as_bool() != Some(true) || s["status"] == "running")
    });
    let sort = params["sort"].as_str().unwrap_or("recent");
    let key = |s: &Value| -> (String, String) {
        (
            s[if sort == "name" {
                "title"
            } else {
                "updated_at"
            }]
            .as_str()
            .unwrap_or("")
            .to_owned(),
            s["id"].as_str().unwrap_or("").to_owned(),
        )
    };
    sessions.sort_by_key(|s| key(s));
    let descending = sort != "oldest" && sort != "name";
    if descending {
        sessions.reverse();
    }
    let total = sessions.len();
    if let Some(cursor) = params["cursor"].as_str() {
        let Ok(boundary) = serde_json::from_str::<(String, String)>(cursor) else {
            return json!({"error":"Invalid list cursor"});
        };
        sessions.retain(|s| {
            if descending {
                key(s) < boundary
            } else {
                key(s) > boundary
            }
        });
    }
    let has_more = sessions.len() > limit;
    sessions.truncate(limit);
    let cursor = if has_more {
        sessions
            .last()
            .and_then(|s| serde_json::to_string(&key(s)).ok())
    } else {
        None
    };
    object_reply(
        json!({"sessions":sessions,"paginated":true,"hasMore":has_more,"nextCursor":cursor,"total":total}),
        params["known"].as_str(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn messages(n: usize) -> Vec<Value> {
        (0..n)
            .map(|i| json!({"id":format!("m{i}"),"content":"hello"}))
            .collect()
    }
    #[test]
    fn recent_page_is_bounded_and_older_cursor_survives_append() {
        let first = history_page(messages(80), &json!({}));
        assert_eq!(first["messages"].as_array().unwrap().len(), 30);
        assert_eq!(first["startPosition"], 50);
        let older = history_page(messages(85), &json!({"before":first["nextCursor"]}));
        assert_eq!(older["messages"][0]["id"], "m20");
        assert_eq!(older["messages"][29]["id"], "m49");
        assert_eq!(older["startPosition"], 20);
        let cached = history_page(
            messages(85),
            &json!({"before":first["nextCursor"],"known":older["revision"]}),
        );
        assert_eq!(cached["notModified"], true);
        assert!(cached.get("messages").is_none());
        assert_eq!(
            history_page(messages(10), &json!({"before":"m50"}))["cursorInvalid"],
            true
        );
    }
    #[test]
    fn list_pages_tie_break_search_and_do_not_skip_on_append() {
        let rows = |n| {
            (0..n).map(|i| json!({"id":format!("{i:03}"),"updated_at":"same","title":format!("Session {i}"),"status":"idle"})).collect()
        };
        let first = sessions_page(rows(45), &json!({}));
        assert_eq!(first["sessions"].as_array().unwrap().len(), 20);
        assert_eq!(first["sessions"][0]["id"], "044");
        let next = sessions_page(rows(47), &json!({"cursor":first["nextCursor"]}));
        assert_eq!(next["sessions"][0]["id"], "024");
        let last = sessions_page(rows(47), &json!({"cursor":next["nextCursor"]}));
        assert_eq!(last["hasMore"], false);
        let search = sessions_page(rows(45), &json!({"query":"Session 44"}));
        assert_eq!(search["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(search["sessions"][0]["id"], "044");
    }
    #[test]
    fn large_page_shrinks_without_truncating_message_content() {
        let data: Vec<_> = (0..30)
            .map(|i| json!({"id":format!("m{i}"),"content":"大".repeat(100_000)}))
            .collect();
        let page = history_page(data, &json!({"limit":50000}));
        let messages = page["messages"].as_array().unwrap();
        assert!(messages.len() < 30);
        assert_eq!(messages[0]["content"].as_str().unwrap().len(), 300_000);
        assert!(serde_json::to_vec(messages).unwrap().len() <= 1_200_000);
    }
    #[test]
    fn history_only_transfers_changed_conversation() {
        let first = history_reply(&json!([{ "id":"a", "text":"hello" }]), None);
        assert_eq!(
            history_reply(&first["messages"], first["revision"].as_str())["notModified"],
            true
        );
        assert!(
            history_reply(&json!([]), first["revision"].as_str())
                .get("messages")
                .is_some()
        );
        assert_ne!(scope("https://a", "alice"), scope("https://a", "bob"));
    }
}
