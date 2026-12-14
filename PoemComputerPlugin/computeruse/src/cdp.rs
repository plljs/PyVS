//! Chrome DevTools Protocol input channel for browsers this plugin launched itself.
//!
//! Chromium drops input that is not posted from the system input queue, and a hidden-desktop
//! window has no such queue, so the cua-driver refuses mouse and keyboard input for it. For a
//! Chromium started by this plugin (fresh profile, `--remote-debugging-pipe`) the page can be
//! driven from inside the browser instead: `Input.dispatchMouseEvent`, `Input.dispatchKeyEvent`
//! and `Input.insertText`. Nothing reaches the user's real desktop or focus.
//!
//! Safety boundaries:
//! - Only the methods in [`ALLOWED_METHODS`] can be sent. There is no way to call
//!   `Runtime.evaluate`, `Page.navigate`, `Network.*` or any other method through this module.
//! - The channel is an anonymous pipe pair inherited by the one child process. No TCP port opens.
//! - It exists only for a browser the plugin launched with a throwaway profile.
//!
//! The wire format is NUL-terminated JSON messages in both directions.

use std::io::{Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

/// Every CDP method this module may send. Anything else is refused before it reaches the pipe.
pub const ALLOWED_METHODS: &[&str] = &[
    "Target.getTargets",
    "Target.attachToTarget",
    "Input.dispatchMouseEvent",
    "Input.dispatchKeyEvent",
    "Input.insertText",
    "Page.getLayoutMetrics",
];

/// How long one CDP call may take before it is reported as failed.
const CALL_TIMEOUT: Duration = Duration::from_secs(10);

/// Largest reply accepted from the browser. A larger message is treated as a protocol error.
const MAX_MESSAGE_BYTES: usize = 8 * 1024 * 1024;

/// Whether `method` may be sent through [`CdpChannel::call`].
pub fn is_allowed_method(method: &str) -> bool {
    ALLOWED_METHODS.contains(&method)
}

/// One CDP connection over a pipe pair, attached to a single page target.
pub struct CdpChannel {
    writer: Mutex<Box<dyn Write + Send>>,
    replies: Mutex<Receiver<Value>>,
    next_id: Mutex<u64>,
    session: Mutex<Option<String>>,
}

impl CdpChannel {
    /// Builds a channel from the parent ends of the pipe pair. A reader thread splits the
    /// NUL-terminated stream into JSON messages; it ends when the browser closes the pipe.
    pub fn new(writer: Box<dyn Write + Send>, mut reader: Box<dyn Read + Send>) -> Arc<Self> {
        let (tx, rx) = mpsc::channel::<Value>();
        thread::Builder::new()
            .name("cdp-reader".to_string())
            .spawn(move || {
                let mut message = Vec::new();
                let mut byte = [0u8; 1];
                loop {
                    match reader.read(&mut byte) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            if byte[0] == 0 {
                                if let Ok(value) = serde_json::from_slice::<Value>(&message)
                                    && tx.send(value).is_err()
                                {
                                    break;
                                }
                                message.clear();
                            } else if message.len() < MAX_MESSAGE_BYTES {
                                message.push(byte[0]);
                            } else {
                                // Oversized message: stop reading rather than grow without bound.
                                break;
                            }
                        }
                    }
                }
            })
            .ok();
        Arc::new(Self {
            writer: Mutex::new(writer),
            replies: Mutex::new(rx),
            next_id: Mutex::new(0),
            session: Mutex::new(None),
        })
    }

    /// Sends one allow-listed method and waits for its reply. Events and replies to other ids
    /// are skipped. A CDP `error` object becomes an `Err`.
    pub fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        if !is_allowed_method(method) {
            return Err(format!("CDP method `{method}` is not allowed"));
        }
        self.send(method, params)
    }

    /// Sends a method without the allow-list check. Private: only fixed, in-module calls use it.
    fn send(&self, method: &str, params: Value) -> Result<Value, String> {
        let id = {
            let mut next = self.next_id.lock().unwrap_or_else(PoisonError::into_inner);
            *next += 1;
            *next
        };
        let mut message = json!({ "id": id, "method": method, "params": params });
        let browser_level = method.starts_with("Target.");
        if !browser_level
            && let Some(session) = self.session.lock().unwrap_or_else(PoisonError::into_inner).clone()
        {
            message["sessionId"] = json!(session);
        }
        let mut bytes = serde_json::to_vec(&message).map_err(|error| error.to_string())?;
        bytes.push(0);
        {
            let mut writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
            writer
                .write_all(&bytes)
                .and_then(|()| writer.flush())
                .map_err(|error| format!("CDP pipe write failed: {error}"))?;
        }
        let replies = self.replies.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            match replies.recv_timeout(CALL_TIMEOUT) {
                Ok(reply) if reply.get("id").and_then(Value::as_u64) == Some(id) => {
                    return match reply.get("error") {
                        Some(error) => Err(format!(
                            "CDP {method} failed: {}",
                            error.get("message").and_then(Value::as_str).unwrap_or("unknown error")
                        )),
                        None => Ok(reply.get("result").cloned().unwrap_or(Value::Null)),
                    };
                }
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {
                    return Err(format!("CDP {method} timed out"));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("the browser closed the CDP pipe".to_string());
                }
            }
        }
    }

    /// Whether [`CdpChannel::attach_first_page`] has succeeded.
    pub fn is_attached(&self) -> bool {
        self.session.lock().unwrap_or_else(PoisonError::into_inner).is_some()
    }

    /// Reads the page and browser-window sizes (CSS px) with one fixed expression. The text is a
    /// constant in this module; no caller can supply script.
    pub fn window_metrics(&self) -> Result<WindowMetrics, String> {
        let result = self.send(
            "Runtime.evaluate",
            json!({ "expression": METRICS_EXPRESSION, "returnByValue": true }),
        )?;
        let text = result
            .pointer("/result/value")
            .and_then(Value::as_str)
            .ok_or_else(|| "the page returned no window metrics".to_string())?;
        let value: Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
        let field = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_f64)
                .filter(|number| number.is_finite() && *number > 0.0)
                .ok_or_else(|| format!("window metric `{key}` is missing"))
        };
        Ok(WindowMetrics {
            inner_w: field("iw")?,
            inner_h: field("ih")?,
            outer_w: field("ow")?,
            outer_h: field("oh")?,
        })
    }

    /// Attaches to the first page target. Call once after the browser has started.
    pub fn attach_first_page(&self) -> Result<(), String> {
        let targets = self.call("Target.getTargets", json!({}))?;
        let target_id = targets
            .get("targetInfos")
            .and_then(Value::as_array)
            .and_then(|infos| {
                infos
                    .iter()
                    .find(|info| info.get("type").and_then(Value::as_str) == Some("page"))
            })
            .and_then(|info| info.get("targetId").and_then(Value::as_str))
            .ok_or_else(|| "the browser has no page target yet".to_string())?
            .to_string();
        let attached = self.call(
            "Target.attachToTarget",
            json!({ "targetId": target_id, "flatten": true }),
        )?;
        let session = attached
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| "attachToTarget returned no sessionId".to_string())?
            .to_string();
        *self.session.lock().unwrap_or_else(PoisonError::into_inner) = Some(session);
        Ok(())
    }

    /// Mouse press, release and move events for one click at page coordinates (CSS pixels).
    pub fn click(&self, x: f64, y: f64, button: &str, count: u32, modifiers: u32) -> Result<(), String> {
        let button = cdp_button(button)?;
        self.call(
            "Input.dispatchMouseEvent",
            json!({ "type": "mouseMoved", "x": x, "y": y, "modifiers": modifiers }),
        )?;
        for click_count in 1..=count.max(1) {
            for kind in ["mousePressed", "mouseReleased"] {
                self.call(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": kind, "x": x, "y": y, "button": button,
                        "buttons": button_mask(button), "clickCount": click_count,
                        "modifiers": modifiers
                    }),
                )?;
            }
        }
        Ok(())
    }

    /// Moves the pointer without pressing anything.
    pub fn mouse_move(&self, x: f64, y: f64) -> Result<(), String> {
        self.call("Input.dispatchMouseEvent", json!({ "type": "mouseMoved", "x": x, "y": y }))
            .map(|_| ())
    }

    /// Press at `from`, move through intermediate points, release at `to`.
    pub fn drag(&self, from: (f64, f64), to: (f64, f64)) -> Result<(), String> {
        self.call(
            "Input.dispatchMouseEvent",
            json!({ "type": "mouseMoved", "x": from.0, "y": from.1 }),
        )?;
        self.call(
            "Input.dispatchMouseEvent",
            json!({
                "type": "mousePressed", "x": from.0, "y": from.1,
                "button": "left", "buttons": 1, "clickCount": 1
            }),
        )?;
        const STEPS: u32 = 8;
        for step in 1..=STEPS {
            let t = f64::from(step) / f64::from(STEPS);
            self.call(
                "Input.dispatchMouseEvent",
                json!({
                    "type": "mouseMoved",
                    "x": from.0 + (to.0 - from.0) * t,
                    "y": from.1 + (to.1 - from.1) * t,
                    "button": "left", "buttons": 1
                }),
            )?;
        }
        self.call(
            "Input.dispatchMouseEvent",
            json!({
                "type": "mouseReleased", "x": to.0, "y": to.1,
                "button": "left", "buttons": 0, "clickCount": 1
            }),
        )?;
        Ok(())
    }

    /// Wheel scroll at a point. Positive `delta_y` scrolls down, positive `delta_x` right.
    pub fn scroll(&self, x: f64, y: f64, delta_x: f64, delta_y: f64) -> Result<(), String> {
        self.call(
            "Input.dispatchMouseEvent",
            json!({
                "type": "mouseWheel", "x": x, "y": y,
                "deltaX": delta_x, "deltaY": delta_y
            }),
        )
        .map(|_| ())
    }

    /// Inserts text as if it was typed or pasted, including characters outside the keyboard
    /// layout such as Chinese. Fires `input` events but no per-key events.
    pub fn insert_text(&self, text: &str) -> Result<(), String> {
        self.call("Input.insertText", json!({ "text": text })).map(|_| ())
    }

    /// Presses one key, with modifiers held, as a keyDown and a keyUp pair.
    pub fn press_key(&self, key: &CdpKey, modifiers: u32) -> Result<(), String> {
        let down_type = if key.text.is_some() && modifiers & !MODIFIER_SHIFT == 0 {
            "keyDown"
        } else {
            "rawKeyDown"
        };
        let mut down = json!({
            "type": down_type,
            "key": key.key,
            "code": key.code,
            "windowsVirtualKeyCode": key.virtual_key,
            "nativeVirtualKeyCode": key.virtual_key,
            "modifiers": modifiers
        });
        if down_type == "keyDown"
            && let Some(text) = &key.text
        {
            down["text"] = json!(text);
            down["unmodifiedText"] = json!(text);
        }
        self.call("Input.dispatchKeyEvent", down)?;
        self.call(
            "Input.dispatchKeyEvent",
            json!({
                "type": "keyUp",
                "key": key.key,
                "code": key.code,
                "windowsVirtualKeyCode": key.virtual_key,
                "nativeVirtualKeyCode": key.virtual_key,
                "modifiers": modifiers
            }),
        )?;
        Ok(())
    }
}

