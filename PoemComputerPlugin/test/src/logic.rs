//! Pure decisions of the test plugin (no I/O), so they can be unit-tested.

use serde_json::{Map, Value};

/// A request older than this is a leftover from an earlier session and is ignored.
pub const FRESH_MS: u64 = 60_000;
/// `source` of the messages this plugin writes; they are never answered (prevents a reply loop).
pub const OWN_SOURCE: &str = "test";
/// Text that makes this plugin claim a message in "takeover" mode (exact prefix, one space).
pub const TAKEOVER_PREFIX: &str = "@test ";
/// Text that makes this plugin answer in "observe" mode.
pub const OBSERVE_TRIGGER: &str = "@test stats";
/// With this word after the prefix, the plugin claims the message and then stays silent, so the
/// host's "plugin not responding" dialog can be tested.
pub const SILENT_WORD: &str = "silent";

/// What the host asked for, by `slotRequest.id`.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// `/test:ping`
    CmdPing,
    /// `/test:history`
    CmdHistory,
    /// `/test:stream`
    CmdStream,
    /// `/test:tool`
    CmdTool,
    /// `/test:forbidden`
    CmdForbidden,
    /// A slot button; the id says which one.
    Slot(String),
    /// "observe" mode: the built-in reply finished.
    ChatReply,
    /// "takeover" mode: the host asks whether to claim the message.
    ChatTakeover,
    /// Anything else; the string is shown in the error status.
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub action: Action,
    pub token: u64,
    pub context: Value,
}

pub fn parse_action(id: &str) -> Action {
    match id {
        "cmd:ping" => Action::CmdPing,
        "cmd:history" => Action::CmdHistory,
        "cmd:stream" => Action::CmdStream,
        "cmd:tool" => Action::CmdTool,
        "cmd:forbidden" => Action::CmdForbidden,
        "chat:reply" => Action::ChatReply,
        "chat:takeover" => Action::ChatTakeover,
        other if other.starts_with("slot-") => Action::Slot(other.to_owned()),
        other => Action::Unknown(other.to_owned()),
    }
}

/// The pending request in `settings.json`, if any. A `slotRequest` without a numeric `token` is not a
/// request; one without an `id` is `Unknown`.
pub fn parse_request(map: &Map<String, Value>) -> Option<Request> {
    let req = map.get("slotRequest")?;
    let token = req.get("token").and_then(Value::as_u64)?;
    let action = match req.get("id").and_then(Value::as_str) {
        Some(id) => parse_action(id),
        None => Action::Unknown("(missing id)".into()),
    };
    Some(Request { action, token, context: req.get("context").cloned().unwrap_or(Value::Null) })
}

/// A request is handled once: not if it is the token already recorded as handled, and not if it is
/// older than `FRESH_MS`. A token in the future counts as fresh.
pub fn should_handle(token: u64, handled: Option<u64>, now: u64) -> bool {
    handled != Some(token) && now.saturating_sub(token) <= FRESH_MS
}

/// What this plugin does with a message in "takeover" mode.
#[derive(Debug, Clone, PartialEq)]
pub enum Takeover<'a> {
    /// Not for us: the built-in model answers.
    Decline,
    /// Claim it and reply with this text (streamed).
    Reply(&'a str),
    /// Claim it and never answer (tests the "not responding" dialog).
    Silent,
}

/// `@test <text>` replies, `@test silent` claims and stays silent, everything else (including
/// `@testx`, `test x`, `hi @test x` and an empty rest) is declined.
pub fn takeover_decision(text: &str) -> Takeover<'_> {
    let Some(rest) = text.strip_prefix(TAKEOVER_PREFIX).map(str::trim) else { return Takeover::Decline };
    if rest.is_empty() {
        Takeover::Decline
    } else if rest == SILENT_WORD {
        Takeover::Silent
    } else {
        Takeover::Reply(rest)
    }
}

/// Text of a chat message: `text`, else `content` as a string, else the `text` parts of `content`.
pub fn message_text(message: &Value) -> String {
    if let Some(text) = message.get("text").and_then(Value::as_str) {
        return text.to_owned();
    }
    match message.get("content") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(blocks)) => blocks.iter().filter_map(|b| b.get("text").and_then(Value::as_str)).collect(),
        _ => String::new(),
    }
}

