//! 手机消息在电脑端的调度逻辑（纯逻辑，便于单测）：选择查询会话、忙时排队。

use std::collections::VecDeque;

/// 一条等待执行的手机消息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    /// 手机指定的电脑会话 id；None 表示沿用电脑当前会话。
    pub target: Option<String>,
    pub prompt: String,
    /// 手机选的电脑供应商/模型;None = 电脑当前激活的配置。
    pub model: Option<crate::session::ModelChoice>,
}

/// 决定一次查询用哪个会话 id。
/// - 手机指定了目标：目标存在就**直接用它**（不看电脑界面当前选中的会话）；不存在返回错误文案，调用方应告知手机。
/// - 没指定：沿用 `current`（电脑当前会话，可能为 None 即新建）。
pub fn pick_session_id(
    target: Option<&str>,
    exists: impl Fn(&str) -> bool,
    current: Option<String>,
) -> Result<Option<String>, String> {
    match target.filter(|t| !t.is_empty()) {
        Some(t) if exists(t) => Ok(Some(t.to_string())),
        Some(t) => Err(format!("电脑上找不到会话 {t}，消息未发送（可能已被删除）")),
        None => Ok(current),
    }
}

/// 有界先进先出队列：电脑正忙时手机消息在此排队，按到达顺序执行，满了拒绝而不是静默丢弃。
#[derive(Debug)]
pub struct MessageQueue {
    items: VecDeque<Pending>,
    cap: usize,
}

/// 入队结果。
#[derive(Debug, PartialEq, Eq)]
pub enum Enqueued {
    /// 已入队，前面还有 n 条在等。
    Queued { ahead: usize },
    /// 队列已满，未入队。
    Full,
}

impl MessageQueue {
    pub fn new(cap: usize) -> Self {
        Self {
            items: VecDeque::new(),
            cap: cap.max(1),
        }
    }

    pub fn push(&mut self, p: Pending) -> Enqueued {
        if self.items.len() >= self.cap {
            return Enqueued::Full;
        }
        let ahead = self.items.len();
        self.items.push_back(p);
        Enqueued::Queued { ahead }
    }

    pub fn front(&self) -> Option<&Pending> {
        self.items.front()
    }

    pub fn pop(&mut self) -> Option<Pending> {
        self.items.pop_front()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(t: Option<&str>, s: &str) -> Pending {
        Pending {
            target: t.map(String::from),
            prompt: s.into(),
            model: None,
        }
    }

    #[test]
    fn target_wins_over_current_session() {
        let r = pick_session_id(Some("B"), |id| id == "A" || id == "B", Some("A".into()));
        assert_eq!(r, Ok(Some("B".into())));
    }

    #[test]
    fn missing_target_is_an_error_not_a_fallback() {
        let r = pick_session_id(Some("gone"), |_| false, Some("A".into()));
        assert!(r.is_err());
    }

    #[test]
    fn no_target_uses_current_or_new() {
        assert_eq!(
            pick_session_id(None, |_| false, Some("A".into())),
            Ok(Some("A".into()))
        );
        assert_eq!(pick_session_id(Some(""), |_| false, None), Ok(None));
    }

    #[test]
    fn queue_keeps_order_and_is_bounded() {
        let mut q = MessageQueue::new(2);
        assert_eq!(q.push(p(Some("A"), "1")), Enqueued::Queued { ahead: 0 });
        assert_eq!(q.push(p(Some("B"), "2")), Enqueued::Queued { ahead: 1 });
        assert_eq!(q.push(p(None, "3")), Enqueued::Full);
        assert_eq!(q.len(), 2);
        assert_eq!(q.front().unwrap().prompt, "1");
        assert_eq!(q.pop().unwrap(), p(Some("A"), "1"));
        assert_eq!(q.pop().unwrap(), p(Some("B"), "2"));
        assert!(q.is_empty() && q.pop().is_none());
    }
}