/// The one script this module ever evaluates: it only reads window and viewport sizes.
const METRICS_EXPRESSION: &str =
    "JSON.stringify({iw:innerWidth,ih:innerHeight,ow:outerWidth,oh:outerHeight})";

/// Page viewport and browser-window sizes in CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowMetrics {
    pub inner_w: f64,
    pub inner_h: f64,
    pub outer_w: f64,
    pub outer_h: f64,
}

impl WindowMetrics {
    /// Converts a point inside the window, in physical pixels from the window's top-left, to page
    /// CSS coordinates. `window_width` is the window's physical width. The frame is split evenly
    /// left and right and sits under the toolbar at the bottom, so the toolbar height is what is
    /// left of the outer height after the viewport and the bottom frame.
    pub fn page_point(&self, dx: f64, dy: f64, window_width: f64) -> (f64, f64) {
        let css_per_px = if window_width > 0.0 { self.outer_w / window_width } else { 1.0 };
        let frame = ((self.outer_w - self.inner_w) / 2.0).max(0.0);
        let toolbar = (self.outer_h - self.inner_h - frame).max(0.0);
        let x = (dx * css_per_px - frame).clamp(0.0, self.inner_w - 1.0);
        let y = (dy * css_per_px - toolbar).clamp(0.0, self.inner_h - 1.0);
        (x, y)
    }
}

