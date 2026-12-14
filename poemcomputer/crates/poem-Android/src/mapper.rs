//! `QueryEvent` → 会话事件的状态机。纯逻辑，不碰网络。
//!
//! 规则：
//! - 文本/思考增量立即发送，由传输层批量提交、手机合并相邻文本块。
//! - `Message(assistant)` 仅在本轮没有收到过增量时才补发，避免与 delta 重复。
//! - 轮次结束时，把仍未结束的工具调用补一个 `tool-call-end`，避免 App 里永远转圈。
//! - `Error` 的 `error_type` 含 "cancel" 视为取消（启发式，见方案第 12 节待核对项）。

use crate::envelope::{Event, TurnStatus, new_id, truncate_output};
use poem_protocol::message::{MessageRole, QueryEvent};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// 一条待发送事件及其所属 turn。
#[derive(Debug, Clone, PartialEq)]
pub struct Out {
    pub turn: String,
    pub event: Event,
}

#[derive(Default)]
pub struct Mapper {
    turn: Option<String>,
    streamed_since_message: bool,
    open_tools: BTreeSet<String>,
}

impl Mapper {
    pub fn new() -> Self {
        Self::default()
    }

    /// 当前是否有未结束的轮次。
    pub fn in_turn(&self) -> bool {
        self.turn.is_some()
    }

    fn ensure_turn(&mut self, out: &mut Vec<Out>) -> String {
        if let Some(t) = &self.turn {
            return t.clone();
        }
        let t = new_id();
        self.turn = Some(t.clone());
        self.streamed_since_message = false;
        out.push(Out {
            turn: t.clone(),
            event: Event::TurnStart,
        });
        t
    }

    fn push_text(&mut self, text: &str, thinking: bool, out: &mut Vec<Out>) {
        if text.is_empty() {
            return;
        }
        let turn = self.ensure_turn(out);
        self.streamed_since_message |= !thinking;
        out.push(Out {
            turn,
            event: Event::Text {
                text: text.to_owned(),
                thinking,
            },
        });
    }

    /// 结束当前轮次（若有）。
    pub fn end_turn(&mut self, status: TurnStatus) -> Vec<Out> {
        let mut out = Vec::new();
        if let Some(turn) = self.turn.take() {
            for call in std::mem::take(&mut self.open_tools) {
                out.push(Out {
                    turn: turn.clone(),
                    event: Event::ToolCallEnd { call, output: None },
                });
            }
            out.push(Out {
                turn,
                event: Event::TurnEnd { status },
            });
        }
        self.streamed_since_message = false;
        out
    }

    /// 喂入一条核心事件，返回需要发往手机的事件（可能为空）。
    pub fn feed(&mut self, ev: &QueryEvent) -> Vec<Out> {
        let mut out = Vec::new();
        match ev {
            QueryEvent::Started { .. } => {
                self.ensure_turn(&mut out);
            }
            QueryEvent::AssistantDelta { text } => self.push_text(text, false, &mut out),
            QueryEvent::ThinkingDelta { thinking } => self.push_text(thinking, true, &mut out),
            QueryEvent::Message { message } => {
                if message.role == MessageRole::Assistant {
                    let had_stream = self.streamed_since_message;
                    self.streamed_since_message = false;
                    let text = message.text_content();
                    if !had_stream && !text.is_empty() {
                        let turn = self.ensure_turn(&mut out);
                        out.push(Out {
                            turn,
                            event: Event::Text {
                                text,
                                thinking: false,
                            },
                        });
                    }
                }
            }
            QueryEvent::ToolStarted { tool_use } => {
                let turn = self.ensure_turn(&mut out);
                let call = tool_use.id.as_str().to_string();
                let args: Value = serde_json::from_str(&tool_use.input_json).unwrap_or(Value::Null);
                let args = if args.is_object() { args } else { json!({}) };
                self.open_tools.insert(call.clone());
                out.push(Out {
                    turn,
                    event: Event::ToolCallStart {
                        call,
                        name: tool_use.name.clone(),
                        title: tool_use.name.clone(),
                        description: describe(&tool_use.name, &args),
                        args,
                    },
                });
            }
            QueryEvent::ToolFinished { result } => {
                let call = result.tool_use_id.as_str().to_string();
                if self.open_tools.remove(&call) {
                    if let Some(turn) = self.turn.clone() {
                        let output =
                            Some(truncate_output(&result.content)).filter(|o| !o.is_empty());
                        out.push(Out {
                            turn,
                            event: Event::ToolCallEnd { call, output },
                        });
                    }
                }
            }
            QueryEvent::ToolFailed { tool_use_id, error } => {
                let call = tool_use_id.as_str().to_string();
                if let Some(turn) = self.turn.clone() {
                    out.push(Out {
                        turn: turn.clone(),
                        event: Event::Service {
                            text: error.clone(),
                        },
                    });
                    if self.open_tools.remove(&call) {
                        out.push(Out {
                            turn,
                            event: Event::ToolCallEnd { call, output: None },
                        });
                    }
                }
            }
            QueryEvent::Error {
                error_type,
                message,
            } => {
                let cancelled = error_type.to_ascii_lowercase().contains("cancel");
                if !cancelled {
                    let turn = self.ensure_turn(&mut out);
                    out.push(Out {
                        turn,
                        event: Event::Service {
                            text: message.clone(),
                        },
                    });
                }
                let status = if cancelled {
                    TurnStatus::Cancelled
                } else {
                    TurnStatus::Failed
                };
                out.extend(self.end_turn(status));
            }
            QueryEvent::Finished { .. } => out.extend(self.end_turn(TurnStatus::Completed)),
            // 权限走 agentState，不发消息；其余事件对手机无意义。
            _ => {}
        }
        out
    }
}

