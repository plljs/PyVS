//! 语义缓存层——利用近乎精确的内容相似度对提示词去重。
//!
//! **设计动机**
//!
//! 当相同或几乎相同的提示词（系统提示词 + 工具描述）在多个轮次或会话中
//! 再次发出时，提示词相似度缓存可以降低令牌成本。与现有的
//! `ContentDigest`（精确 SHA-1 匹配）不同，当新提示词在词法上与
//! 已缓存提示词*相近*时，此层会返回缓存响应。
//!
//! **实现方式**
//!
//! 无需外部嵌入模型。相似度通过规范化提示文本上的字符二元组
//! Jaccard 重叠度计算。该方法开销低、结果确定，并能捕获精确哈希
//! 遗漏的近似提示词（章节重新排序、空白变化、轻微措辞差异）。
//!
//! **权衡**
//!
//! - 二元组 Jaccard 并不是真正的语义嵌入（不存在向量空间）。若要使用
//!   基于嵌入的缓存，请通过外部嵌入 API 实现
//!   `SemanticSimilarityProvider`，并将其传给
//!   `SemanticCache::with_provider()`。
//! - 二元组的开销与提示词长度呈线性关系；大型提示词（超过 10 万字符）
//!   应提高阈值或回退到仅精确匹配模式。

use crate::CacheResult;
use crate::digest::ContentDigest;
use crate::layered::LayeredCache;
use crate::primitives::{CacheConfig, CacheKey, CacheStats};
use parking_lot::RwLock;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

// ── 相似度 ─────────────────────────────────────────────────────────────────

