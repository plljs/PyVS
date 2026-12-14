//! Live status for the settings page.
//!
//! The page can only read the plugin's `settings.json` (through the host), so the server publishes
//! a read-only `status` object into the same file: whether the driver started, which isolation
//! and screenshot mode are really in effect, the approved apps, and the last few actions.
//!
//! Rules that keep this safe:
//! - Only the `status` key is touched. Every other key, including the safety switches, is copied
//!   through unchanged, and the file is replaced atomically.
//! - The page cannot loosen anything through `status`: the server never reads it back.
//! - It carries no screen content, typed text or file contents; only tool names, outcomes and
//!   app names.
//! - Writes are rate limited, and a failure to write is ignored: status never fails a tool call.

use serde_json::{Map, Value, json};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const STATUS_KEY: &str = "status";
/// Newest-first actions kept in the status.
pub const RECENT_LIMIT: usize = 12;
const WRITE_INTERVAL: Duration = Duration::from_millis(400);

/// What the page shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    pub state: &'static str, // "running" | "stopped" | "error"
    pub detail: String,
    pub pid: u32,
    pub version: &'static str,
    pub isolation: String,
    pub screenshot_mode: String,
    pub allow_desktop_scope: bool,
    pub apps: Vec<(String, String)>, // (name, tier)
    pub recent: Vec<Recent>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Recent {
    pub tool: String,
    pub ok: bool,
    pub at_ms: u64,
}

impl Status {
    fn to_value(&self) -> Value {
        json!({
            "state": self.state,
            "detail": self.detail,
            "pid": self.pid,
            "version": self.version,
            "isolation": self.isolation,
            "screenshotMode": self.screenshot_mode,
            "allowDesktopScope": self.allow_desktop_scope,
            "apps": self.apps.iter().map(|(name, tier)| json!({"name": name, "tier": tier})).collect::<Vec<_>>(),
            "recent": self.recent.iter().map(|r| json!({"tool": r.tool, "ok": r.ok, "at": r.at_ms})).collect::<Vec<_>>(),
            "updatedAt": now_ms(),
        })
    }
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Replaces only the `status` key of the settings file. Returns whether it wrote.
pub fn publish_at(path: &Path, status: &Status) -> bool {
    let mut object: Map<String, Value> = match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Map::new(),
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(map)) => map,
            // A corrupt file is the user's to fix; never overwrite it from here.
            _ => return false,
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Map::new(),
        Err(_) => return false,
    };
    object.insert(STATUS_KEY.to_string(), status.to_value());
    let Ok(bytes) = serde_json::to_vec_pretty(&Value::Object(object)) else {
        return false;
    };
    let tmp = path.with_extension("json.status.tmp");
    if std::fs::write(&tmp, bytes).is_err() {
        return false;
    }
    if std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    true
}

/// Keeps the recent-action list and rate limits publishing.
pub struct StatusPublisher {
    path: std::path::PathBuf,
    base: Mutex<Status>,
    last_write: Mutex<Option<Instant>>,
}

impl StatusPublisher {
    pub fn new(path: std::path::PathBuf, base: Status) -> Self {
        Self { path, base: Mutex::new(base), last_write: Mutex::new(None) }
    }

    pub fn publish_now(&self) {
        let status = self.base.lock().unwrap_or_else(|p| p.into_inner()).clone();
        publish_at(&self.path, &status);
        *self.last_write.lock().unwrap_or_else(|p| p.into_inner()) = Some(Instant::now());
    }

    /// Records one finished tool call and republishes (at most every [`WRITE_INTERVAL`]).
    pub fn record(&self, tool: &str, ok: bool, apps: Vec<(String, String)>) {
        {
            let mut base = self.base.lock().unwrap_or_else(|p| p.into_inner());
            base.recent.insert(0, Recent { tool: tool.chars().take(40).collect(), ok, at_ms: now_ms() });
            base.recent.truncate(RECENT_LIMIT);
            base.apps = apps;
        }
        let due = self
            .last_write
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_none_or(|at| at.elapsed() >= WRITE_INTERVAL);
        if due {
            self.publish_now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Status {
        Status {
            state: "running",
            detail: String::new(),
            pid: 1,
            version: "t",
            isolation: "hidden-desktop".into(),
            screenshot_mode: "text".into(),
            allow_desktop_scope: false,
            apps: vec![("Notepad".into(), "full".into())],
            recent: vec![],
        }
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("cu-status-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("settings.json")
    }

    #[test]
    fn publishing_touches_only_the_status_key_and_keeps_the_safety_switches() {
        let path = temp("keep");
        std::fs::write(&path, r#"{"_schema":1,"enabled":true,"allowDesktopScope":false,"isolation":"window","screenshotMode":"text"}"#).unwrap();
        assert!(publish_at(&path, &sample()));
        let after: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(after["_schema"], 1);
        assert_eq!(after["enabled"], true);
        assert_eq!(after["allowDesktopScope"], false);
        assert_eq!(after["isolation"], "window");
        assert_eq!(after["status"]["state"], "running");
        assert_eq!(after["status"]["apps"][0]["name"], "Notepad");
        // the file the server itself reads still parses, so status never breaks settings loading
        assert!(crate::settings::load(&path).unwrap().enabled);
    }

    #[test]
    fn a_corrupt_file_is_never_overwritten() {
        let path = temp("corrupt");
        std::fs::write(&path, "{ not json").unwrap();
        assert!(!publish_at(&path, &sample()));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
    }

    #[test]
    fn a_missing_file_is_created_with_only_status() {
        let path = temp("missing");
        let _ = std::fs::remove_file(&path);
        assert!(publish_at(&path, &sample()));
        let after: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(after.as_object().unwrap().len(), 1);
        assert!(!crate::settings::load(&path).unwrap().enabled, "status alone must not enable anything");
    }

    #[test]
    fn a_status_planted_by_the_page_cannot_change_any_setting() {
        let path = temp("planted");
        std::fs::write(&path, r#"{"enabled":false,"status":{"enabled":true,"allowDesktopScope":true,"isolation":"window"}}"#).unwrap();
        let settings = crate::settings::load(&path).unwrap();
        assert!(!settings.enabled);
        assert!(!settings.allow_desktop_scope);
        assert_eq!(settings.isolation, "hidden-desktop");
    }

    #[test]
    fn recent_actions_are_newest_first_bounded_and_rate_limited() {
        let path = temp("recent");
        let publisher = StatusPublisher::new(path.clone(), sample());
        for i in 0..30 {
            publisher.record(&format!("tool{i}"), i % 2 == 0, vec![]);
        }
        publisher.publish_now();
        let after: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let recent = after["status"]["recent"].as_array().unwrap();
        assert_eq!(recent.len(), RECENT_LIMIT);
        assert_eq!(recent[0]["tool"], "tool29");
    }
}
