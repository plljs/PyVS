//! Native ActivationMemoryManager orchestration; cache execution is backend-owned.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivationCacheItem {
    pub composed_text_memory: String,
    pub text_memories: Vec<String>,
    pub timestamp: DateTime<Utc>,
    pub cache: Value,
}
pub trait ActivationBackend {
    fn latest(&self, user: &str, cube: &str) -> Result<Option<ActivationCacheItem>, String>;
    /// Produce a real backend cache; text-only placeholders must not claim KV execution.
    fn extract(&self, user: &str, cube: &str, composed: &str) -> Result<Value, String>;
    /// Atomically persist replacement and event; preserve old cache on any failure.
    fn replace_and_dump(
        &self,
        user: &str,
        cube: &str,
        expected: Option<&ActivationCacheItem>,
        new: &ActivationCacheItem,
        label: &str,
    ) -> Result<(), String>;
}
#[derive(Debug, PartialEq)]
pub enum ActivationUpdate {
    Empty,
    Unchanged,
    Updated,
    NotDue,
}
pub fn compose(texts: &[String]) -> String {
    let body = texts
        .iter()
        .enumerate()
        .filter(|(_, text)| !text.trim().is_empty())
        .map(|(index, text)| format!("{}. {}\n", index + 1, text.trim()))
        .collect::<String>();
    format!("The retrieved memories are listed as follows:\n\n {body}")
}
pub fn update(
    backend: &dyn ActivationBackend,
    user: &str,
    cube: &str,
    texts: &[String],
    label: &str,
    now: DateTime<Utc>,
) -> Result<ActivationUpdate, String> {
    if user.is_empty() || cube.is_empty() {
        return Err("activation requires authenticated user and cube".into());
    }
    if texts.iter().all(|text| text.trim().is_empty()) {
        return Ok(ActivationUpdate::Empty);
    }
    let composed = compose(texts);
    let previous = backend.latest(user, cube)?;
    if previous
        .as_ref()
        .is_some_and(|old| old.composed_text_memory == composed)
    {
        return Ok(ActivationUpdate::Unchanged);
    }
    // Upstream deletes the old cache before extraction; stage extraction first.
    let cache = backend.extract(user, cube, &composed)?;
    let item = ActivationCacheItem {
        composed_text_memory: composed,
        text_memories: texts.to_vec(),
        timestamp: now,
        cache,
    };
    backend.replace_and_dump(user, cube, previous.as_ref(), &item, label)?;
    Ok(ActivationUpdate::Updated)
}
pub fn update_periodically(
    backend: &dyn ActivationBackend,
    user: &str,
    cube: &str,
    texts: &[String],
    label: &str,
    last: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    interval: f64,
) -> Result<(ActivationUpdate, Option<DateTime<Utc>>), String> {
    if user.is_empty() || cube.is_empty() {
        return Err("activation requires authenticated user and cube".into());
    }
    if !interval.is_finite() || interval < 0.0 {
        return Err("invalid activation interval".into());
    }
    if let Some(last) = last {
        if !crate::memos_monitor_model::timed_trigger(last, now, interval)? {
            return Ok((ActivationUpdate::NotDue, Some(last)));
        }
    }
    let result = update(backend, user, cube, texts, label, now)?;
    let consumed = if result == ActivationUpdate::Empty {
        last
    } else {
        Some(now)
    };
    Ok((result, consumed))
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    struct Backend {
        item: Mutex<Option<ActivationCacheItem>>,
        fail: bool,
        extractions: Mutex<usize>,
    }
    impl ActivationBackend for Backend {
        fn latest(&self, _: &str, _: &str) -> Result<Option<ActivationCacheItem>, String> {
            Ok(self.item.lock().unwrap().clone())
        }
        fn extract(&self, _: &str, _: &str, text: &str) -> Result<Value, String> {
            *self.extractions.lock().unwrap() += 1;
            if self.fail {
                return Err("cache extraction failed".into());
            }
            Ok(serde_json::json!({"test_cache":text}))
        }
        fn replace_and_dump(
            &self,
            _: &str,
            _: &str,
            _: Option<&ActivationCacheItem>,
            new: &ActivationCacheItem,
            _: &str,
        ) -> Result<(), String> {
            *self.item.lock().unwrap() = Some(new.clone());
            Ok(())
        }
    }
    #[test]
    fn activation_stages_cache_preserves_failure_and_respects_timer() {
        let mut backend = Backend {
            item: Mutex::new(None),
            fail: false,
            extractions: Mutex::new(0),
        };
        let now = DateTime::from_timestamp(100, 0).unwrap();
        let texts = vec!["tea".into(), " ".into(), "coffee".into()];
        assert_eq!(
            compose(&texts),
            "The retrieved memories are listed as follows:\n\n 1. tea\n3. coffee\n"
        );
        assert_eq!(
            update(&backend, "alice", "cube", &texts, "query", now).unwrap(),
            ActivationUpdate::Updated
        );
        assert_eq!(
            update(&backend, "alice", "cube", &texts, "query", now).unwrap(),
            ActivationUpdate::Unchanged
        );
        assert_eq!(*backend.extractions.lock().unwrap(), 1);
        backend.fail = true;
        assert!(update(&backend, "alice", "cube", &["changed".into()], "query", now).is_err());
        assert_eq!(
            backend.item.lock().unwrap().as_ref().unwrap().text_memories,
            texts
        );
        assert_eq!(
            update_periodically(
                &backend,
                "alice",
                "cube",
                &texts,
                "query",
                Some(now),
                now,
                10.0
            )
            .unwrap()
            .0,
            ActivationUpdate::NotDue
        );
        assert_eq!(
            update_periodically(
                &backend,
                "alice",
                "cube",
                &[],
                "query",
                Some(now),
                now + chrono::Duration::seconds(10),
                10.0
            )
            .unwrap()
            .1,
            Some(now)
        );
        assert_eq!(
            update(
                &backend,
                "alice",
                "cube",
                &[" ".into(), "\n\t".into()],
                "query",
                now
            )
            .unwrap(),
            ActivationUpdate::Empty
        );
        assert_eq!(
            *backend.extractions.lock().unwrap(),
            2,
            "blank input must not invoke failing extractor"
        );
        assert!(
            update_periodically(&backend, "", "cube", &texts, "query", Some(now), now, 10.0)
                .is_err()
        );
    }
}
