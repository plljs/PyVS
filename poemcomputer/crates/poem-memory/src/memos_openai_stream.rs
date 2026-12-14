//! Incremental SSE framing and OpenAI chat stream semantics for native MemOS.
use serde_json::Value;
const LIMIT: usize = 1024 * 1024;
#[derive(Default)]
pub struct SseDecoder {
    pending: Vec<u8>,
    data: Vec<String>,
    event_bytes: usize,
}
impl SseDecoder {
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<String>, String> {
        let mut events = Vec::new();
        for byte in bytes {
            if *byte == b'\n' {
                let line = std::mem::take(&mut self.pending);
                let line = std::str::from_utf8(&line)
                    .map_err(|_| "SSE line is not UTF-8")?
                    .trim_end_matches('\r');
                if line.is_empty() {
                    if !self.data.is_empty() {
                        events.push(self.data.join("\n"));
                        self.data.clear();
                    }
                    self.event_bytes = 0;
                } else if let Some(value) = line.strip_prefix("data:") {
                    let value = value.strip_prefix(' ').unwrap_or(value);
                    self.event_bytes += value.len() + 1;
                    if self.event_bytes > LIMIT {
                        return Err("SSE event exceeds 1 MiB".into());
                    }
                    self.data.push(value.into());
                }
            } else {
                if self.pending.len() >= LIMIT {
                    return Err("SSE line exceeds 1 MiB".into());
                }
                self.pending.push(*byte);
            }
        }
        Ok(events)
    }
    pub fn end(&self) -> Result<(), String> {
        if !self.pending.is_empty() || !self.data.is_empty() {
            Err("SSE ended inside an event".into())
        } else {
            Ok(())
        }
    }
}
pub struct ChatStream {
    remove_thinking: bool,
    reasoning_open: bool,
    done: bool,
    choice_finished: bool,
}
impl ChatStream {
    pub fn new(remove_thinking: bool) -> Self {
        Self {
            remove_thinking,
            reasoning_open: false,
            done: false,
            choice_finished: false,
        }
    }
    pub fn done(&self) -> bool {
        self.done
    }
    pub fn push(&mut self, event: &str) -> Result<Vec<String>, String> {
        if self.done {
            return Err("OpenAI stream event after completion".into());
        }
        if event == "[DONE]" {
            self.done = true;
            return Ok(self.close());
        }
        let chunk: Value = serde_json::from_str(event).map_err(|_| "invalid OpenAI stream JSON")?;
        if chunk.get("error").is_some() {
            return Err("OpenAI stream returned a model error".into());
        }
        let choices = chunk["choices"]
            .as_array()
            .ok_or("OpenAI stream choices missing")?;
        let Some(choice) = choices.first() else {
            return Ok(Vec::new());
        };
        let finish = match choice.get("finish_reason") {
            None | Some(Value::Null) => None,
            Some(Value::String(value)) => Some(value.as_str()),
            _ => return Err("invalid OpenAI finish reason".into()),
        };
        if finish == Some("length") {
            return Err("OpenAI stream response truncated".into());
        }
        if matches!(finish, Some("tool_calls" | "function_call")) {
            return Err("MemOS streaming tools are unsupported".into());
        }
        let delta = choice["delta"]
            .as_object()
            .ok_or("OpenAI stream delta missing")?;
        if delta
            .get("tool_calls")
            .is_some_and(|value| !value.is_null())
            || delta
                .get("function_call")
                .is_some_and(|value| !value.is_null())
        {
            return Err("MemOS streaming tools are unsupported".into());
        }
        let text = |key: &str| -> Result<&str, String> {
            match delta.get(key) {
                None | Some(Value::Null) => Ok(""),
                Some(Value::String(value)) => Ok(value),
                _ => Err(format!("OpenAI stream {key} must be text")),
            }
        };
        let thinking = text("reasoning_content")?;
        let content = text("content")?;
        if self.choice_finished && (!thinking.is_empty() || !content.is_empty()) {
            return Err("OpenAI content after finish reason".into());
        }
        let mut output = Vec::new();
        if !thinking.is_empty() && !self.remove_thinking {
            if !self.reasoning_open {
                output.push("<think>".into());
                self.reasoning_open = true;
            }
            output.push(thinking.into());
        }
        if !content.is_empty() {
            output.extend(self.close());
            output.push(content.into());
        }
        if finish.is_some() {
            self.choice_finished = true;
            output.extend(self.close());
        }
        Ok(output)
    }
    fn close(&mut self) -> Vec<String> {
        if self.reasoning_open {
            self.reasoning_open = false;
            vec!["</think>".into()]
        } else {
            Vec::new()
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn arbitrary_byte_splits_preserve_sse_unicode_and_multiline() {
        let payload = ":heartbeat\r\ndata: 中文😀\r\ndata: second\r\n\r\ndata: [DONE]\n\n";
        for size in 1..=payload.len() {
            let mut decoder = SseDecoder::default();
            let mut result = Vec::new();
            for chunk in payload.as_bytes().chunks(size) {
                result.extend(decoder.feed(chunk).unwrap());
            }
            decoder.end().unwrap();
            assert_eq!(result, vec!["中文😀\nsecond", "[DONE]"]);
        }
    }
    #[test]
    fn reasoning_hidden_or_balanced_and_completion_explicit() {
        for remove in [false, true] {
            let mut state = ChatStream::new(remove);
            let mut output = Vec::new();
            for chunk in [
                json!({"choices":[{"delta":{"reasoning_content":"思考"},"finish_reason":null}]}),
                json!({"choices":[{"delta":{"content":"回答"},"finish_reason":"stop"}]}),
                json!({"choices":[],"usage":{"total_tokens":12}}),
            ] {
                output.extend(state.push(&chunk.to_string()).unwrap());
            }
            assert!(!state.done());
            output.extend(state.push("[DONE]").unwrap());
            assert_eq!(
                output.join(""),
                if remove {
                    "回答"
                } else {
                    "<think>思考</think>回答"
                }
            );
            assert!(state.push("[DONE]").is_err());
        }
    }
    #[test]
    fn malformed_truncated_and_unbounded_events_fail() {
        let mut decoder = SseDecoder::default();
        assert!(decoder.feed(&vec![b'x'; LIMIT + 1]).is_err());
        let mut decoder = SseDecoder::default();
        decoder.feed(b"data: unfinished").unwrap();
        assert!(decoder.end().is_err());
        for chunk in [
            json!({"error":"failed"}),
            json!({"choices":[{"delta":{},"finish_reason":"length"}]}),
            json!({"choices":[{"delta":{"content":7}}]}),
            json!({"choices":[{"delta":{"tool_calls":[]}}]}),
        ] {
            assert!(ChatStream::new(false).push(&chunk.to_string()).is_err());
        }
    }
}
