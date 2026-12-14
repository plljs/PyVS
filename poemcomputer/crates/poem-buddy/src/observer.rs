//! 伙伴观察者系统。
//!
//! 根据最后一条助手消息生成反应，无需 LLM 调用。

const DEBUGGING_QUIPS: &[&str] = &[
    "Found it!",
    "Interesting...",
    "Have you tried rubber duck debugging?",
    "Stack trace time!",
    "I see what happened.",
];

const GENERAL_QUIPS: &[&str] = &[
    "Looking good!",
    "Keep it up!",
    "Nice work!",
    "I believe in you!",
    "You got this!",
];

const CODE_QUIPS: &[&str] = &["Fancy!", "Clean code!", "Elegant solution!", "Ship it!"];

/// 消息角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageRole {
    User,
    Assistant,
    System,
    Attachment,
}

/// observer 所需的轻量消息视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObserverMessage {
    pub role: MessageRole,
    pub content: String,
}

impl ObserverMessage {
    pub fn new(role: MessageRole, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
        }
    }
}

/// 取最后一条 assistant 消息的文本内容。
pub fn last_assistant_content(messages: &[ObserverMessage]) -> Option<&str> {
    messages
        .iter()
        .rev()
        .find(|message| message.role == MessageRole::Assistant && !message.content.is_empty())
        .map(|message| message.content.as_str())
}

/// 从消息内容中选择一个反应。
///
/// 仅偶尔反应（约 20% 概率）。根据内容关键词选择不同类别的 quip。
pub fn pick_quip(content: &str, rng_val: f64) -> Option<&'static str> {
    if content.is_empty() {
        return None;
    }
    // 仅偶尔作出反应（每 5 轮一次）
    if rng_val > 0.2 {
        return None;
    }

    let lower = content.to_ascii_lowercase();
    if lower.contains("error")
        || lower.contains("bug")
        || lower.contains("fix")
        || lower.contains("debug")
    {
        let idx = (rng_val * 5.0 * DEBUGGING_QUIPS.len() as f64) as usize % DEBUGGING_QUIPS.len();
        return Some(DEBUGGING_QUIPS[idx]);
    }
    if lower.contains("function")
        || lower.contains("class")
        || lower.contains("const")
        || lower.contains("```")
    {
        let idx = (rng_val * 5.0 * CODE_QUIPS.len() as f64) as usize % CODE_QUIPS.len();
        return Some(CODE_QUIPS[idx]);
    }
    let idx = (rng_val * 5.0 * GENERAL_QUIPS.len() as f64) as usize % GENERAL_QUIPS.len();
    Some(GENERAL_QUIPS[idx])
}

/// 触发伙伴观察者。
///
/// 如果伙伴未静音且内容触发反应，则返回反应文本。
pub fn fire_companion_observer(content: &str, muted: bool, rng_val: f64) -> Option<&'static str> {
    if muted {
        return None;
    }
    pick_quip(content, rng_val)
}

/// 从消息列表触发伙伴观察者，复刻 TS 版“最后一条 assistant 消息”语义。
pub fn fire_companion_observer_for_messages(
    messages: &[ObserverMessage],
    companion_exists: bool,
    muted: bool,
    rng_val: f64,
) -> Option<&'static str> {
    if !companion_exists || muted {
        return None;
    }
    let content = last_assistant_content(messages)?;
    pick_quip(content, rng_val)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_quip_empty_content() {
        assert!(pick_quip("", 0.1).is_none());
    }

    #[test]
    fn pick_quip_reacts_sometimes() {
        // rng_val <= 0.2 时应触发反应
        let quip = pick_quip("Found an error in the code", 0.1);
        assert!(quip.is_some());
        let q = quip.unwrap();
        assert!(DEBUGGING_QUIPS.contains(&q));
    }

    #[test]
    fn pick_quip_skips_high_rng() {
        // rng_val > 0.2 时应跳过
        assert!(pick_quip("Found an error", 0.5).is_none());
    }

    #[test]
    fn pick_quip_debugging_category() {
        let quip = pick_quip("There's a bug in the system", 0.05);
        assert!(quip.is_some());
        assert!(DEBUGGING_QUIPS.contains(&quip.unwrap()));
    }

    #[test]
    fn pick_quip_code_category() {
        let quip = pick_quip("Here's a function that works", 0.05);
        assert!(quip.is_some());
        assert!(CODE_QUIPS.contains(&quip.unwrap()));
    }

    #[test]
    fn pick_quip_general_category() {
        let quip = pick_quip("Everything is going well", 0.05);
        assert!(quip.is_some());
        assert!(GENERAL_QUIPS.contains(&quip.unwrap()));
    }

    #[test]
    fn pick_quip_code_block() {
        let quip = pick_quip("```rust\nfn main() {}\n```", 0.05);
        assert!(quip.is_some());
        assert!(CODE_QUIPS.contains(&quip.unwrap()));
    }

    #[test]
    fn fire_observer_muted() {
        assert!(fire_companion_observer("error", true, 0.05).is_none());
    }

    #[test]
    fn fire_observer_not_muted() {
        let result = fire_companion_observer("Found a bug", false, 0.05);
        assert!(result.is_some());
    }

    #[test]
    fn fire_observer_high_rng_skips() {
        assert!(fire_companion_observer("Found a bug", false, 0.9).is_none());
    }

    #[test]
    fn last_assistant_content_uses_latest_assistant() {
        let messages = vec![
            ObserverMessage::new(MessageRole::Assistant, "first"),
            ObserverMessage::new(MessageRole::User, "question"),
            ObserverMessage::new(MessageRole::Assistant, "const x = 1"),
        ];
        assert_eq!(last_assistant_content(&messages), Some("const x = 1"));
    }

    #[test]
    fn observer_for_messages_requires_companion() {
        let messages = vec![ObserverMessage::new(MessageRole::Assistant, "Found a bug")];
        assert!(fire_companion_observer_for_messages(&messages, false, false, 0.05).is_none());
        assert!(fire_companion_observer_for_messages(&messages, true, true, 0.05).is_none());
        assert!(fire_companion_observer_for_messages(&messages, true, false, 0.05).is_some());
    }
}