/// 两个字符串之间的字符二元组 Jaccard 相似度。
///
/// 0.0 = 无重叠，1.0 = 文本完全相同。
fn bigram_similarity(a: &str, b: &str) -> f32 {
    let a_set = bigram_set(a);
    let b_set = bigram_set(b);

    let intersection = a_set.intersection(&b_set).count();
    let union = a_set.len() + b_set.len() - intersection;
    if union == 0 {
        0.0
    } else {
        intersection as f32 / union as f32
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum CharacterGram {
    Single(char),
    Pair(char, char),
}

/// 从规范化文本构建相互重叠的 Unicode 字符二元组。
///
/// 转换为小写并折叠空白，可防止无关紧要的格式差异导致缓存失效。
/// 对单字符提示词使用单元组，以保留有用的相似度语义。
fn bigram_set(text: &str) -> HashSet<CharacterGram> {
    let mut normalised = Vec::new();
    let mut previous_was_whitespace = true;

    for character in text.chars().flat_map(char::to_lowercase) {
        if character.is_whitespace() {
            if !previous_was_whitespace {
                normalised.push(' ');
                previous_was_whitespace = true;
            }
        } else {
            normalised.push(character);
            previous_was_whitespace = false;
        }
    }
    if normalised.last() == Some(&' ') {
        normalised.pop();
    }

    let mut set = HashSet::new();
    if let [character] = normalised.as_slice() {
        set.insert(CharacterGram::Single(*character));
        return set;
    }
    for pair in normalised.windows(2) {
        set.insert(CharacterGram::Pair(pair[0], pair[1]));
    }
    set
}

// ── 提供方特征 ─────────────────────────────────────────────────────────────

/// `SemanticCache` 的可插拔相似度提供方。
///
/// 默认的 `BigramSimilarity` 内置于此 crate。能够访问嵌入模型的生产部署
/// 可以提供调用外部 API 的自定义实现。
pub trait SemanticSimilarityProvider: Send + Sync + std::fmt::Debug {
    /// 计算 `key_str` 与 `other_str` 在 [0.0, 1.0] 范围内的相似度。
    fn similarity(&self, key_str: &str, other_str: &str) -> f32;
}

/// 内置的字符二元组 Jaccard 相似度提供方。
#[derive(Debug, Default)]
pub struct BigramSimilarity;

impl SemanticSimilarityProvider for BigramSimilarity {
    fn similarity(&self, key_str: &str, other_str: &str) -> f32 {
        bigram_similarity(key_str, other_str)
    }
}

// ── 语义缓存 ───────────────────────────────────────────────────────────────

/// 包装 `LayeredCache` 的语义缓存层。
///
/// 调用 `get` 时，若未精确命中键，缓存会回退到模糊查找：将传入的键字符串
/// 与所有缓存键比较，并在相似度 >= `threshold` 时返回最佳匹配条目。
///
/// 调用 `set` 时，会随条目一同存储键的内容摘要，以供诊断。
pub struct SemanticCache {
    inner: Arc<LayeredCache>,
    provider: Arc<dyn SemanticSimilarityProvider>,
    threshold: f32,
    /// 从 key_str 到条目摘要的缓存，用于模糊查找。
    index: RwLock<SimilarityIndex>,
    index_capacity: usize,
}

#[derive(Debug, Default)]
struct SimilarityIndex {
    entries: HashMap<String, ContentDigest>,
    insertion_order: VecDeque<String>,
}

impl SimilarityIndex {
    fn insert(&mut self, key: String, digest: ContentDigest, capacity: usize) {
        if self.entries.contains_key(&key) {
            self.insertion_order.retain(|candidate| candidate != &key);
        }
        self.entries.insert(key.clone(), digest);
        self.insertion_order.push_back(key);
        while self.entries.len() > capacity {
            if let Some(oldest) = self.insertion_order.pop_front() {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
    }

    fn remove(&mut self, key: &str) {
        self.entries.remove(key);
        self.insertion_order.retain(|candidate| candidate != key);
    }

    fn touch(&mut self, key: &str) {
        if self.entries.contains_key(key) {
            self.insertion_order.retain(|candidate| candidate != key);
            self.insertion_order.push_back(key.to_string());
        }
    }
}

const DEFAULT_SIMILARITY_INDEX_CAPACITY: usize = 4096;

impl std::fmt::Debug for SemanticCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SemanticCache")
            .field("threshold", &self.threshold)
            .field("index_size", &self.index.read().entries.len())
            .field("index_capacity", &self.index_capacity)
            .finish()
    }
}

impl SemanticCache {
    /// 使用默认的 BigramSimilarity 提供方创建语义缓存。
    pub fn new(cache: LayeredCache, threshold: f32) -> Self {
        Self {
            inner: Arc::new(cache),
            provider: Arc::new(BigramSimilarity),
            threshold: threshold.clamp(0.0, 1.0),
            index: RwLock::new(SimilarityIndex::default()),
            index_capacity: DEFAULT_SIMILARITY_INDEX_CAPACITY,
        }
    }

    /// 使用自定义相似度提供方创建缓存。
    pub fn with_provider<P: SemanticSimilarityProvider + 'static>(
        cache: LayeredCache,
        provider: P,
        threshold: f32,
    ) -> Self {
        Self {
            inner: Arc::new(cache),
            provider: Arc::new(provider),
            threshold: threshold.clamp(0.0, 1.0),
            index: RwLock::new(SimilarityIndex::default()),
            index_capacity: DEFAULT_SIMILARITY_INDEX_CAPACITY,
        }
    }

    /// 独立于后备缓存限制辅助相似度索引的容量。
    pub fn with_index_capacity(mut self, capacity: usize) -> Self {
        self.index_capacity = capacity.max(1);
        self
    }

    /// 使用给定配置创建仅内存语义缓存。
    pub fn memory(config: CacheConfig, threshold: f32) -> Self {
        Self::new(LayeredCache::memory_only(config), threshold)
    }

    /// 语义查找。
    ///
    /// 返回 `(value, is_exact_match)`。`is_exact_match == true` 表示通过精确摘要
    /// 匹配找到该键；`false` 表示返回的是模糊匹配。
    pub async fn get(&self, key: &CacheKey) -> CacheResult<(Option<Vec<u8>>, bool)> {
        // L1：精确查找
        if let Some(value) = self.inner.get(key).await? {
            self.index.write().touch(key.as_str());
            return Ok((Some(value), true));
        }

        // L2：在索引中进行模糊查找
        self.fuzzy_lookup(key).await
    }

    /// 精确查找，绝不为仅仅相似的键复用响应。
    pub async fn get_exact(&self, key: &CacheKey) -> CacheResult<Option<Vec<u8>>> {
        let value = self.inner.get(key).await?;
        if value.is_some() {
            self.index.write().touch(key.as_str());
        }
        Ok(value)
    }

    /// 在 `key` 下存储值。
    ///
    /// 同时记录内容摘要，用于诊断和模糊索引。
    pub async fn set(&self, key: &CacheKey, value: Vec<u8>) -> CacheResult<()> {
        // 在移动值之前计算摘要
        let digest = ContentDigest::from_bytes(&value);
        self.inner.set(key, value).await?;

        // 更新用于诊断的模糊索引
        self.index
            .write()
            .insert(key.as_str().to_string(), digest, self.index_capacity);
        Ok(())
    }

    /// 移除条目。
    pub async fn remove(&self, key: &CacheKey) -> CacheResult<()> {
        self.inner.remove(key).await?;
        self.index.write().remove(key.as_str());
        Ok(())
    }

    /// 获取缓存统计信息。
    pub async fn stats(&self) -> CacheStats {
        self.inner.l1_stats().await
    }

    /// 获取当前相似度阈值。
    pub fn threshold(&self) -> f32 {
        self.threshold
    }

    /// 在运行时设置相似度阈值。
    pub fn set_threshold(&mut self, threshold: f32) {
        self.threshold = threshold.clamp(0.0, 1.0);
    }

    /// 已索引的条目数（用于诊断）。
    pub fn index_size(&self) -> usize {
        self.index.read().entries.len()
    }

    /// 清空模糊索引。
    pub fn clear_index(&self) {
        *self.index.write() = SimilarityIndex::default();
    }

    /// 模糊查找：将键字符串与所有缓存键比较，并在相似度 >= 阈值时
    /// 返回最佳匹配。
    async fn fuzzy_lookup(&self, key: &CacheKey) -> CacheResult<(Option<Vec<u8>>, bool)> {
        let key_str = key.as_str();
        let index = self.index.read();
        let mut candidates = Vec::new();
        for idx_key in index.entries.keys() {
            let score = self.provider.similarity(key_str, idx_key);
            if score >= self.threshold {
                candidates.push((score, idx_key.clone()));
            }
        }
        drop(index);

        candidates.sort_by(|left, right| {
            right
                .0
                .partial_cmp(&left.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| left.1.cmp(&right.1))
        });
        for (score, candidate_key) in candidates {
            let matched = CacheKey::new(candidate_key.clone());
            let value = self.inner.get(&matched).await?;
            if let Some(value) = value {
                self.index.write().touch(&candidate_key);
                tracing::debug!(
                    fuzzy_key = %key_str,
                    matched_key = %candidate_key,
                    similarity = %score,
                    "semantic cache fuzzy match"
                );
                return Ok((Some(value), false));
            }
            self.index.write().remove(&candidate_key);
        }

        Ok((None, false))
    }
}

// ── 测试 ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_strings_score_one() {
        assert!((bigram_similarity("hello world", "hello world") - 1.0).abs() < 1e-6);
    }

    #[test]
    fn identical_strings_score_one() {
        assert!((bigram_similarity("hello", "hello") - 1.0).abs() < 1e-6);
    }

    #[test]
    fn completely_different_score_zero() {
        let score = bigram_similarity("abcxyz", "123!@#");
        assert!(score == 0.0);
    }

    #[test]
    fn near_identical_score_high() {
        let a = "hello world";
        let b = "hello world!";
        let score = bigram_similarity(a, b);
        // 相同内容外加标点——分数应大于 0.5
        assert!(score > 0.5);
    }

    #[test]
    fn empty_strings_score_zero() {
        let score = bigram_similarity("", "");
        assert_eq!(score, 0.0);
    }

    #[test]
    fn unicode_bigrams_overlap_without_splitting_utf8() {
        assert!((bigram_similarity("你好世界", "你好世间") - 0.5).abs() < 1e-6);
    }

    #[test]
    fn case_and_whitespace_are_canonicalised() {
        assert_eq!(bigram_similarity("  Hello\n world  ", "hello world"), 1.0);
    }

    #[test]
    fn equal_single_characters_score_one() {
        assert_eq!(bigram_similarity("你", "你"), 1.0);
        assert_eq!(bigram_similarity("你", "好"), 0.0);
    }

    #[tokio::test]
    async fn semantic_cache_exact_hit() {
        let cache = SemanticCache::memory(
            CacheConfig {
                max_entries: 64,
                ..Default::default()
            },
            0.8,
        );
        cache
            .set(&CacheKey::new("hello"), b"world".to_vec())
            .await
            .unwrap();

        let (value, exact) = cache.get(&CacheKey::new("hello")).await.unwrap();
        assert_eq!(value, Some(b"world".to_vec()));
        assert!(exact);
    }

    #[tokio::test]
    async fn semantic_cache_fuzzy_hit() {
        let cache = SemanticCache::memory(
            CacheConfig {
                max_entries: 64,
                ..Default::default()
            },
            0.6,
        );
        cache
            .set(
                &CacheKey::new("read file hello world"),
                b"cached-response".to_vec(),
            )
            .await
            .unwrap();

        // 键字符串不同，但内容非常相似
        let (value, exact) = cache
            .get(&CacheKey::new("read file hello worlds"))
            .await
            .unwrap();
        assert_eq!(value, Some(b"cached-response".to_vec()));
        assert!(!exact);
    }

    #[tokio::test]
    async fn semantic_cache_miss_when_too_different() {
        let cache = SemanticCache::memory(
            CacheConfig {
                max_entries: 64,
                ..Default::default()
            },
            0.8,
        );
        cache
            .set(&CacheKey::new("short"), b"v".to_vec())
            .await
            .unwrap();

        let (value, _) = cache
            .get(&CacheKey::new("this is completely different"))
            .await
            .unwrap();
        assert!(value.is_none());
    }

    #[tokio::test]
    async fn semantic_cache_remove() {
        let cache = SemanticCache::memory(
            CacheConfig {
                max_entries: 64,
                ..Default::default()
            },
            0.6,
        );
        cache
            .set(&CacheKey::new("key"), b"val".to_vec())
            .await
            .unwrap();
        cache.remove(&CacheKey::new("key")).await.unwrap();

        let (value, _) = cache.get(&CacheKey::new("key")).await.unwrap();
        assert!(value.is_none());
        assert_eq!(cache.index_size(), 0);
    }

    #[tokio::test]
    async fn fuzzy_lookup_skips_stale_best_candidate_and_uses_next_valid_match() {
        let cache = SemanticCache::memory(
            CacheConfig {
                max_entries: 1,
                ..Default::default()
            },
            0.5,
        )
        .with_index_capacity(4);
        cache
            .set(&CacheKey::new("hello world one"), b"evicted".to_vec())
            .await
            .unwrap();
        cache
            .set(&CacheKey::new("hello world two"), b"retained".to_vec())
            .await
            .unwrap();

        let (value, exact) = cache.get(&CacheKey::new("hello world one!")).await.unwrap();

        assert_eq!(value, Some(b"retained".to_vec()));
        assert!(!exact);
        assert_eq!(cache.index_size(), 1);
    }

    #[tokio::test]
    async fn similarity_index_eviction_tracks_recent_exact_access() {
        let cache = SemanticCache::memory(
            CacheConfig {
                max_entries: 3,
                ..Default::default()
            },
            0.5,
        )
        .with_index_capacity(2);
        cache
            .set(&CacheKey::new("entry-a"), b"a".to_vec())
            .await
            .unwrap();
        cache
            .set(&CacheKey::new("entry-b"), b"b".to_vec())
            .await
            .unwrap();
        cache.get_exact(&CacheKey::new("entry-a")).await.unwrap();
        cache
            .set(&CacheKey::new("entry-c"), b"c".to_vec())
            .await
            .unwrap();

        let index = cache.index.read();
        assert!(index.entries.contains_key("entry-a"));
        assert!(index.entries.contains_key("entry-c"));
        assert!(!index.entries.contains_key("entry-b"));
    }

    #[tokio::test]
    async fn threshold_clamped() {
        let mut cache = SemanticCache::memory(
            CacheConfig {
                max_entries: 64,
                ..Default::default()
            },
            2.0,
        );
        assert!(cache.threshold() <= 1.0);
        cache.set_threshold(-1.0);
        assert!(cache.threshold() >= 0.0);
    }
}
