//! Native memory monitor scoring and retention from MemOS monitor_schemas.
use crate::memos::TextualMemoryItem;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
pub const DEFAULT_WEIGHTS: [f64; 3] = [0.9, 0.05, 0.05];
pub fn mapping_key(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric() || *c == '_' || c.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("_")
        .to_lowercase()
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryMonitorItem {
    pub item_id: String,
    pub memory_text: String,
    pub tree_memory_item: Option<TextualMemoryItem>,
    pub tree_memory_item_mapping_key: String,
    pub keywords_score: f64,
    pub sorting_score: f64,
    pub importance_score: f64,
    pub recording_count: u64,
}
impl MemoryMonitorItem {
    pub fn validate(&self) -> Result<(), String> {
        if self.item_id.is_empty()
            || self.memory_text.is_empty()
            || self.recording_count == 0
            || [
                self.keywords_score,
                self.sorting_score,
                self.importance_score,
            ]
            .iter()
            .any(|score| !score.is_finite() || *score < -1.0)
        {
            return Err("invalid memory monitor item".into());
        }
        Ok(())
    }
    pub fn importance(&mut self, weights: [f64; 3]) -> Result<f64, String> {
        self.validate()?;
        if weights.iter().any(|w| !w.is_finite() || *w < 0.0)
            || (weights.iter().sum::<f64>() - 1.0).abs() > 1e-6
        {
            return Err("monitor weights must be finite, nonnegative and sum to one".into());
        }
        let sorting = if self.sorting_score == -1.0 {
            0.0
        } else {
            self.sorting_score
        };
        let keywords = if self.keywords_score == -1.0 {
            0.0
        } else {
            self.keywords_score
        };
        // Preserve upstream's weighted-and-capped terms, including its second weighting.
        self.importance_score = sorting * weights[0]
            + (keywords * weights[1]).min(5.0) * weights[1]
            + (self.recording_count as f64 * weights[2]).min(2.0) * weights[2];
        Ok(self.importance_score)
    }
}
pub fn transform(
    memories: &[TextualMemoryItem],
    keywords: &BTreeMap<String, usize>,
) -> Result<Vec<MemoryMonitorItem>, String> {
    memories
        .iter()
        .enumerate()
        .map(|(index, memory)| {
            let mut score = 0.0;
            for (keyword, count) in keywords {
                // Python str.count('') counts boundaries; retain that edge behavior.
                let occurrences = if keyword.is_empty() {
                    memory.memory.chars().count() + 1
                } else {
                    memory.memory.matches(keyword).count()
                };
                score += occurrences as f64 * *count as f64;
            }
            let item = MemoryMonitorItem {
                item_id: uuid::Uuid::new_v4().to_string(),
                memory_text: memory.memory.clone(),
                tree_memory_item: Some(memory.clone()),
                tree_memory_item_mapping_key: mapping_key(&memory.memory),
                keywords_score: score,
                sorting_score: (memories.len() - index) as f64,
                importance_score: -1.0,
                recording_count: 1,
            };
            item.validate()?;
            Ok(item)
        })
        .collect()
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryMonitorManager {
    pub user_id: String,
    pub mem_cube_id: String,
    pub memories: Vec<MemoryMonitorItem>,
    pub max_capacity: Option<usize>,
}
impl MemoryMonitorManager {
    pub fn sorted(&mut self, reverse: bool) -> Result<Vec<MemoryMonitorItem>, String> {
        for item in &mut self.memories {
            item.importance(DEFAULT_WEIGHTS)?;
        }
        let mut items = self.memories.clone();
        items.sort_by(|a, b| {
            if reverse {
                b.importance_score.total_cmp(&a.importance_score)
            } else {
                a.importance_score.total_cmp(&b.importance_score)
            }
        });
        Ok(items)
    }
    pub fn update(
        &mut self,
        incoming: &[MemoryMonitorItem],
        retention: usize,
    ) -> Result<(), String> {
        if self.user_id.is_empty() || self.mem_cube_id.is_empty() || self.max_capacity == Some(0) {
            return Err("invalid memory monitor manager scope or capacity".into());
        }
        // Stage the full update so invalid input/overflow does not partially mutate state.
        let mut next = self.clone();
        for item in &next.memories {
            item.validate()?;
        }
        let mut fresh = HashSet::new();
        for item in incoming {
            item.validate()?;
            fresh.insert(item.tree_memory_item_mapping_key.clone());
            if let Some(old) = next
                .memories
                .iter_mut()
                .find(|old| old.tree_memory_item_mapping_key == item.tree_memory_item_mapping_key)
            {
                old.recording_count = old
                    .recording_count
                    .checked_add(1)
                    .ok_or("monitor recording count overflow")?;
                old.keywords_score = item.keywords_score;
                old.sorting_score = item.sorting_score;
                old.memory_text = item.memory_text.clone();
                old.tree_memory_item = item.tree_memory_item.clone();
            } else {
                next.memories.push(item.clone());
            }
        }
        let old = next
            .sorted(true)?
            .into_iter()
            .filter(|item| !fresh.contains(&item.tree_memory_item_mapping_key))
            .take(retention)
            .map(|item| item.tree_memory_item_mapping_key)
            .collect::<HashSet<_>>();
        next.memories.retain(|item| {
            fresh.contains(&item.tree_memory_item_mapping_key)
                || old.contains(&item.tree_memory_item_mapping_key)
        });
        for item in &mut next.memories {
            if !fresh.contains(&item.tree_memory_item_mapping_key) {
                item.sorting_score = 0.0;
                item.keywords_score = 0.0;
                item.recording_count = 1;
            }
        }
        if let Some(capacity) = next.max_capacity {
            next.memories = next.sorted(true)?;
            next.memories.truncate(capacity);
        }
        *self = next;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn monitor_scoring_retention_and_duplicate_updates_follow_upstream() {
        let memories = vec![
            TextualMemoryItem::new("Tea tea!"),
            TextualMemoryItem::new("Coffee"),
        ];
        let items = transform(&memories, &BTreeMap::from([("tea".into(), 2)])).unwrap();
        assert_eq!(items[0].keywords_score, 2.0);
        assert_eq!(items[0].tree_memory_item_mapping_key, "tea_tea");
        let mut manager = MemoryMonitorManager {
            user_id: "alice".into(),
            mem_cube_id: "cube".into(),
            memories: items.clone(),
            max_capacity: Some(2),
        };
        let mut fresh = items[1].clone();
        fresh.sorting_score = 3.0;
        manager.update(&[fresh.clone(), fresh], 1).unwrap();
        let sorted = manager.sorted(true).unwrap();
        assert_eq!(sorted[0].recording_count, 3);
        assert_eq!(sorted[1].sorting_score, 0.0);
        assert_eq!(sorted[1].recording_count, 1);
        let mut item = items[0].clone();
        assert!((item.importance(DEFAULT_WEIGHTS).unwrap() - 1.8075).abs() < 1e-9);
        let before = serde_json::to_value(&manager).unwrap();
        let mut bad = items[0].clone();
        bad.sorting_score = f64::NAN;
        assert!(manager.update(&[bad], 0).is_err());
        assert_eq!(serde_json::to_value(&manager).unwrap(), before);
    }
}