/// 工具的完整描述：优先取常见字段，否则退回工具名。
fn describe(name: &str, args: &Value) -> String {
    for k in [
        "command",
        "file_path",
        "path",
        "pattern",
        "url",
        "query",
        "description",
    ] {
        if let Some(s) = args.get(k).and_then(Value::as_str) {
            if !s.is_empty() {
                return format!("{name}: {s}");
            }
        }
    }
    name.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_protocol::message::Message;
    use poem_protocol::{SessionId, ToolResult, ToolUse, ToolUseId};

    fn kinds(o: &[Out]) -> Vec<&'static str> {
        o.iter()
            .map(|x| match &x.event {
                Event::Text { thinking: true, .. } => "think",
                Event::Text { .. } => "text",
                Event::Service { .. } => "service",
                Event::ToolCallStart { .. } => "tool-start",
                Event::ToolCallEnd { .. } => "tool-end",
                Event::TurnStart => "turn-start",
                Event::TurnEnd { .. } => "turn-end",
                _ => "other",
            })
            .collect()
    }

    fn tool(id: &str) -> ToolUse {
        ToolUse {
            id: ToolUseId::new(id).unwrap(),
            name: "Bash".into(),
            input_json: r#"{"command":"ls"}"#.into(),
        }
    }

    fn run(evs: Vec<QueryEvent>) -> Vec<Out> {
        let mut m = Mapper::new();
        evs.iter().flat_map(|e| m.feed(e)).collect()
    }

    #[test]
    fn deltas_are_emitted_before_turn_finishes() {
        let mut mapper = Mapper::new();
        let first = mapper.feed(&QueryEvent::AssistantDelta { text: "先".into() });
        assert_eq!(kinds(&first), ["turn-start", "text"]);
        let next = mapper.feed(&QueryEvent::AssistantDelta { text: "看".into() });
        assert_eq!(kinds(&next), ["text"]);
        let sid = SessionId::new("s1").unwrap();
        let o = run(vec![
            QueryEvent::Started {
                session_id: sid.clone(),
            },
            QueryEvent::AssistantDelta { text: "he".into() },
            QueryEvent::AssistantDelta { text: "llo".into() },
            QueryEvent::Finished { session_id: sid },
        ]);
        assert_eq!(kinds(&o), ["turn-start", "text", "text", "turn-end"]);
        assert!(matches!(&o[1].event, Event::Text { text, .. } if text == "he"));
        assert!(matches!(&o[2].event, Event::Text { text, .. } if text == "llo"));
        assert!(o.iter().all(|x| x.turn == o[0].turn));
    }

    #[test]
    fn message_after_deltas_is_not_duplicated() {
        let o = run(vec![
            QueryEvent::AssistantDelta { text: "hi".into() },
            QueryEvent::Message {
                message: Message::text(MessageRole::Assistant, "hi"),
            },
        ]);
        assert_eq!(kinds(&o), ["turn-start", "text"]);
    }

    #[test]
    fn message_without_deltas_is_emitted() {
        let o = run(vec![QueryEvent::Message {
            message: Message::text(MessageRole::Assistant, "full"),
        }]);
        assert_eq!(kinds(&o), ["turn-start", "text"]);
    }

    #[test]
    fn thinking_does_not_suppress_a_buffered_answer() {
        let o = run(vec![
            QueryEvent::ThinkingDelta {
                thinking: "thinking".into(),
            },
            QueryEvent::Message {
                message: Message::text(MessageRole::Assistant, "answer"),
            },
        ]);
        assert_eq!(kinds(&o), ["turn-start", "think", "text"]);
        assert!(matches!(&o[2].event, Event::Text { text, .. } if text == "answer"));
    }

    #[test]
    fn tool_flushes_text_and_pairs_end() {
        let sid = SessionId::new("s1").unwrap();
        let o = run(vec![
            QueryEvent::AssistantDelta { text: "run".into() },
            QueryEvent::ToolStarted {
                tool_use: tool("t1"),
            },
            QueryEvent::ToolFinished {
                result: ToolResult {
                    tool_use_id: ToolUseId::new("t1").unwrap(),
                    content: "ok".into(),
                    is_error: false,
                    structured_output: None,
                },
            },
            QueryEvent::Finished { session_id: sid },
        ]);
        assert_eq!(
            kinds(&o),
            ["turn-start", "text", "tool-start", "tool-end", "turn-end"]
        );
        if let Event::ToolCallStart {
            description, args, ..
        } = &o[2].event
        {
            assert_eq!(description, "Bash: ls");
            assert!(args.is_object());
        } else {
            panic!("应为 tool-start");
        }
    }

    #[test]
    fn tool_output_summary_is_carried_and_truncated() {
        let o = run(vec![
            QueryEvent::ToolStarted {
                tool_use: tool("t1"),
            },
            QueryEvent::ToolFinished {
                result: ToolResult {
                    tool_use_id: ToolUseId::new("t1").unwrap(),
                    content: "x".repeat(9000),
                    is_error: false,
                    structured_output: None,
                },
            },
        ]);
        match &o[2].event {
            Event::ToolCallEnd {
                output: Some(s), ..
            } => assert_eq!(s.chars().count(), 4001),
            e => panic!("应带输出: {e:?}"),
        }
    }

    #[test]
    fn unfinished_tool_is_closed_at_turn_end() {
        let sid = SessionId::new("s1").unwrap();
        let o = run(vec![
            QueryEvent::ToolStarted {
                tool_use: tool("t9"),
            },
            QueryEvent::Finished { session_id: sid },
        ]);
        assert_eq!(
            kinds(&o),
            ["turn-start", "tool-start", "tool-end", "turn-end"]
        );
    }

    #[test]
    fn thinking_and_text_are_separate_messages() {
        let o = run(vec![
            QueryEvent::ThinkingDelta {
                thinking: "hmm".into(),
            },
            QueryEvent::AssistantDelta { text: "ok".into() },
            QueryEvent::Finished {
                session_id: SessionId::new("s").unwrap(),
            },
        ]);
        assert_eq!(kinds(&o), ["turn-start", "think", "text", "turn-end"]);
    }

    #[test]
    fn error_fails_turn_and_cancel_cancels() {
        let o = run(vec![
            QueryEvent::AssistantDelta { text: "x".into() },
            QueryEvent::Error {
                error_type: "api".into(),
                message: "boom".into(),
            },
        ]);
        assert_eq!(kinds(&o), ["turn-start", "text", "service", "turn-end"]);
        assert!(matches!(
            o.last().unwrap().event,
            Event::TurnEnd {
                status: TurnStatus::Failed
            }
        ));

        let o = run(vec![
            QueryEvent::AssistantDelta { text: "x".into() },
            QueryEvent::Error {
                error_type: "cancelled".into(),
                message: "".into(),
            },
        ]);
        assert!(matches!(
            o.last().unwrap().event,
            Event::TurnEnd {
                status: TurnStatus::Cancelled
            }
        ));
    }

    #[test]
    fn irrelevant_events_emit_nothing_and_new_turn_gets_new_id() {
        let mut m = Mapper::new();
        assert!(m.feed(&QueryEvent::Ping).is_empty());
        let a = m.feed(&QueryEvent::AssistantDelta { text: "a".into() });
        let end = m.feed(&QueryEvent::Finished {
            session_id: SessionId::new("s").unwrap(),
        });
        let b = m.feed(&QueryEvent::AssistantDelta { text: "b".into() });
        assert!(!end.is_empty());
        assert_ne!(a[0].turn, b[0].turn);
    }
}