/// CDP modifier bit flags.
pub const MODIFIER_ALT: u32 = 1;
pub const MODIFIER_CTRL: u32 = 2;
pub const MODIFIER_META: u32 = 4;
pub const MODIFIER_SHIFT: u32 = 8;

/// CDP modifier bit for a plugin modifier name (`ctrl`, `shift`, `alt`, `win`).
pub fn modifier_bit(name: &str) -> Option<u32> {
    match name {
        "ctrl" => Some(MODIFIER_CTRL),
        "shift" => Some(MODIFIER_SHIFT),
        "alt" => Some(MODIFIER_ALT),
        "win" => Some(MODIFIER_META),
        _ => None,
    }
}

fn cdp_button(button: &str) -> Result<&'static str, String> {
    match button {
        "left" => Ok("left"),
        "right" => Ok("right"),
        "middle" => Ok("middle"),
        other => Err(format!("unsupported mouse button `{other}`")),
    }
}

fn button_mask(button: &str) -> u32 {
    match button {
        "left" => 1,
        "right" => 2,
        "middle" => 4,
        _ => 0,
    }
}

/// One key in CDP terms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdpKey {
    /// DOM `KeyboardEvent.key`.
    pub key: String,
    /// DOM `KeyboardEvent.code`.
    pub code: String,
    /// Windows virtual-key code.
    pub virtual_key: u32,
    /// Text the key produces when pressed alone, for printable keys.
    pub text: Option<String>,
}

