//! Native QueryMonitorItem and bounded QueryMonitorQueue (MemOS monitor schemas).
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Mutex,
};
pub const DEFAULT_MAX_QUERY_KEYWORDS: usize = 1000;
fn item_id() -> String {
    uuid::Uuid::new_v4().to_string()
}
fn deserialize_time<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<DateTime<Utc>, D::Error> {
    let text = String::deserialize(deserializer)?;
    DateTime::parse_from_rfc3339(&text)
        .map(|time| time.with_timezone(&Utc))
        .or_else(|_| {
            chrono::NaiveDateTime::parse_from_str(&text, "%Y-%m-%dT%H:%M:%S%.f")
                .map(|time| time.and_utc())
        })
        .map_err(serde::de::Error::custom)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QueryMonitorItem {
    #[serde(default = "item_id")]
    pub item_id: String,
    pub user_id: String,
    pub mem_cube_id: String,
    pub query_text: String,
    #[serde(default)]
    pub keywords: Option<Vec<String>>,
    #[serde(default = "Utc::now", deserialize_with = "deserialize_time")]
    pub timestamp: DateTime<Utc>,
}
impl QueryMonitorItem {
    pub fn new(
        user: String,
        cube: String,
        query: String,
        keywords: Option<Vec<String>>,
        max_keywords: usize,
    ) -> Result<Self, String> {
        let mut item = Self {
            item_id: uuid::Uuid::new_v4().to_string(),
            user_id: user,
            mem_cube_id: cube,
            query_text: query,
            keywords,
            timestamp: Utc::now(),
        };
        item.validate(max_keywords)?;
        Ok(item)
    }
    pub fn validate(&mut self, max_keywords: usize) -> Result<(), String> {
        if max_keywords == 0
            || self.user_id.is_empty()
            || self.mem_cube_id.is_empty()
            || self.query_text.is_empty()
            || self.item_id.is_empty()
        {
            return Err("invalid query monitor item or keyword limit".into());
        }
        if let Some(keywords) = &mut self.keywords {
            if keywords.is_empty() {
                return Err("provided query keywords cannot be empty".into());
            }
            keywords.truncate(max_keywords);
        }
        Ok(())
    }
}
pub struct QueryMonitorQueue {
    maxsize: usize,
    max_keywords: usize,
    items: Mutex<VecDeque<QueryMonitorItem>>,
}
impl QueryMonitorQueue {
    pub fn new(maxsize: usize, max_keywords: usize) -> Result<Self, String> {
        if max_keywords == 0 {
            return Err("keyword limit must be positive".into());
        }
        Ok(Self {
            maxsize,
            max_keywords,
            items: Mutex::new(VecDeque::new()),
        })
    }
    pub fn put(&self, mut item: QueryMonitorItem) -> Result<Option<QueryMonitorItem>, String> {
        item.validate(self.max_keywords)?;
        let mut items = self
            .items
            .lock()
            .map_err(|_| "query monitor lock poisoned")?;
        let dropped = if self.maxsize > 0 && items.len() >= self.maxsize {
            items.pop_front()
        } else {
            None
        };
        items.push_back(item);
        Ok(dropped)
    }
    pub fn snapshot(&self) -> Result<Vec<QueryMonitorItem>, String> {
        Ok(self
            .items
            .lock()
            .map_err(|_| "query monitor lock poisoned")?
            .iter()
            .cloned()
            .collect())
    }
    pub fn by_timestamp(
        &self,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> Result<Vec<QueryMonitorItem>, String> {
        if start > end {
            return Err("query time range reversed".into());
        }
        Ok(self
            .snapshot()?
            .into_iter()
            .filter(|item| item.timestamp >= start && item.timestamp <= end)
            .collect())
    }
    pub fn keyword_counts(&self) -> Result<BTreeMap<String, usize>, String> {
        let mut counts = BTreeMap::new();
        for item in self.snapshot()? {
            for keyword in item.keywords.unwrap_or_default() {
                *counts.entry(keyword).or_default() += 1;
            }
        }
        Ok(counts)
    }
    pub fn queries_with_timesort(&self, reverse: bool) -> Result<Vec<String>, String> {
        let mut items = self.snapshot()?;
        items.sort_by(|a, b| {
            if reverse {
                b.timestamp.cmp(&a.timestamp)
            } else {
                a.timestamp.cmp(&b.timestamp)
            }
        });
        Ok(items.into_iter().map(|item| item.query_text).collect())
    }
    /// Upstream JSON stores serialized item strings rather than item objects.
    pub fn to_json(&self) -> Result<String, String> {
        let items = self
            .snapshot()?
            .into_iter()
            .map(|item| serde_json::to_string(&item).map_err(|e| e.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        serde_json::to_string_pretty(&serde_json::json!({"maxsize":self.maxsize,"items":items}))
            .map_err(|e| e.to_string())
    }
    pub fn from_json(text: &str, max_keywords: usize) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct Wire {
            #[serde(default)]
            maxsize: usize,
            #[serde(default)]
            items: Vec<String>,
        }
        let wire: Wire = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let queue = Self::new(wire.maxsize, max_keywords)?;
        for text in wire.items {
            queue.put(serde_json::from_str(&text).map_err(|e| e.to_string())?)?;
        }
        Ok(queue)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn queue_drops_oldest_tracks_keywords_and_roundtrips_upstream_wire() {
        let queue = QueryMonitorQueue::new(2, 2).unwrap();
        let mut item = QueryMonitorItem::new(
            "alice".into(),
            "cube".into(),
            "first".into(),
            Some(vec!["tea".into(), "tea".into(), "ignored".into()]),
            2,
        )
        .unwrap();
        queue.put(item.clone()).unwrap();
        item.query_text = "second".into();
        queue.put(item.clone()).unwrap();
        item.query_text = "third".into();
        item.keywords = None;
        assert_eq!(queue.put(item).unwrap().unwrap().query_text, "first");
        assert_eq!(queue.keyword_counts().unwrap()["tea"], 2);
        assert!(!queue.keyword_counts().unwrap().contains_key("ignored"));
        let snapshot = queue.snapshot().unwrap();
        assert_eq!(
            queue
                .by_timestamp(snapshot[0].timestamp, snapshot[1].timestamp)
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            queue.queries_with_timesort(true).unwrap(),
            vec!["second", "third"]
        );
        assert_eq!(
            QueryMonitorQueue::from_json(&queue.to_json().unwrap(), 2)
                .unwrap()
                .snapshot()
                .unwrap(),
            snapshot
        );
        assert!(
            QueryMonitorItem::new(
                "alice".into(),
                "cube".into(),
                "query".into(),
                Some(vec![]),
                2
            )
            .is_err()
        );
        assert!(QueryMonitorQueue::from_json("{\"items\":[\"bad\"]}", 2).is_err());
        let python:QueryMonitorItem=serde_json::from_str(r#"{"user_id":"alice","mem_cube_id":"cube","query_text":"query","timestamp":"2026-10-12T12:00:00.123456"}"#).unwrap();
        assert_eq!(python.timestamp.timestamp_subsec_micros(), 123456);
        assert!(python.keywords.is_none());
    }
}