/// `(user messages, assistant messages, messages written by plugins)`.
pub fn count_roles(messages: &[Value]) -> (usize, usize, usize) {
    messages.iter().fold((0, 0, 0), |(user, assistant, plugin), message| {
        let from_plugin = message.get("source").and_then(Value::as_str).is_some();
        match message.get("role").and_then(Value::as_str) {
            Some("user") => (user + 1, assistant, plugin),
            Some("assistant") if from_plugin => (user, assistant, plugin + 1),
            Some("assistant") => (user, assistant + 1, plugin),
            _ => (user, assistant, plugin),
        }
    })
}

pub fn summary(messages: &[Value]) -> String {
    let (user, assistant, plugin) = count_roles(messages);
    format!(
        "Test plugin summary: {} messages — {user} from you, {assistant} from the model, {plugin} from plugins.",
        messages.len()
    )
}

/// The text to append in "observe" mode, or `None`. Scanning from the newest message: if a message
/// written by this plugin comes after the last user message nothing is answered (already answered, or
/// our own message). Otherwise, if the last user message contains `OBSERVE_TRIGGER`, the summary is
/// returned.
pub fn observe_reply(messages: &[Value]) -> Option<String> {
    for message in messages.iter().rev() {
        if message.get("source").and_then(Value::as_str) == Some(OWN_SOURCE) {
            return None;
        }
        if message.get("role").and_then(Value::as_str) == Some("user") {
            return message_text(message).contains(OBSERVE_TRIGGER).then(|| summary(messages));
        }
    }
    None
}

/// Splits `text` into pieces of `size` characters (never inside a character), for streaming.
pub fn chunks(text: &str, size: usize) -> Vec<String> {
    let size = size.max(1);
    let chars: Vec<char> = text.chars().collect();
    chars.chunks(size).map(|piece| piece.iter().collect()).collect()
}