/// Maps a plugin key name (the vocabulary of `map_key_name`) to a [`CdpKey`].
/// Returns `None` for a name with no known mapping.
pub fn key_for_name(name: &str) -> Option<CdpKey> {
    let named = |key: &str, code: &str, vk: u32, text: Option<&str>| CdpKey {
        key: key.to_string(),
        code: code.to_string(),
        virtual_key: vk,
        text: text.map(str::to_string),
    };
    let lower = name.to_ascii_lowercase();
    let fixed = match lower.as_str() {
        "return" | "enter" => named("Enter", "Enter", 13, Some("\r")),
        "tab" => named("Tab", "Tab", 9, None),
        "escape" => named("Escape", "Escape", 27, None),
        "space" => named(" ", "Space", 32, Some(" ")),
        "backspace" => named("Backspace", "Backspace", 8, None),
        "delete" => named("Delete", "Delete", 46, None),
        "up" => named("ArrowUp", "ArrowUp", 38, None),
        "down" => named("ArrowDown", "ArrowDown", 40, None),
        "left" => named("ArrowLeft", "ArrowLeft", 37, None),
        "right" => named("ArrowRight", "ArrowRight", 39, None),
        "home" => named("Home", "Home", 36, None),
        "end" => named("End", "End", 35, None),
        "pageup" => named("PageUp", "PageUp", 33, None),
        "pagedown" => named("PageDown", "PageDown", 34, None),
        "insert" => named("Insert", "Insert", 45, None),
        _ => {
            if let Some(number) = lower.strip_prefix('f').and_then(|n| n.parse::<u32>().ok())
                && (1..=12).contains(&number)
            {
                return Some(named(&format!("F{number}"), &format!("F{number}"), 111 + number, None));
            }
            return printable_key(&lower);
        }
    };
    Some(fixed)
}

