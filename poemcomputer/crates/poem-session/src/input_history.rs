//! PoemAI 会话管理模块。
//!
//! 提供会话存储、状态持久化和会话生命周期管理。
//!
//! 文件名称：input_history.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 用户输入历史。
//!
//! 管理用户输入历史记录，支持上下翻页浏览。
//! 对应终端 AI 产品中的输入历史导航功能（上/下箭头键）。

/// 历史条目。
///
/// 记录一次用户输入及其时间戳。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    /// 输入文本。
    pub text: String,
    /// 创建时间（Unix 时间戳秒）。
    pub created_at: u64,
}

impl HistoryEntry {
    /// 创建历史条目。
    ///
    /// `text` 是输入文本；`created_at` 是时间戳。
    pub fn new(text: impl Into<String>, created_at: u64) -> Self {
        Self {
            text: text.into(),
            created_at,
        }
    }
}

/// 输入历史。
///
/// 管理用户输入历史和上下翻页浏览。
/// 支持去重（连续相同输入不重复记录）和最大条目数限制。
#[derive(Debug, Clone)]
pub struct InputHistory {
    /// 历史条目列表（按时间正序排列）。
    entries: Vec<HistoryEntry>,
    /// 当前浏览索引（用于上/下翻页）。
    ///
    /// `None` 表示未在浏览历史中（在最新输入位置）。
    /// `Some(0)` 表示最旧的条目，`Some(len-1)` 表示最新的条目。
    current_index: Option<usize>,
    /// 最大条目数。
    max_entries: usize,
}

impl InputHistory {
    /// 创建空输入历史。
    ///
    /// `max_entries` 是最大保留条目数；超出时淘汰最旧的条目。
    pub fn new(max_entries: usize) -> Self {
        Self {
            entries: Vec::new(),
            current_index: None,
            max_entries,
        }
    }

    /// 推入一条新输入。
    ///
    /// `text` 是用户输入文本；`created_at` 是时间戳。
    /// 如果与最后一条输入相同，则不重复记录。
    /// 超过最大条目数时淘汰最旧的条目。
    pub fn push(&mut self, text: &str, created_at: u64) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        // 去重：与最后一条相同则跳过
        if let Some(last) = self.entries.last()
            && last.text == trimmed
        {
            return;
        }
        self.entries.push(HistoryEntry::new(trimmed, created_at));
        // 淘汰最旧的条目
        if self.entries.len() > self.max_entries {
            self.entries.remove(0);
        }
        // 重置浏览索引
        self.current_index = None;
    }

    /// 向上翻页（浏览更旧的历史）。
    ///
    /// 返回值是历史文本引用；如果没有更旧的条目则返回 `None`。
    pub fn scroll_up(&mut self) -> Option<&str> {
        if self.entries.is_empty() {
            return None;
        }
        let new_index = match self.current_index {
            None => self.entries.len() - 1,
            Some(0) => return None,
            Some(i) => i - 1,
        };
        self.current_index = Some(new_index);
        Some(&self.entries[new_index].text)
    }

    /// 向下翻页（浏览更新的历史）。
    ///
    /// 返回值是历史文本引用；如果已到最新位置则返回 `None`。
    pub fn scroll_down(&mut self) -> Option<&str> {
        match self.current_index {
            None => None,
            Some(i) if i >= self.entries.len() - 1 => {
                self.current_index = None;
                None
            }
            Some(i) => {
                self.current_index = Some(i + 1);
                Some(&self.entries[i + 1].text)
            }
        }
    }

    /// 获取当前浏览的文本。
    ///
    /// 返回值是当前索引指向的历史文本；未在浏览时返回 `None`。
    pub fn current(&self) -> Option<&str> {
        self.current_index
            .and_then(|i| self.entries.get(i))
            .map(|e| e.text.as_str())
    }

    /// 重置浏览状态。
    ///
    /// 调用后回到"未浏览"位置，下次 scroll_up 从最新条目开始。
    pub fn reset(&mut self) {
        self.current_index = None;
    }

    /// 返回条目数量。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 判断历史是否为空。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 返回所有条目的引用。
    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    /// 返回最大条目数限制。
    pub fn max_entries(&self) -> usize {
        self.max_entries
    }

    /// 是否正在浏览历史。
    pub fn is_browsing(&self) -> bool {
        self.current_index.is_some()
    }

    /// 搜索历史中包含指定文本的条目。
    ///
    /// `query` 是搜索关键词；返回值是匹配条目的文本列表（从新到旧）。
    pub fn search(&self, query: &str) -> Vec<&str> {
        self.entries
            .iter()
            .rev()
            .filter(|e| e.text.contains(query))
            .map(|e| e.text.as_str())
            .collect()
    }
}