/// A tool record for `chat.append`, shaped like the host expects.
pub fn tool_record(name: &str, input: Value, result: Value) -> Value {
    serde_json::json!({"name": name, "input": input, "result": result, "success": true})
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    #[test]
    fn every_command_and_mode_id_maps_to_its_action() {
        assert_eq!(parse_action("cmd:ping"), Action::CmdPing);
        assert_eq!(parse_action("cmd:history"), Action::CmdHistory);
        assert_eq!(parse_action("cmd:stream"), Action::CmdStream);
        assert_eq!(parse_action("cmd:tool"), Action::CmdTool);
        assert_eq!(parse_action("cmd:forbidden"), Action::CmdForbidden);
        assert_eq!(parse_action("chat:reply"), Action::ChatReply);
        assert_eq!(parse_action("chat:takeover"), Action::ChatTakeover);
        assert_eq!(parse_action("slot-input-toolbar"), Action::Slot("slot-input-toolbar".into()));
        assert_eq!(parse_action("nope"), Action::Unknown("nope".into()));
        assert_eq!(parse_action("cmd:"), Action::Unknown("cmd:".into()));
    }

    #[test]
    fn a_slot_request_is_parsed_with_its_context() {
        let request = parse_request(&map(json!({"slotRequest": {"id": "cmd:ping", "token": 5, "context": {"sessionId": "s1"}}}))).unwrap();
        assert_eq!(request.action, Action::CmdPing);
        assert_eq!(request.token, 5);
        assert_eq!(request.context["sessionId"], "s1");
    }

    #[test]
    fn requests_without_a_numeric_token_are_ignored_and_a_missing_id_is_unknown() {
        assert_eq!(parse_request(&map(json!({}))), None);
        assert_eq!(parse_request(&map(json!({"slotRequest": {"id": "cmd:ping"}}))), None);
        assert_eq!(parse_request(&map(json!({"slotRequest": {"id": "cmd:ping", "token": "7"}}))), None);
        let request = parse_request(&map(json!({"slotRequest": {"token": 3}}))).unwrap();
        assert!(matches!(request.action, Action::Unknown(_)));
        // The old importRequest format is not part of this plugin.
        assert_eq!(parse_request(&map(json!({"importRequest": 9}))), None);
    }

    #[test]
    fn a_request_is_handled_once_and_only_while_fresh() {
        assert!(should_handle(1_000, None, 1_500));
        assert!(!should_handle(1_000, Some(1_000), 1_500), "same token twice");
        assert!(should_handle(1_000, Some(999), 1_500));
        assert!(!should_handle(1_000, None, 1_000 + FRESH_MS + 1), "stale");
        assert!(should_handle(1_000, None, 1_000 + FRESH_MS), "boundary is still fresh");
        assert!(should_handle(5_000, None, 1_000), "a token in the future is fresh");
    }

    #[test]
    fn takeover_replies_to_the_prefix_and_trims() {
        assert_eq!(takeover_decision("@test hello"), Takeover::Reply("hello"));
        assert_eq!(takeover_decision("@test   spaced out  "), Takeover::Reply("spaced out"));
    }

    #[test]
    fn takeover_silent_word_claims_and_stays_silent() {
        assert_eq!(takeover_decision("@test silent"), Takeover::Silent);
        assert_eq!(takeover_decision("@test  silent "), Takeover::Silent);
        assert_eq!(takeover_decision("@test silently"), Takeover::Reply("silently"));
    }

    #[test]
    fn takeover_declines_everything_else() {
        for text in ["", "hello", "@testx hi", "test hi", "hi @test x", "@TEST x", "@test", "@test ", "@test    "] {
            assert_eq!(takeover_decision(text), Takeover::Decline, "{text:?}");
        }
    }

    #[test]
    fn message_text_reads_text_content_strings_and_blocks() {
        assert_eq!(message_text(&json!({"text": "a"})), "a");
        assert_eq!(message_text(&json!({"content": "b"})), "b");
        assert_eq!(message_text(&json!({"content": [{"type": "text", "text": "c"}, {"type": "image"}, {"text": "d"}]})), "cd");
        assert_eq!(message_text(&json!({})), "");
    }

    #[test]
    fn counting_separates_user_model_and_plugin_messages() {
        let messages = vec![
            json!({"role": "user", "content": "hi"}),
            json!({"role": "assistant", "content": "hello"}),
            json!({"role": "assistant", "content": "from plugin", "source": "test"}),
            json!({"role": "tool"}),
        ];
        assert_eq!(count_roles(&messages), (1, 1, 1));
        assert!(summary(&messages).contains("4 messages"));
        assert!(summary(&messages).contains("1 from plugins"));
    }

    #[test]
    fn observe_answers_only_the_latest_trigger_and_never_itself() {
        let ask = json!({"role": "user", "content": "@test stats please"});
        assert!(observe_reply(&[ask.clone()]).is_some());
        // The model's answer after the question does not block ours.
        assert!(observe_reply(&[ask.clone(), json!({"role": "assistant", "content": "ok"})]).is_some());
        // Already answered by this plugin: do not answer again (loop protection).
        let own = json!({"role": "assistant", "content": "x", "source": "test"});
        assert_eq!(observe_reply(&[ask.clone(), own.clone()]), None);
        // Our own message containing the trigger is never answered.
        let echo = json!({"role": "assistant", "content": "@test stats", "source": "test"});
        assert_eq!(observe_reply(&[echo]), None);
        // The trigger in an older message does not count.
        let older = vec![ask, json!({"role": "assistant", "content": "ok"}), json!({"role": "user", "content": "thanks"})];
        assert_eq!(observe_reply(&older), None);
        assert_eq!(observe_reply(&[]), None);
    }

    #[test]
    fn another_plugins_message_does_not_stop_us_from_answering() {
        let messages = vec![
            json!({"role": "user", "content": "@test stats"}),
            json!({"role": "assistant", "content": "x", "source": "other-plugin"}),
        ];
        assert!(observe_reply(&messages).is_some());
    }

    #[test]
    fn chunks_never_split_a_character_and_cover_the_text() {
        let text = "你好，世界！hello";
        let pieces = chunks(text, 4);
        assert_eq!(pieces.concat(), text);
        assert!(pieces.iter().all(|p| p.chars().count() <= 4));
        assert_eq!(chunks("", 4), Vec::<String>::new());
        assert_eq!(chunks("ab", 0), vec!["a".to_string(), "b".to_string()], "size 0 is treated as 1");
    }

    #[test]
    fn tool_records_have_the_shape_the_host_expects() {
        let record = tool_record("t", json!({"a": 1}), json!("ok"));
        assert_eq!(record["name"], "t");
        assert_eq!(record["success"], true);
        assert_eq!(record["input"]["a"], 1);
    }
}