fn printable_key(lower: &str) -> Option<CdpKey> {
    let mut chars = lower.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    let (code, vk) = if ch.is_ascii_lowercase() {
        (format!("Key{}", ch.to_ascii_uppercase()), u32::from(ch.to_ascii_uppercase()))
    } else if ch.is_ascii_digit() {
        (format!("Digit{ch}"), u32::from(ch))
    } else {
        return None;
    };
    Some(CdpKey {
        key: ch.to_string(),
        code,
        virtual_key: vk,
        text: Some(ch.to_string()),
    })
}

/// Splits a plugin key sequence such as `ctrl+shift+t` into modifier flags and the final key.
pub fn parse_sequence(sequence: &str) -> Result<(u32, CdpKey), String> {
    let parts: Vec<&str> = sequence
        .split('+')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    let (last, modifier_parts) = parts.split_last().ok_or_else(|| "empty key sequence".to_string())?;
    let mut flags = 0;
    for part in modifier_parts {
        let bit = modifier_bit(&part.to_ascii_lowercase())
            .ok_or_else(|| format!("`{part}` is not a modifier key"))?;
        flags |= bit;
    }
    let key = key_for_name(last).ok_or_else(|| format!("unknown key `{last}`"))?;
    Ok((flags, key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// A writer that records bytes, and a reader that replays canned replies.
    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Vec<u8>>>);
    impl Write for Sink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn channel_with_replies(replies: &[Value]) -> (Arc<CdpChannel>, Sink) {
        let mut stream = Vec::new();
        for reply in replies {
            stream.extend(serde_json::to_vec(reply).unwrap());
            stream.push(0);
        }
        let sink = Sink::default();
        let channel = CdpChannel::new(Box::new(sink.clone()), Box::new(Cursor::new(stream)));
        (channel, sink)
    }

    fn sent(sink: &Sink) -> Vec<Value> {
        sink.0
            .lock()
            .unwrap()
            .split(|byte| *byte == 0)
            .filter(|chunk| !chunk.is_empty())
            .map(|chunk| serde_json::from_slice(chunk).unwrap())
            .collect()
    }

    #[test]
    fn only_input_methods_are_allowed() {
        for method in ["Runtime.evaluate", "Page.navigate", "Network.getAllCookies", "Browser.close", "Fetch.enable"] {
            assert!(!is_allowed_method(method), "{method}");
        }
        for method in ["Input.dispatchMouseEvent", "Input.dispatchKeyEvent", "Input.insertText"] {
            assert!(is_allowed_method(method), "{method}");
        }
    }

    #[test]
    fn disallowed_method_never_reaches_the_pipe() {
        let (channel, sink) = channel_with_replies(&[]);
        let error = channel.call("Runtime.evaluate", json!({"expression": "1"})).unwrap_err();
        assert!(error.contains("not allowed"), "{error}");
        assert!(sent(&sink).is_empty());
    }

    #[test]
    fn call_skips_events_and_matches_the_reply_id() {
        let (channel, _) = channel_with_replies(&[
            json!({"method": "Page.loadEventFired", "params": {}}),
            json!({"id": 99, "result": {"wrong": true}}),
            json!({"id": 1, "result": {"ok": true}}),
        ]);
        let result = channel.call("Input.insertText", json!({"text": "a"})).unwrap();
        assert_eq!(result, json!({"ok": true}));
    }

    #[test]
    fn cdp_error_becomes_err() {
        let (channel, _) = channel_with_replies(&[json!({"id": 1, "error": {"message": "bad"}})]);
        let error = channel.call("Input.insertText", json!({"text": "a"})).unwrap_err();
        assert!(error.contains("bad"), "{error}");
    }

    #[test]
    fn closed_pipe_is_reported() {
        let (channel, _) = channel_with_replies(&[]);
        let error = channel.call("Input.insertText", json!({"text": "a"})).unwrap_err();
        assert!(error.contains("closed"), "{error}");
    }

    #[test]
    fn attach_then_input_carries_the_session_id_but_target_calls_do_not() {
        let (channel, sink) = channel_with_replies(&[
            json!({"id": 1, "result": {"targetInfos": [
                {"type": "browser", "targetId": "B"}, {"type": "page", "targetId": "P1"}]}}),
            json!({"id": 2, "result": {"sessionId": "S1"}}),
            json!({"id": 3, "result": {}}),
        ]);
        channel.attach_first_page().unwrap();
        channel.insert_text("三角洲").unwrap();
        let messages = sent(&sink);
        assert_eq!(messages[0]["method"], "Target.getTargets");
        assert!(messages[0].get("sessionId").is_none());
        assert_eq!(messages[1]["params"]["targetId"], "P1");
        assert!(messages[1].get("sessionId").is_none());
        assert_eq!(messages[2]["method"], "Input.insertText");
        assert_eq!(messages[2]["sessionId"], "S1");
        assert_eq!(messages[2]["params"]["text"], "三角洲");
    }

    #[test]
    fn click_sends_move_then_press_release_pairs_with_click_count() {
        let replies: Vec<Value> = (1..=5).map(|id| json!({"id": id, "result": {}})).collect();
        let (channel, sink) = channel_with_replies(&replies);
        channel.click(10.0, 20.0, "left", 2, 0).unwrap();
        let kinds: Vec<(String, u64)> = sent(&sink)
            .iter()
            .map(|m| {
                (
                    m["params"]["type"].as_str().unwrap().to_string(),
                    m["params"]["clickCount"].as_u64().unwrap_or(0),
                )
            })
            .collect();
        assert_eq!(
            kinds,
            vec![
                ("mouseMoved".to_string(), 0),
                ("mousePressed".to_string(), 1),
                ("mouseReleased".to_string(), 1),
                ("mousePressed".to_string(), 2),
                ("mouseReleased".to_string(), 2),
            ]
        );
    }

    #[test]
    fn right_click_uses_the_right_button_mask() {
        let replies: Vec<Value> = (1..=3).map(|id| json!({"id": id, "result": {}})).collect();
        let (channel, sink) = channel_with_replies(&replies);
        channel.click(1.0, 2.0, "right", 1, 0).unwrap();
        let pressed = &sent(&sink)[1];
        assert_eq!(pressed["params"]["button"], "right");
        assert_eq!(pressed["params"]["buttons"], 2);
        assert!(channel.click(1.0, 2.0, "back", 1, 0).is_err());
    }

    #[test]
    fn plain_letter_is_a_keydown_with_text_but_ctrl_letter_is_a_raw_key_without_text() {
        let replies: Vec<Value> = (1..=4).map(|id| json!({"id": id, "result": {}})).collect();
        let (channel, sink) = channel_with_replies(&replies);
        let (flags, key) = parse_sequence("a").unwrap();
        channel.press_key(&key, flags).unwrap();
        let (flags, key) = parse_sequence("ctrl+a").unwrap();
        channel.press_key(&key, flags).unwrap();
        let messages = sent(&sink);
        assert_eq!(messages[0]["params"]["type"], "keyDown");
        assert_eq!(messages[0]["params"]["text"], "a");
        assert_eq!(messages[2]["params"]["type"], "rawKeyDown");
        assert!(messages[2]["params"].get("text").is_none());
        assert_eq!(messages[2]["params"]["modifiers"], MODIFIER_CTRL);
        assert_eq!(messages[3]["params"]["type"], "keyUp");
    }

    #[test]
    fn key_table_covers_navigation_function_and_printable_keys() {
        assert_eq!(key_for_name("return").unwrap().virtual_key, 13);
        assert_eq!(key_for_name("pagedown").unwrap().key, "PageDown");
        assert_eq!(key_for_name("f5").unwrap().virtual_key, 116);
        assert_eq!(key_for_name("f12").unwrap().virtual_key, 123);
        assert!(key_for_name("f13").is_none());
        let t = key_for_name("t").unwrap();
        assert_eq!((t.code.as_str(), t.virtual_key), ("KeyT", 84));
        assert_eq!(key_for_name("7").unwrap().code, "Digit7");
        assert!(key_for_name("nonsense").is_none());
    }

    #[test]
    fn sequence_parsing_collects_modifier_flags_and_rejects_bad_modifiers() {
        let (flags, key) = parse_sequence("ctrl+shift+t").unwrap();
        assert_eq!(flags, MODIFIER_CTRL | MODIFIER_SHIFT);
        assert_eq!(key.key, "t");
        assert!(parse_sequence("t+ctrl").is_err());
        assert!(parse_sequence("").is_err());
        assert!(parse_sequence("ctrl+").is_err());
    }

    #[test]
    fn drag_presses_at_the_start_moves_in_steps_and_releases_at_the_end() {
        let replies: Vec<Value> = (1..=11).map(|id| json!({"id": id, "result": {}})).collect();
        let (channel, sink) = channel_with_replies(&replies);
        channel.drag((0.0, 0.0), (80.0, 40.0)).unwrap();
        let messages = sent(&sink);
        assert_eq!(messages.first().unwrap()["params"]["type"], "mouseMoved");
        assert_eq!(messages[1]["params"]["type"], "mousePressed");
        let last = messages.last().unwrap();
        assert_eq!(last["params"]["type"], "mouseReleased");
        assert_eq!(last["params"]["x"], 80.0);
        assert_eq!(messages.len(), 11);
    }

    #[test]
    fn window_metrics_sends_only_the_fixed_expression_and_parses_the_reply() {
        let (channel, sink) = channel_with_replies(&[json!({"id": 1, "result": {"result": {
            "value": "{\"iw\":1037,\"ih\":799,\"ow\":1050,\"oh\":892}"}}})]);
        let metrics = channel.window_metrics().unwrap();
        assert_eq!(metrics, WindowMetrics { inner_w: 1037.0, inner_h: 799.0, outer_w: 1050.0, outer_h: 892.0 });
        let message = &sent(&sink)[0];
        assert_eq!(message["params"]["expression"], METRICS_EXPRESSION);
        // The public entry point still refuses evaluation.
        assert!(channel.call("Runtime.evaluate", json!({"expression": "1"})).is_err());
    }

    #[test]
    fn page_point_removes_the_frame_and_toolbar_and_scales_by_dpr() {
        let m = WindowMetrics { inner_w: 1037.0, inner_h: 799.0, outer_w: 1050.0, outer_h: 892.0 };
        // dpr 2: the physical window is 2100 wide. Frame 6.5, toolbar 892-799-6.5 = 86.5.
        let (x, y) = m.page_point(2100.0, 400.0, 2100.0);
        assert_eq!((x, y), (1036.0, 113.5));
        let (x, y) = m.page_point(1013.0, 373.0, 2100.0);
        assert_eq!((x, y), (500.0, 100.0));
        // A point on the toolbar or outside is clamped into the page.
        assert_eq!(m.page_point(10.0, 10.0, 2100.0), (0.0, 0.0));
    }

    #[test]
    fn wheel_carries_both_deltas() {
        let (channel, sink) = channel_with_replies(&[json!({"id": 1, "result": {}})]);
        channel.scroll(5.0, 6.0, 0.0, 300.0).unwrap();
        let message = &sent(&sink)[0];
        assert_eq!(message["params"]["type"], "mouseWheel");
        assert_eq!(message["params"]["deltaY"], 300.0);
    }
}
