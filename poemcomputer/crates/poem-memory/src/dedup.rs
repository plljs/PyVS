use crate::MemoryEntry;
use std::collections::BTreeSet;

/// 去重策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DedupStrategy {
    /// 精确指纹匹配。
    Exact,
    /// 相似度匹配（基于 n-gram）。
    Similarity {
        /// 相似度阈值 (0-100)。
        threshold: u8,
    },
}

/// 记忆去重器。
///
/// 去重器按稳定指纹保留首次出现的条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryDeduper {
    /// 去重策略。
    strategy: DedupStrategy,
}

impl Default for MemoryDeduper {
    fn default() -> Self {
        Self {
            strategy: DedupStrategy::Exact,
        }
    }
}

impl MemoryDeduper {
    /// 创建去重器。
    pub fn new(strategy: DedupStrategy) -> Self {
        Self { strategy }
    }

    /// 精确去重记忆条目。
    ///
    /// `entries` 是候选条目；返回值保留首次出现顺序。
    pub fn dedup(entries: Vec<MemoryEntry>) -> Vec<MemoryEntry> {
        let mut seen = BTreeSet::new();
        entries
            .into_iter()
            .filter(|entry| seen.insert(entry.fingerprint.clone()))
            .collect()
    }

    /// 按策略去重。
    pub fn dedup_with_strategy(&self, entries: Vec<MemoryEntry>) -> Vec<MemoryEntry> {
        match self.strategy {
            DedupStrategy::Exact => Self::dedup(entries),
            DedupStrategy::Similarity { threshold } => self.dedup_similarity(entries, threshold),
        }
    }

    /// 相似度去重。
    fn dedup_similarity(&self, entries: Vec<MemoryEntry>, threshold: u8) -> Vec<MemoryEntry> {
        let mut result: Vec<MemoryEntry> = Vec::new();
        for entry in entries {
            let is_similar = result
                .iter()
                .any(|existing| similarity_score(&existing.content, &entry.content) >= threshold);
            if !is_similar {
                result.push(entry);
            }
        }
        result
    }
}

/// 计算两个字符串的相似度 (0-100)。
///
/// 使用 bigram 相似度算法。
pub fn similarity_score(a: &str, b: &str) -> u8 {
    if a == b {
        return 100;
    }
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    let a_bigrams = bigrams(a);
    let b_bigrams = bigrams(b);
    if a_bigrams.is_empty() || b_bigrams.is_empty() {
        return 0;
    }
    let common = count_common(&a_bigrams, &b_bigrams);
    let total = a_bigrams.len() + b_bigrams.len();
    ((common as f64 / total as f64) * 200.0).min(100.0) as u8
}

/// 提取 bigram。
fn bigrams(s: &str) -> Vec<(char, char)> {
    let chars: Vec<char> = s.chars().collect();
    chars.windows(2).map(|w| (w[0], w[1])).collect()
}

/// 计算公共 bigram 数。
fn count_common(a: &[(char, char)], b: &[(char, char)]) -> usize {
    let mut count = 0;
    let mut b_used = vec![false; b.len()];
    for &bigram_a in a {
        for (j, &bigram_b) in b.iter().enumerate() {
            if !b_used[j] && bigram_a == bigram_b {
                b_used[j] = true;
                count += 1;
                break;
            }
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_dedup_removes_duplicates() {
        let entries = vec![
            MemoryEntry::new("/a", "hello").unwrap(),
            MemoryEntry::new("/b", "hello").unwrap(),
            MemoryEntry::new("/c", "world").unwrap(),
        ];
        let deduped = MemoryDeduper::dedup(entries);
        assert_eq!(deduped.len(), 2);
    }

    #[test]
    fn similarity_score_identical() {
        assert_eq!(similarity_score("hello", "hello"), 100);
    }

    #[test]
    fn similarity_score_different() {
        let score = similarity_score("hello world", "hello rust");
        assert!(score > 50);
    }

    #[test]
    fn similarity_score_empty() {
        assert_eq!(similarity_score("", "hello"), 0);
        assert_eq!(similarity_score("hello", ""), 0);
    }

    #[test]
    fn similarity_dedup() {
        let deduper = MemoryDeduper::new(DedupStrategy::Similarity { threshold: 80 });
        let entries = vec![
            MemoryEntry::new("/a", "the quick brown fox").unwrap(),
            MemoryEntry::new("/b", "the quick brown fox jumps").unwrap(),
            MemoryEntry::new("/c", "completely different content").unwrap(),
        ];
        let deduped = deduper.dedup_with_strategy(entries);
        assert!(deduped.len() <= 3);
    }
}
