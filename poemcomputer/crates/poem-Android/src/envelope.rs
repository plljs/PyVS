//! 会话协议事件（agent → 手机）。协议已冻结，只使用现有 9 种事件；
//! 仅新增向后兼容的可选字段：content.target、tool-call-end.output。

use rand::Rng;
use serde_json::{Value, json};

/// 生成 cuid2 风格 id：24 位小写字母数字，首位为字母（满足 `isCuid` 的字符集与长度）。
pub fn new_id() -> String {
    const ALNUM: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut rng = rand::thread_rng();
    (0..24)
        .map(|i| {
            let pool = if i == 0 { &ALNUM[..26] } else { ALNUM };
            pool[rng.gen_range(0..pool.len())] as char
        })
        .collect()
}

/// 轮次结束状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnStatus {
    Completed,
    Failed,
    Cancelled,
}

impl TurnStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

/// 9 种会话事件。
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Text {
        text: String,
        thinking: bool,
    },
    Service {
        text: String,
    },
    ToolCallStart {
        call: String,
        name: String,
        title: String,
        description: String,
        args: Value,
    },
    ToolCallEnd {
        call: String,
        output: Option<String>,
    },
    File {
        r#ref: String,
        name: String,
    },
    TurnStart,
    Start {
        title: Option<String>,
    },
    TurnEnd {
        status: TurnStatus,
    },
    Stop,
}

impl Event {
    /// `service`、`start`、`stop` 必须 role=agent；本 crate 只发 agent 消息，故恒成立。
    fn to_ev(&self) -> Value {
        match self {
            Self::Text { text, thinking } => {
                let mut v = json!({"t": "text", "text": text});
                if *thinking {
                    v["thinking"] = json!(true);
                }
                v
            }
            Self::Service { text } => json!({"t": "service", "text": text}),
            Self::ToolCallStart {
                call,
                name,
                title,
                description,
                args,
            } => {
                // args 必须是 object，否则 App 丢弃。
                let args = if args.is_object() {
                    args.clone()
                } else {
                    json!({})
                };
                json!({"t": "tool-call-start", "call": call, "name": name,
                       "title": title, "description": description, "args": args})
            }
            Self::ToolCallEnd { call, output } => {
                let mut v = json!({"t": "tool-call-end", "call": call});
                if let Some(o) = output.as_ref().filter(|o| !o.is_empty()) {
                    v["output"] = json!(o);
                }
                v
            }
            Self::File { r#ref, name } => json!({"t": "file", "ref": r#ref, "name": name}),
            Self::TurnStart => json!({"t": "turn-start"}),
            Self::Start { title } => match title {
                Some(t) => json!({"t": "start", "title": t}),
                None => json!({"t": "start"}),
            },
            Self::TurnEnd { status } => json!({"t": "turn-end", "status": status.as_str()}),
            Self::Stop => json!({"t": "stop"}),
        }
    }
}

/// 封装为上线前的明文消息体（尚未加密）。agent 消息必须带 `turn`，否则 App 忽略。
pub fn wrap(ev: &Event, turn: &str, time_ms: u64) -> Value {
    wrap_with_target(ev, turn, time_ms, None)
}

/// 同 [`wrap`]，另附可选的 `target`：该事件属于电脑上的哪个会话。
/// 手机用它把共用同一个载体中继会话的多个电脑会话的事件分开；没有 `target` 的旧消息保持原行为。
pub fn wrap_with_target(ev: &Event, turn: &str, time_ms: u64, target: Option<&str>) -> Value {
    let mut v = json!({"role": "session", "content": {
        "id": new_id(), "time": time_ms, "role": "agent", "turn": turn, "ev": ev.to_ev()
    }});
    if let Some(t) = target.filter(|t| !t.is_empty()) {
        v["content"]["target"] = json!(t);
    }
    v
}

/// 工具输出摘要的最大字符数。
pub const MAX_TOOL_OUTPUT_CHARS: usize = 4000;

/// 截断到 [`MAX_TOOL_OUTPUT_CHARS`] 个字符（按字符，不会切坏 UTF-8），超出加省略号。
pub fn truncate_output(s: &str) -> String {
    match s.char_indices().nth(MAX_TOOL_OUTPUT_CHARS) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_is_cuid_shaped() {
        for _ in 0..50 {
            let id = new_id();
            assert_eq!(id.len(), 24);
            assert!(id.chars().next().unwrap().is_ascii_lowercase());
            assert!(
                id.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            );
        }
    }

    #[test]
    fn wrap_has_required_fields() {
        let v = wrap(&Event::TurnStart, "t1", 5);
        assert_eq!(v["role"], "session");
        assert_eq!(v["content"]["role"], "agent");
        assert_eq!(v["content"]["turn"], "t1");
        assert_eq!(v["content"]["time"], 5);
        assert_eq!(v["content"]["ev"]["t"], "turn-start");
    }

    #[test]
    fn tool_args_forced_to_object() {
        let e = Event::ToolCallStart {
            call: "c".into(),
            name: "Bash".into(),
            title: "t".into(),
            description: "d".into(),
            args: json!("not-object"),
        };
        assert_eq!(wrap(&e, "t", 0)["content"]["ev"]["args"], json!({}));
    }

    #[test]
    fn target_is_optional_and_output_truncated() {
        let v = wrap(&Event::TurnStart, "t", 0);
        assert!(v["content"].get("target").is_none());
        let v = wrap_with_target(&Event::TurnStart, "t", 0, Some("s1"));
        assert_eq!(v["content"]["target"], "s1");
        let e = Event::ToolCallEnd {
            call: "c".into(),
            output: Some("out".into()),
        };
        assert_eq!(wrap(&e, "t", 0)["content"]["ev"]["output"], "out");
        let e = Event::ToolCallEnd {
            call: "c".into(),
            output: None,
        };
        assert!(wrap(&e, "t", 0)["content"]["ev"].get("output").is_none());
        let long = "字".repeat(5000);
        let t = truncate_output(&long);
        assert_eq!(t.chars().count(), MAX_TOOL_OUTPUT_CHARS + 1);
        assert_eq!(truncate_output("short"), "short");
    }

    #[test]
    fn thinking_flag_only_when_true() {
        let a = wrap(
            &Event::Text {
                text: "x".into(),
                thinking: false,
            },
            "t",
            0,
        );
        assert!(a["content"]["ev"].get("thinking").is_none());
        let b = wrap(
            &Event::Text {
                text: "x".into(),
                thinking: true,
            },
            "t",
            0,
        );
        assert_eq!(b["content"]["ev"]["thinking"], true);
    }
}