impl Default for InputHistory {
    fn default() -> Self {
        Self::new(100)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验基本推入和长度。
    #[test]
    fn push_and_len() {
        let mut history = InputHistory::new(10);
        assert!(history.is_empty());
        history.push("hello", 1000);
        assert_eq!(history.len(), 1);
        history.push("world", 1001);
        assert_eq!(history.len(), 2);
    }

    /// 校验空输入不记录。
    #[test]
    fn push_ignores_empty() {
        let mut history = InputHistory::new(10);
        history.push("", 1000);
        history.push("   ", 1001);
        assert!(history.is_empty());
    }

    /// 校验连续重复输入不记录。
    #[test]
    fn push_deduplicates_consecutive() {
        let mut history = InputHistory::new(10);
        history.push("hello", 1000);
        history.push("hello", 1001);
        assert_eq!(history.len(), 1);
    }

    /// 校验非连续重复输入会记录。
    #[test]
    fn push_allows_non_consecutive_duplicates() {
        let mut history = InputHistory::new(10);
        history.push("hello", 1000);
        history.push("world", 1001);
        history.push("hello", 1002);
        assert_eq!(history.len(), 3);
    }

    /// 校验超过最大条目数时淘汰最旧的。
    #[test]
    fn push_evicts_oldest_when_full() {
        let mut history = InputHistory::new(3);
        history.push("a", 1000);
        history.push("b", 1001);
        history.push("c", 1002);
        assert_eq!(history.len(), 3);
        history.push("d", 1003);
        assert_eq!(history.len(), 3);
        assert_eq!(history.entries()[0].text, "b");
        assert_eq!(history.entries()[2].text, "d");
    }

    /// 校验向上翻页从最新开始。
    #[test]
    fn scroll_up_starts_from_newest() {
        let mut history = InputHistory::new(10);
        history.push("first", 1000);
        history.push("second", 1001);
        history.push("third", 1002);
        assert_eq!(history.scroll_up(), Some("third"));
        assert_eq!(history.scroll_up(), Some("second"));
        assert_eq!(history.scroll_up(), Some("first"));
        assert_eq!(history.scroll_up(), None);
    }

    /// 校验向下翻页。
    #[test]
    fn scroll_down_moves_forward() {
        let mut history = InputHistory::new(10);
        history.push("first", 1000);
        history.push("second", 1001);
        history.push("third", 1002);
        history.scroll_up();
        history.scroll_up();
        assert_eq!(history.scroll_down(), Some("third"));
        assert_eq!(history.scroll_down(), None);
    }

    /// 校验空历史翻页返回 None。
    #[test]
    fn scroll_empty_returns_none() {
        let mut history = InputHistory::new(10);
        assert_eq!(history.scroll_up(), None);
        assert_eq!(history.scroll_down(), None);
    }

    /// 校验 current 返回当前浏览位置。
    #[test]
    fn current_returns_browsed_entry() {
        let mut history = InputHistory::new(10);
        history.push("a", 1000);
        history.push("b", 1001);
        assert_eq!(history.current(), None);
        history.scroll_up();
        assert_eq!(history.current(), Some("b"));
    }

    /// 校验 reset 重置浏览状态。
    #[test]
    fn reset_clears_browse_state() {
        let mut history = InputHistory::new(10);
        history.push("a", 1000);
        history.push("b", 1001);
        history.scroll_up();
        assert!(history.is_browsing());
        history.reset();
        assert!(!history.is_browsing());
        assert_eq!(history.current(), None);
    }

    /// 校验搜索功能。
    #[test]
    fn search_finds_matching_entries() {
        let mut history = InputHistory::new(10);
        history.push("git status", 1000);
        history.push("ls -la", 1001);
        history.push("git commit -m 'fix'", 1002);
        history.push("cargo test", 1003);
        let results = history.search("git");
        assert_eq!(results.len(), 2);
        assert_eq!(results[0], "git commit -m 'fix'");
        assert_eq!(results[1], "git status");
    }

    /// 校验默认构造。
    #[test]
    fn default_has_100_max() {
        let history = InputHistory::default();
        assert_eq!(history.max_entries(), 100);
    }

    /// 校验 trim 处理。
    #[test]
    fn push_trims_whitespace() {
        let mut history = InputHistory::new(10);
        history.push("  hello  ", 1000);
        assert_eq!(history.entries()[0].text, "hello");
    }

    /// 校验浏览到头后再向上返回 None。
    #[test]
    fn scroll_up_at_boundary_returns_none() {
        let mut history = InputHistory::new(10);
        history.push("only", 1000);
        assert_eq!(history.scroll_up(), Some("only"));
        assert_eq!(history.scroll_up(), None);
    }
}
