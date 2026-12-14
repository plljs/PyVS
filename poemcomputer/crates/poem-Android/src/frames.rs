//! Engine.IO v4 + Socket.IO v5 文本帧（无二进制）。
//!
//! 帧：`0{open}` `2`ping `3`pong `40{auth}` `40{sid}` `42[...]` `42<id>[...]` `43<id>[...]`。

use crate::HappyError;
use serde_json::Value;

/// 解码后的入站帧。
#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    /// Engine.IO open（含 pingInterval 等）。
    Open(Value),
    Ping,
    Pong,
    /// Socket.IO 连接成功（服务器返回的 `{sid}`）。
    Connected(Value),
    /// Socket.IO 连接被拒（`44`）。
    ConnectError(Value),
    /// 事件；`ack_id` 存在表示对方要求应答。
    Event {
        ack_id: Option<u64>,
        name: String,
        args: Vec<Value>,
    },
    /// 对我方事件的应答。
    Ack {
        id: u64,
        args: Vec<Value>,
    },
}

fn split_id(rest: &str) -> (Option<u64>, &str) {
    let n = rest.bytes().take_while(u8::is_ascii_digit).count();
    if n == 0 {
        (None, rest)
    } else {
        (rest[..n].parse().ok(), &rest[n..])
    }
}

/// 解码一条文本帧；未知类型返回错误，由调用方决定忽略。
pub fn decode(s: &str) -> Result<Frame, HappyError> {
    let bad = |m: &str| HappyError::Frame(format!("{m}: {s}"));
    let mut it = s.chars();
    match it.next() {
        Some('0') => Ok(Frame::Open(serde_json::from_str(&s[1..])?)),
        Some('2') => Ok(Frame::Ping),
        Some('3') => Ok(Frame::Pong),
        Some('4') => match s.as_bytes().get(1) {
            Some(b'0') => {
                let body = &s[2..];
                Ok(Frame::Connected(if body.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_str(body)?
                }))
            }
            Some(b'4') => Ok(Frame::ConnectError(
                serde_json::from_str(&s[2..]).unwrap_or(Value::Null),
            )),
            Some(b'2') => {
                let (ack_id, body) = split_id(&s[2..]);
                let Value::Array(mut arr) = serde_json::from_str(body)? else {
                    return Err(bad("事件载荷不是数组"));
                };
                if arr.is_empty() {
                    return Err(bad("事件缺少名称"));
                }
                let Value::String(name) = arr.remove(0) else {
                    return Err(bad("事件名不是字符串"));
                };
                Ok(Frame::Event {
                    ack_id,
                    name,
                    args: arr,
                })
            }
            Some(b'3') => {
                let (id, body) = split_id(&s[2..]);
                let id = id.ok_or_else(|| bad("ack 缺少 id"))?;
                let Value::Array(args) = serde_json::from_str(body)? else {
                    return Err(bad("ack 载荷不是数组"));
                };
                Ok(Frame::Ack { id, args })
            }
            _ => Err(bad("不支持的 Socket.IO 包类型")),
        },
        _ => Err(bad("未知 Engine.IO 帧")),
    }
}

/// `44` 连接错误是否表示登录令牌被服务器拒绝(已撤销/无效),而不是临时故障。
pub fn is_token_rejected(connect_error: &Value) -> bool {
    connect_error
        .to_string()
        .to_lowercase()
        .contains("invalid authentication token")
}

/// 心跳应答。
pub fn pong() -> String {
    "3".to_string()
}

/// 命名空间连接包（携带 auth）。
pub fn connect(auth: &Value) -> String {
    format!("40{auth}")
}

/// 事件；`ack_id` 为 `Some` 表示需要应答。
pub fn event(ack_id: Option<u64>, name: &str, payload: &Value) -> String {
    let id = ack_id.map(|i| i.to_string()).unwrap_or_default();
    format!(
        "42{id}{}",
        Value::Array(vec![Value::String(name.into()), payload.clone()])
    )
}

/// 对对方事件的应答。
pub fn ack(id: u64, payload: &Value) -> String {
    format!("43{id}{}", Value::Array(vec![payload.clone()]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decodes_open_ping_connected() {
        assert!(matches!(
            decode(r#"0{"sid":"a","pingInterval":25000}"#).unwrap(),
            Frame::Open(_)
        ));
        assert_eq!(decode("2").unwrap(), Frame::Ping);
        assert_eq!(
            decode(r#"40{"sid":"x"}"#).unwrap(),
            Frame::Connected(json!({"sid":"x"}))
        );
    }

    #[test]
    fn event_without_and_with_ack_id() {
        let f = decode(r#"42["update",{"a":1}]"#).unwrap();
        assert_eq!(
            f,
            Frame::Event {
                ack_id: None,
                name: "update".into(),
                args: vec![json!({"a":1})]
            }
        );
        let f = decode(r#"4217["rpc-request",{"m":1}]"#).unwrap();
        assert_eq!(
            f,
            Frame::Event {
                ack_id: Some(17),
                name: "rpc-request".into(),
                args: vec![json!({"m":1})]
            }
        );
    }

    #[test]
    fn ack_roundtrip() {
        let s = ack(9, &json!({"ok":true}));
        assert_eq!(s, r#"439[{"ok":true}]"#);
        assert_eq!(
            decode(&s).unwrap(),
            Frame::Ack {
                id: 9,
                args: vec![json!({"ok":true})]
            }
        );
    }

    #[test]
    fn encode_event_and_connect() {
        assert_eq!(
            event(None, "session-alive", &json!({"t":1})),
            r#"42["session-alive",{"t":1}]"#
        );
        assert_eq!(
            event(Some(3), "update-state", &json!({})),
            r#"423["update-state",{}]"#
        );
        assert_eq!(connect(&json!({"token":"t"})), r#"40{"token":"t"}"#);
        assert_eq!(pong(), "3");
    }

    #[test]
    fn payload_with_digits_is_not_confused_with_id() {
        // 事件体以 '[' 开头，id 只吃前导数字。
        let f = decode(r#"42["n",123]"#).unwrap();
        assert_eq!(
            f,
            Frame::Event {
                ack_id: None,
                name: "n".into(),
                args: vec![json!(123)]
            }
        );
    }

    #[test]
    fn connect_error_token_rejection_is_recognised() {
        let f = decode(r#"44{"message":"Invalid authentication token"}"#).unwrap();
        let Frame::ConnectError(v) = f else {
            panic!("not a connect error")
        };
        assert!(is_token_rejected(&v));
        assert!(is_token_rejected(&json!("invalid Authentication Token")));
        assert!(!is_token_rejected(&json!({"message": "server busy"})));
        assert!(!is_token_rejected(&Value::Null));
        // 无法解析的 44 载荷解码为 Null,不算令牌失效。
        let Frame::ConnectError(v) = decode("44oops").unwrap() else {
            panic!()
        };
        assert!(!is_token_rejected(&v));
    }

    #[test]
    fn malformed_frames_error_not_panic() {
        for s in ["", "9", "42", "42[]", "42[1]", "4x", "43[1]", "42{"] {
            assert!(decode(s).is_err(), "{s:?}");
        }
    }
}
