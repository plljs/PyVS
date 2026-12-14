//! Server-initiated JSON-RPC requests on the Computer Use MCP stdio channel.
//!
//! The stdio loop normally only answers client requests. This module lets a tool worker send a
//! request (for example `elicitation/create`) to the client and wait for the answer:
//!
//! - Outgoing lines go through the loop's single writer thread, so JSON lines never interleave.
//! - An answer is a client message with `id` and `result`/`error` but no `method`. The loop hands
//!   it to [`ServerRequestHub::deliver_response`] before the `tools/call` busy gate, so an answer is
//!   never treated as a request and never refused as busy.
//! - Pending requests are keyed by our own `poem-cu-srv-` ids. Timeout and disconnect remove the
//!   entry, so nothing leaks.
//!
//! [`decide_untrusted_app_via_client`] builds the untrusted-app question on top of this and fails
//! closed: only an `accept` answer with `content.allow == true` approves.

use crate::computer_use_vdesk::UntrustedAppDecision;
use crate::jsonrpc::{
    McpJsonRpcId, McpJsonRpcWireNotification, McpJsonRpcWireRequest, McpJsonRpcWireResponse,
};
use crate::untrusted_app_prompt::{
    UNTRUSTED_APP_PROMPT_TIMEOUT, UntrustedAppPrompt, sanitize_for_display,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// MCP method for asking the client's user a question.
pub const ELICITATION_CREATE_METHOD: &str = "elicitation/create";
const CANCELLED_METHOD: &str = "notifications/cancelled";
const REQUEST_ID_PREFIX: &str = "poem-cu-srv-";

/// How long the client has to answer one elicitation. Kept below the approver's timeout so the
/// handler gives up (and the client dialog is cancelled) before the approver stops waiting.
pub const ELICITATION_TIMEOUT: Duration = Duration::from_secs(110);

const _: () = assert!(ELICITATION_TIMEOUT.as_secs() < UNTRUSTED_APP_PROMPT_TIMEOUT.as_secs());

/// Everything the stdio writer thread may emit. Serialized untagged, so each variant is exactly
/// one JSON-RPC object on one line.
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub(crate) enum OutboundMessage {
    Response(McpJsonRpcWireResponse),
    Request(McpJsonRpcWireRequest),
    Notification(McpJsonRpcWireNotification),
}

/// Why a server-initiated request did not produce a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerRequestError {
    /// No stdio loop is attached, so nothing can be sent.
    NotConnected,
    /// The writer thread stopped (stdout closed or failed).
    WriterStopped,
    /// No answer arrived in time. `request_id` names the abandoned request.
    Timeout { request_id: String },
    /// The loop ended while the request was waiting.
    Disconnected,
    /// The client answered with a JSON-RPC error.
    Rpc { code: i64, message: String },
    /// The answer has neither a usable `result` nor an `error`.
    Malformed,
}

impl std::fmt::Display for ServerRequestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotConnected => f.write_str("client connection is not active"),
            Self::WriterStopped => f.write_str("stdio writer stopped"),
            Self::Timeout { request_id } => {
                write!(f, "client did not answer request {request_id} in time")
            }
            Self::Disconnected => f.write_str("stdio loop ended before the client answered"),
            Self::Rpc { code, message } => write!(f, "client returned error {code}: {message}"),
            Self::Malformed => {
                f.write_str("client answer has neither a usable result nor an error")
            }
        }
    }
}

type ReplySender = mpsc::Sender<Result<Value, ServerRequestError>>;

#[derive(Default)]
struct HubState {
    outbound: Mutex<Option<SyncSender<OutboundMessage>>>,
    pending: Mutex<HashMap<String, ReplySender>>,
    next_id: AtomicU64,
    client_elicitation: AtomicBool,
    /// What the user already allowed in this process: lower-cased bundle id -> tier rank, plus flags.
    approved_apps: Mutex<HashMap<String, u8>>,
    approved_flags: Mutex<[bool; 3]>,
    /// When the last approval was given. The remembered approval expires after [`APPROVAL_TTL`].
    approved_at: Mutex<Option<std::time::Instant>>,
}

/// How long one approval is remembered. After this the user is asked again, so a grant given
/// long ago (possibly for another conversation) does not silently apply forever. The dialog and
/// the model-facing note state this duration, so change them together.
pub const APPROVAL_TTL: Duration = Duration::from_secs(30 * 60);

/// Shared handle between the stdio loop (which attaches its writer and delivers answers) and the
/// code that issues server requests. Cheap to clone.
#[derive(Clone, Default)]
pub struct ServerRequestHub {
    state: Arc<HubState>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

impl ServerRequestHub {
    pub fn new() -> Self {
        Self::default()
    }

    /// Routes outgoing messages to the loop's writer. The guard detaches the hub when dropped.
    pub(crate) fn attach(&self, outbound: SyncSender<OutboundMessage>) -> OutboundAttachment {
        *lock(&self.state.outbound) = Some(outbound);
        OutboundAttachment { hub: self.clone() }
    }

    /// Records whether the client declared `capabilities.elicitation` in its `initialize` params.
    pub(crate) fn record_initialize_params(&self, params: Option<&Value>) {
        let declared = params
            .and_then(|params| params.get("capabilities"))
            .and_then(|capabilities| capabilities.get("elicitation"))
            .is_some_and(|value| !value.is_null());
        self.state
            .client_elicitation
            .store(declared, Ordering::SeqCst);
    }

    /// True only when the client declared elicitation support in its latest `initialize`.
    pub fn client_supports_elicitation(&self) -> bool {
        self.state.client_elicitation.load(Ordering::SeqCst)
    }

    fn outbound(&self) -> Result<SyncSender<OutboundMessage>, ServerRequestError> {
        lock(&self.state.outbound)
            .clone()
            .ok_or(ServerRequestError::NotConnected)
    }

    fn forget(&self, request_id: &str) {
        lock(&self.state.pending).remove(request_id);
    }

    /// Sends a request to the client and waits up to `timeout` for the matching answer.
    pub fn send_request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, ServerRequestError> {
        let outbound = self.outbound()?;
        let request_id = format!(
            "{REQUEST_ID_PREFIX}{}",
            self.state.next_id.fetch_add(1, Ordering::Relaxed)
        );
        let (reply_tx, reply_rx) = mpsc::channel();
        // Register before sending, so an answer can never arrive before its entry exists.
        lock(&self.state.pending).insert(request_id.clone(), reply_tx);
        let request = McpJsonRpcWireRequest::new(
            McpJsonRpcId::String(request_id.clone()),
            method,
            Some(params),
        );
        if outbound.send(OutboundMessage::Request(request)).is_err() {
            self.forget(&request_id);
            return Err(ServerRequestError::WriterStopped);
        }
        match reply_rx.recv_timeout(timeout) {
            Ok(reply) => reply,
            Err(RecvTimeoutError::Timeout) => {
                self.forget(&request_id);
                Err(ServerRequestError::Timeout { request_id })
            }
            Err(RecvTimeoutError::Disconnected) => {
                self.forget(&request_id);
                Err(ServerRequestError::Disconnected)
            }
        }
    }

    /// Sends a JSON-RPC notification (no id, no answer expected).
    pub fn send_notification(
        &self,
        method: &str,
        params: Value,
    ) -> Result<(), ServerRequestError> {
        let outbound = self.outbound()?;
        let notification = McpJsonRpcWireNotification::new(method, Some(params));
        outbound
            .send(OutboundMessage::Notification(notification))
            .map_err(|_| ServerRequestError::WriterStopped)
    }

    /// Hands a client answer to the waiting request. Returns `false` and drops the message when no
    /// pending request has that id. Never panics.
    pub(crate) fn deliver_response(&self, response: McpJsonRpcWireResponse) -> bool {
        let request_id = match &response.id {
            McpJsonRpcId::String(id) => id.clone(),
            other => {
                tracing::debug!(
                    id = %other.as_stable_string(),
                    "dropping client answer with a non-string id"
                );
                return false;
            }
        };
        let Some(reply_tx) = lock(&self.state.pending).remove(&request_id) else {
            tracing::debug!(id = %request_id, "dropping client answer for unknown server request");
            return false;
        };
        let outcome = match (response.result, response.error) {
            (Some(result), None) => Ok(result),
            (None, Some(error)) => Err(ServerRequestError::Rpc {
                code: error.code,
                message: error.message,
            }),
            _ => Err(ServerRequestError::Malformed),
        };
        // The waiter may already have timed out, so a failed send is expected.
        let _ = reply_tx.send(outcome);
        true
    }
}

/// Detaches a hub from its stdio loop when the loop ends, so the writer thread can finish.
pub(crate) struct OutboundAttachment {
    hub: ServerRequestHub,
}

impl Drop for OutboundAttachment {
    fn drop(&mut self) {
        *lock(&self.hub.state.outbound) = None;
        // Dropping the reply senders wakes any waiter with `Disconnected`.
        lock(&self.hub.state.pending).clear();
    }
}

/// Asks the MCP client to approve one untrusted app launch with `elicitation/create`.
///
/// Fail closed: approves only for an `accept` answer whose `content.allow` is exactly `true`.
/// Decline, cancel, errors, timeouts, malformed answers, and clients that did not declare
/// `capabilities.elicitation` all deny. A timeout also sends `notifications/cancelled` so the
/// client can close its dialog.
pub fn decide_untrusted_app_via_client(
    hub: &ServerRequestHub,
    prompt: &UntrustedAppPrompt,
    timeout: Duration,
) -> UntrustedAppDecision {
    if !hub.client_supports_elicitation() {
        tracing::warn!(
            app = %prompt.app_name,
            "untrusted app launch denied: MCP client did not declare elicitation support"
        );
        return UntrustedAppDecision::Deny;
    }
    match hub.send_request(ELICITATION_CREATE_METHOD, elicitation_params(prompt), timeout) {
        Ok(result) if is_allow_answer(&result) => UntrustedAppDecision::Approve,
        Ok(_) => {
            tracing::info!(app = %prompt.app_name, "untrusted app launch declined by client");
            UntrustedAppDecision::Deny
        }
        Err(ServerRequestError::Timeout { request_id }) => {
            let _ = hub.send_notification(
                CANCELLED_METHOD,
                json!({
                    "requestId": request_id,
                    "reason": "approval timed out"
                }),
            );
            tracing::warn!(app = %prompt.app_name, "untrusted app approval timed out");
            UntrustedAppDecision::Deny
        }
        Err(error) => {
            tracing::warn!(app = %prompt.app_name, %error, "untrusted app approval failed");
            UntrustedAppDecision::Deny
        }
    }
}

fn is_allow_answer(result: &Value) -> bool {
    result.get("action").and_then(Value::as_str) == Some("accept")
        && result.pointer("/content/allow") == Some(&Value::Bool(true))
}

// ------------------------------------------------------------------------------------------
// App access (request_access) through the client's own dialog
// ------------------------------------------------------------------------------------------

/// Host callback for `request_access`: returns the permission response, or `None` when this
/// host cannot ask (the caller then falls back to the PowerShell dialog).
pub type AccessPromptHandler = Arc<dyn Fn(&Value) -> Option<Value> + Send + Sync>;

static ACCESS_HANDLER: Mutex<Option<AccessPromptHandler>> = Mutex::new(None);

/// Registers the process-wide `request_access` handler.
pub fn set_access_prompt_handler<F>(handler: F)
where
    F: Fn(&Value) -> Option<Value> + Send + Sync + 'static,
{
    *lock(&ACCESS_HANDLER) = Some(Arc::new(handler));
}

/// Asks through the registered handler. `None` means nobody could be asked.
pub fn ask_access(payload: &Value) -> Option<Value> {
    let handler = lock(&ACCESS_HANDLER).clone()?;
    handler(payload)
}

fn access_tier(proposed: &str) -> &'static str {
    match proposed {
        "read" => "read",
        "full" => "full",
        _ => "click",
    }
}

fn access_tier_text(tier: &str) -> &'static str {
    match tier {
        "read" => "仅截图 / screenshots only",
        "full" => "点击、输入、按键 / click, type, keys",
        _ => "点击、滚动、移动 / click, scroll, move",
    }
}

fn clean_text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(|text| sanitize_for_display(text.trim()))
        .unwrap_or_default()
}

/// `(bundleId, displayName, tier)` of every requested app that policy allows.
fn requested_access_apps(payload: &Value) -> Vec<(String, String, &'static str)> {
    let denied: Vec<String> = payload
        .get("policyDenied")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|entry| [clean_text(entry, "bundleId"), clean_text(entry, "displayName")])
        .map(|name| name.to_ascii_lowercase())
        .filter(|name| !name.is_empty())
        .collect();
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for app in payload.get("apps").and_then(Value::as_array).into_iter().flatten() {
        let resolved = app.get("resolved").filter(|value| value.is_object());
        let bundle = resolved
            .map(|r| clean_text(r, "bundleId"))
            .filter(|s| !s.is_empty())
            .or_else(|| Some(clean_text(app, "bundleId")).filter(|s| !s.is_empty()))
            .or_else(|| Some(clean_text(app, "requestedName")).filter(|s| !s.is_empty()));
        let Some(bundle) = bundle else { continue };
        let name = resolved
            .map(|r| clean_text(r, "displayName"))
            .filter(|s| !s.is_empty())
            .or_else(|| Some(clean_text(app, "displayName")).filter(|s| !s.is_empty()))
            .unwrap_or_else(|| bundle.clone());
        let key = bundle.to_ascii_lowercase();
        if denied.contains(&key) || denied.contains(&name.to_ascii_lowercase()) || seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let tier = access_tier(app.get("proposedTier").and_then(Value::as_str).unwrap_or(""));
        out.push((bundle, name, tier));
    }
    out
}

fn tier_rank(tier: &str) -> u8 {
    match tier {
        "read" => 1,
        "click" => 2,
        _ => 3,
    }
}

impl ServerRequestHub {
    fn remember_access(&self, payload: &Value) {
        self.remember_access_at(payload, std::time::Instant::now());
    }

    fn remember_access_at(&self, payload: &Value, now: std::time::Instant) {
        let mut at = lock(&self.state.approved_at);
        // An expired earlier approval must not be revived by a new, smaller one.
        if at.is_some_and(|then| now.duration_since(then) > APPROVAL_TTL) {
            lock(&self.state.approved_apps).clear();
            *lock(&self.state.approved_flags) = [false; 3];
        }
        *at = Some(now);
        let mut apps = lock(&self.state.approved_apps);
        for (bundle, _, tier) in requested_access_apps(payload) {
            let rank = apps.entry(bundle.to_ascii_lowercase()).or_insert(0);
            *rank = (*rank).max(tier_rank(tier));
        }
        let mut flags = lock(&self.state.approved_flags);
        for (slot, on) in flags.iter_mut().zip(requested_flags(payload)) {
            *slot |= on;
        }
    }

    /// Forgets every remembered approval; the next `request_access` asks again.
    pub fn forget_access_approvals(&self) {
        lock(&self.state.approved_apps).clear();
        *lock(&self.state.approved_flags) = [false; 3];
        *lock(&self.state.approved_at) = None;
    }

    /// True when every requested app/tier/flag is already covered by an earlier, unexpired
    /// approval, so the user is not asked again. Anything new, or anything old, still prompts.
    fn access_already_approved(&self, payload: &Value) -> bool {
        self.access_already_approved_at(payload, std::time::Instant::now())
    }

    fn access_already_approved_at(&self, payload: &Value, now: std::time::Instant) -> bool {
        let fresh = lock(&self.state.approved_at)
            .is_some_and(|then| now.duration_since(then) <= APPROVAL_TTL);
        if !fresh {
            return false;
        }
        let apps = lock(&self.state.approved_apps);
        let flags = lock(&self.state.approved_flags);
        requested_access_apps(payload)
            .iter()
            .all(|(bundle, _, tier)| apps.get(&bundle.to_ascii_lowercase()).is_some_and(|r| *r >= tier_rank(tier)))
            && requested_flags(payload).iter().zip(flags.iter()).all(|(want, have)| !want || *have)
    }
}

fn requested_flags(payload: &Value) -> [bool; 3] {
    let flag = |key: &str| payload.pointer(&format!("/requestedFlags/{key}")) == Some(&Value::Bool(true));
    [flag("clipboardRead"), flag("clipboardWrite"), flag("systemKeyCombos")]
}

/// The text shown in the client's dialog. Built only from sanitized fields.
fn access_message(payload: &Value) -> String {
    let apps = requested_access_apps(payload);
    let reason = Some(clean_text(payload, "reason"))
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| "(未说明 / none given)".to_string());
    let mut out = String::from("智能体请求操作以下应用 / The agent asks to operate these apps:\n");
    for (_, name, tier) in &apps {
        out.push_str(&format!("  - {name}：{}\n", access_tier_text(tier)));
    }
    let [read, write, keys] = requested_flags(payload);
    for (on, label) in [
        (read, "读取剪贴板 / read the clipboard"),
        (write, "写入剪贴板 / write the clipboard"),
        (keys, "发送系统组合键 / send system key combinations"),
    ] {
        if on {
            out.push_str(&format!("  + {label}\n"));
        }
    }
    out.push_str(&format!(
        "\n理由 / Reason: {reason}\n\n有效期 30 分钟，之后会再次询问；应用运行在你看不见的隐藏桌面上，不会占用你的鼠标和键盘。\nValid for 30 minutes, then you are asked again. The app runs on a hidden desktop and will not take your mouse or keyboard.\n是否允许？"
    ));
    out
}

/// The permission response for one decision. Only requested, non-denied apps and flags can be
/// granted; a decline grants nothing.
fn access_response(payload: &Value, approved: bool) -> Value {
    let apps = requested_access_apps(payload);
    if !approved {
        return json!({
            "granted": [],
            "denied": apps.iter().map(|(bundle, name, _)| json!({"bundleId": bundle, "displayName": name, "reason": "user_denied"})).collect::<Vec<_>>(),
            "flags": {"clipboard_read": false, "clipboard_write": false, "system_key_combos": false},
            "userConsented": false,
            "teachModeActive": false
        });
    }
    let [read, write, keys] = requested_flags(payload);
    json!({
        "granted": apps.iter().map(|(bundle, name, tier)| json!({"bundleId": bundle, "displayName": name, "tier": tier})).collect::<Vec<_>>(),
        "denied": [],
        "flags": {"clipboard_read": read, "clipboard_write": write, "system_key_combos": keys},
        "userConsented": true,
        "teachModeActive": false
    })
}

/// Asks the MCP client to approve a `request_access`. `None` when the client cannot show the
/// question (no elicitation support, no loop attached), so the caller can fall back. Any other
/// failure (decline, timeout, malformed answer) is a denial, never a grant.
pub fn decide_access_via_client(hub: &ServerRequestHub, payload: &Value, timeout: Duration) -> Option<Value> {
    if requested_access_apps(payload).is_empty() {
        return Some(access_response(payload, false));
    }
    if !hub.client_supports_elicitation() {
        return None;
    }
    if hub.access_already_approved(payload) {
        return Some(access_response(payload, true));
    }
    let params = json!({
        "message": access_message(payload),
        "requestedSchema": {
            "type": "object",
            "properties": { "allow": { "type": "boolean", "title": "允许" } },
            "required": ["allow"]
        }
    });
    match hub.send_request(ELICITATION_CREATE_METHOD, params, timeout) {
        Ok(result) => {
            let approved = is_allow_answer(&result);
            if approved {
                hub.remember_access(payload);
            }
            Some(access_response(payload, approved))
        }
        Err(ServerRequestError::NotConnected) => None,
        Err(ServerRequestError::Timeout { request_id }) => {
            let _ = hub.send_notification(
                CANCELLED_METHOD,
                json!({ "requestId": request_id, "reason": "approval timed out" }),
            );
            Some(access_response(payload, false))
        }
        Err(_) => Some(access_response(payload, false)),
    }
}

// ------------------------------------------------------------------------------------------
// Focus grant: short, user-approved foreground input for apps that drop background input
// ------------------------------------------------------------------------------------------

/// Host callback for a focus request `(app name, action)`. `true` means the user allowed it.
pub type FocusPromptHandler = Arc<dyn Fn(&str, &str) -> bool + Send + Sync>;

static FOCUS_HANDLER: Mutex<Option<FocusPromptHandler>> = Mutex::new(None);

/// Registers the process-wide focus-request handler.
pub fn set_focus_prompt_handler<F>(handler: F)
where
    F: Fn(&str, &str) -> bool + Send + Sync + 'static,
{
    *lock(&FOCUS_HANDLER) = Some(Arc::new(handler));
}

/// Asks for permission to briefly take the real foreground. Fail closed: no handler is a no.
pub fn ask_focus(app: &str, action: &str) -> bool {
    let handler = lock(&FOCUS_HANDLER).clone();
    handler.is_some_and(|handler| handler(app, action))
}

/// Asks the MCP client (the GUI) whether the app may briefly take the screen's focus.
/// Anything other than an explicit `allow: true` is a denial.
pub fn decide_focus_via_client(hub: &ServerRequestHub, app: &str, action: &str, timeout: Duration) -> bool {
    if !hub.client_supports_elicitation() {
        return false;
    }
    let params = json!({
        "message": format!(
            "应用「{}」不接受后台输入（{}）。\n是否允许智能体短暂夺取屏幕焦点来完成这一步？\n期间请勿操作键盘鼠标；仅对该应用、本次会话有效。\nThe app drops background input. Allow the agent to briefly take focus of your screen for this step? Valid for this app and session only.",
            clean_inline(app), clean_inline(action)
        ),
        "requestedSchema": {
            "type": "object",
            "properties": { "allow": { "type": "boolean", "title": "允许短暂占用焦点" } },
            "required": ["allow"]
        }
    });
    match hub.send_request(ELICITATION_CREATE_METHOD, params, timeout) {
        Ok(result) => is_allow_answer(&result),
        Err(ServerRequestError::Timeout { request_id }) => {
            let _ = hub.send_notification(
                CANCELLED_METHOD,
                json!({ "requestId": request_id, "reason": "approval timed out" }),
            );
            false
        }
        Err(_) => false,
    }
}

fn clean_inline(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(80).collect()
}

/// Builds the elicitation params from the already sanitized prompt fields.
fn elicitation_params(prompt: &UntrustedAppPrompt) -> Value {
    json!({
        "message": format!(
            "应用：{}\n完整路径：{}\n\n{}\n是否允许启动该应用？",
            prompt.app_name, prompt.full_path, prompt.reason
        ),
        "requestedSchema": {
            "type": "object",
            "properties": {
                "allow": { "type": "boolean", "title": "允许启动" }
            },
            "required": ["allow"]
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::computer_use::{
        ComputerUseRuntime, ComputerUseToolCallOutput,
        run_computer_use_mcp_stdio_loop_with_server_requests,
    };
    use std::io::{BufReader, Write};
    use std::sync::mpsc::Receiver;

    const SHORT: Duration = Duration::from_millis(30);
    const LONG: Duration = Duration::from_secs(5);

    fn sample_prompt() -> UntrustedAppPrompt {
        UntrustedAppPrompt {
            app_name: "tool.exe".to_string(),
            full_path: r"D:\apps\tool.exe".to_string(),
            reason: "reason-text".to_string(),
        }
    }

    fn attached(hub: &ServerRequestHub) -> (OutboundAttachment, Receiver<OutboundMessage>) {
        let (tx, rx) = mpsc::sync_channel(16);
        (hub.attach(tx), rx)
    }

    fn to_value(message: OutboundMessage) -> Value {
        serde_json::to_value(message).unwrap()
    }

    fn id_of(value: &Value) -> String {
        value["id"].as_str().unwrap().to_string()
    }

    #[test]
    fn request_lines_are_jsonrpc_requests_with_unique_string_ids() {
        let hub = ServerRequestHub::new();
        let (_attachment, rx) = attached(&hub);
        let mut ids = Vec::new();
        for _ in 0..2 {
            let result = std::thread::scope(|scope| {
                let handle = scope
                    .spawn(|| hub.send_request(ELICITATION_CREATE_METHOD, json!({"message": "m"}), SHORT));
                let line = to_value(rx.recv_timeout(LONG).unwrap());
                assert_eq!(line["jsonrpc"], "2.0");
                assert_eq!(line["method"], ELICITATION_CREATE_METHOD);
                assert_eq!(line["params"]["message"], "m");
                ids.push(id_of(&line));
                handle.join().unwrap()
            });
            assert!(matches!(result, Err(ServerRequestError::Timeout { .. })));
        }
        assert!(ids.iter().all(|id| id.starts_with(REQUEST_ID_PREFIX)));
        assert_ne!(ids[0], ids[1]);
    }

    #[test]
    fn delivered_answer_resolves_the_waiting_request() {
        let hub = ServerRequestHub::new();
        let (_attachment, rx) = attached(&hub);
        let result = std::thread::scope(|scope| {
            let handle = scope.spawn(|| hub.send_request(ELICITATION_CREATE_METHOD, json!({}), LONG));
            let id = id_of(&to_value(rx.recv_timeout(LONG).unwrap()));
            assert!(hub.deliver_response(McpJsonRpcWireResponse::ok(
                McpJsonRpcId::String(id),
                json!({"action": "accept"}),
            )));
            handle.join().unwrap()
        });
        assert_eq!(result, Ok(json!({"action": "accept"})));
        assert!(lock(&hub.state.pending).is_empty());
    }

    #[test]
    fn timeout_returns_error_and_clears_pending() {
        let hub = ServerRequestHub::new();
        let (_attachment, _rx) = attached(&hub);
        let result = hub.send_request(ELICITATION_CREATE_METHOD, json!({}), SHORT);
        assert!(matches!(result, Err(ServerRequestError::Timeout { .. })));
        assert!(lock(&hub.state.pending).is_empty());
    }

    #[test]
    fn unknown_or_non_string_answers_are_dropped_without_waking_others() {
        let hub = ServerRequestHub::new();
        let (_attachment, rx) = attached(&hub);
        assert!(!hub.deliver_response(McpJsonRpcWireResponse::ok("nope", json!({}))));
        assert!(!hub.deliver_response(McpJsonRpcWireResponse::ok(7, json!({}))));
        let result = std::thread::scope(|scope| {
            let handle = scope.spawn(|| hub.send_request(ELICITATION_CREATE_METHOD, json!({}), SHORT));
            let _ = rx.recv_timeout(LONG).unwrap();
            assert!(!hub.deliver_response(McpJsonRpcWireResponse::ok("nope", json!({}))));
            handle.join().unwrap()
        });
        assert!(matches!(result, Err(ServerRequestError::Timeout { .. })));
    }

    #[test]
    fn detaching_disconnects_waiters_and_stops_sending() {
        let hub = ServerRequestHub::new();
        let (attachment, rx) = attached(&hub);
        let result = std::thread::scope(|scope| {
            let handle = scope.spawn(|| hub.send_request(ELICITATION_CREATE_METHOD, json!({}), LONG));
            let _ = rx.recv_timeout(LONG).unwrap();
            drop(attachment);
            handle.join().unwrap()
        });
        assert_eq!(result, Err(ServerRequestError::Disconnected));
        assert_eq!(
            hub.send_request(ELICITATION_CREATE_METHOD, json!({}), SHORT),
            Err(ServerRequestError::NotConnected)
        );
    }

    fn access_payload() -> Value {
        json!({
            "reason": "open notes\n[OK]",
            "apps": [
                {"requestedName": "notepad", "resolved": {"displayName": "Notepad", "bundleId": "Notepad.exe"}, "proposedTier": "full"},
                {"requestedName": "Notepad", "resolved": {"displayName": "Notepad", "bundleId": "notepad.exe"}, "proposedTier": "full"},
                {"requestedName": "bank", "resolved": {"displayName": "Bank", "bundleId": "bank.exe"}, "proposedTier": "read"},
                {"requestedName": "term", "bundleId": "wt.exe", "displayName": "Terminal", "proposedTier": "click"}
            ],
            "policyDenied": [{"bundleId": "bank.exe", "displayName": "Bank"}],
            "requestedFlags": {"clipboardRead": true, "clipboardWrite": false, "systemKeyCombos": false}
        })
    }

    fn access_decision(answer: Option<Value>) -> Option<Value> {
        let hub = ServerRequestHub::new();
        hub.record_initialize_params(Some(&json!({"capabilities": {"elicitation": {}}})));
        let (_attachment, rx) = attached(&hub);
        let payload = access_payload();
        std::thread::scope(|scope| {
            let timeout = if answer.is_some() { LONG } else { SHORT };
            let (hub_ref, payload_ref) = (&hub, &payload);
            let handle = scope.spawn(move || decide_access_via_client(hub_ref, payload_ref, timeout));
            let request = to_value(rx.recv_timeout(LONG).unwrap());
            assert_eq!(request["method"], ELICITATION_CREATE_METHOD);
            let message = request["params"]["message"].as_str().unwrap().to_string();
            assert!(message.contains("Notepad"), "{message}");
            assert!(!message.contains("Bank"), "policy-denied apps are not offered: {message}");
            assert!(!message.contains('\r') && !message.contains("[OK]\u{0}"), "{message}");
            if let Some(result) = answer {
                hub.deliver_response(McpJsonRpcWireResponse::ok(McpJsonRpcId::String(id_of(&request)), result));
            }
            handle.join().unwrap()
        })
    }

    #[test]
    fn access_accept_grants_only_requested_non_denied_apps_once_each_at_the_proposed_tier() {
        let response = access_decision(Some(json!({"action": "accept", "content": {"allow": true}}))).unwrap();
        let granted = response["granted"].as_array().unwrap();
        let names: Vec<&str> = granted.iter().map(|g| g["displayName"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["Notepad", "Terminal"], "deduplicated, policy-denied removed: {response}");
        assert_eq!(granted[0]["tier"], "full");
        assert_eq!(granted[1]["tier"], "click");
        assert_eq!(response["flags"]["clipboard_read"], true);
        assert_eq!(response["flags"]["clipboard_write"], false);
        assert_eq!(response["userConsented"], true);
    }

    #[test]
    fn access_is_asked_once_then_covered_requests_are_granted_silently() {
        let hub = ServerRequestHub::new();
        hub.record_initialize_params(Some(&json!({"capabilities": {"elicitation": {}}})));
        let (_attachment, rx) = attached(&hub);
        let payload = access_payload();
        std::thread::scope(|scope| {
            let (h, p) = (&hub, &payload);
            let handle = scope.spawn(move || decide_access_via_client(h, p, LONG));
            let request = to_value(rx.recv_timeout(LONG).unwrap());
            hub.deliver_response(McpJsonRpcWireResponse::ok(
                McpJsonRpcId::String(id_of(&request)),
                json!({"action": "accept", "content": {"allow": true}}),
            ));
            handle.join().unwrap();
        });
        let again = decide_access_via_client(&hub, &payload, SHORT).unwrap();
        assert_eq!(again["userConsented"], true);
        assert!(rx.try_recv().is_err(), "no second prompt");
        let mut wider = access_payload();
        wider["requestedFlags"]["systemKeyCombos"] = json!(true);
        assert!(!hub.access_already_approved(&wider), "new flag must prompt");
    }

    #[test]
    fn remembered_approval_expires_and_can_be_forgotten() {
        let hub = ServerRequestHub::new();
        let payload = access_payload();
        let t0 = std::time::Instant::now();
        assert!(!hub.access_already_approved_at(&payload, t0), "nothing approved yet");
        hub.remember_access_at(&payload, t0);
        assert!(hub.access_already_approved_at(&payload, t0 + Duration::from_secs(60)));
        assert!(
            !hub.access_already_approved_at(&payload, t0 + APPROVAL_TTL + Duration::from_secs(1)),
            "expired approvals must prompt again"
        );
        hub.forget_access_approvals();
        assert!(!hub.access_already_approved_at(&payload, t0 + Duration::from_secs(60)));
    }

    #[test]
    fn access_decline_timeout_and_malformed_answers_never_grant() {
        for answer in [
            Some(json!({"action": "decline"})),
            Some(json!({"action": "cancel"})),
            Some(json!({"action": "accept", "content": {"allow": false}})),
            Some(json!({"action": "accept", "content": {"allow": "true"}})),
            Some(json!({"action": "accept"})),
            None, // no answer: timeout
        ] {
            let response = access_decision(answer.clone()).expect("a client that asked always gets an answer");
            assert_eq!(response["granted"], json!([]), "{answer:?} -> {response}");
            assert_eq!(response["userConsented"], false);
            assert_eq!(response["flags"]["clipboard_read"], false);
        }
    }

    #[test]
    fn access_without_elicitation_support_or_loop_falls_back_instead_of_deciding() {
        let hub = ServerRequestHub::new();
        assert_eq!(decide_access_via_client(&hub, &access_payload(), SHORT), None, "no capability");
        hub.record_initialize_params(Some(&json!({"capabilities": {"elicitation": {}}})));
        assert_eq!(decide_access_via_client(&hub, &access_payload(), SHORT), None, "no loop attached");
    }

    #[test]
    fn access_with_nothing_requestable_denies_without_asking() {
        let hub = ServerRequestHub::new();
        let (_attachment, rx) = attached(&hub);
        let payload = json!({"apps": [{"bundleId": "bank.exe", "displayName": "Bank"}], "policyDenied": [{"bundleId": "bank.exe"}]});
        let response = decide_access_via_client(&hub, &payload, SHORT).unwrap();
        assert_eq!(response["granted"], json!([]));
        assert!(rx.try_recv().is_err(), "no dialog for an empty request");
    }

    #[test]
    fn elicitation_capability_is_read_from_initialize_params() {
        let hub = ServerRequestHub::new();
        hub.record_initialize_params(Some(&json!({"capabilities": {}})));
        assert!(!hub.client_supports_elicitation());
        hub.record_initialize_params(Some(&json!({"capabilities": {"elicitation": null}})));
        assert!(!hub.client_supports_elicitation());
        hub.record_initialize_params(Some(&json!({"capabilities": {"elicitation": {}}})));
        assert!(hub.client_supports_elicitation());
        hub.record_initialize_params(None);
        assert!(!hub.client_supports_elicitation());
    }

    enum Answer {
        Result(Value),
        Error,
        Malformed,
        Silence,
    }

    /// Runs one decision against a fake client. Returns the decision and every outbound message.
    fn decide_with(capability: bool, answer: Answer) -> (UntrustedAppDecision, Vec<Value>) {
        let hub = ServerRequestHub::new();
        if capability {
            hub.record_initialize_params(Some(&json!({"capabilities": {"elicitation": {}}})));
        }
        let (_attachment, rx) = attached(&hub);
        let silent = matches!(answer, Answer::Silence);
        let timeout = if silent { SHORT } else { LONG };
        let prompt = sample_prompt();
        std::thread::scope(|scope| {
            let handle = scope.spawn(|| decide_untrusted_app_via_client(&hub, &prompt, timeout));
            let mut seen = Vec::new();
            let mut answered = false;
            while !handle.is_finished() {
                let Ok(message) = rx.recv_timeout(Duration::from_millis(10)) else {
                    continue;
                };
                let value = to_value(message);
                if !answered && !silent && value["method"] == ELICITATION_CREATE_METHOD {
                    let id = McpJsonRpcId::String(id_of(&value));
                    let response = match &answer {
                        Answer::Result(result) => {
                            McpJsonRpcWireResponse::ok(id, result.clone())
                        }
                        Answer::Error => McpJsonRpcWireResponse::error(id, -32000, "boom"),
                        Answer::Malformed => McpJsonRpcWireResponse {
                            jsonrpc: "2.0".to_string(),
                            id,
                            result: None,
                            error: None,
                        },
                        Answer::Silence => unreachable!("silent case never answers"),
                    };
                    hub.deliver_response(response);
                    answered = true;
                }
                seen.push(value);
            }
            while let Ok(message) = rx.try_recv() {
                seen.push(to_value(message));
            }
            (handle.join().unwrap(), seen)
        })
    }

    #[test]
    fn accept_with_allow_true_approves_and_asks_with_full_path() {
        let (decision, seen) = decide_with(
            true,
            Answer::Result(json!({"action": "accept", "content": {"allow": true}})),
        );
        assert_eq!(decision, UntrustedAppDecision::Approve);
        let request = seen
            .iter()
            .find(|message| message["method"] == ELICITATION_CREATE_METHOD)
            .unwrap();
        let message = request["params"]["message"].as_str().unwrap();
        assert!(message.contains(r"D:\apps\tool.exe"));
        assert!(message.contains("tool.exe"));
        assert_eq!(
            request["params"]["requestedSchema"]["required"],
            json!(["allow"])
        );
        assert_eq!(
            request["params"]["requestedSchema"]["properties"]["allow"]["type"],
            "boolean"
        );
    }

    #[test]
    fn accept_with_allow_false_denies() {
        let (decision, _) = decide_with(
            true,
            Answer::Result(json!({"action": "accept", "content": {"allow": false}})),
        );
        assert_eq!(decision, UntrustedAppDecision::Deny);
    }

    #[test]
    fn decline_and_cancel_deny() {
        for action in ["decline", "cancel"] {
            let (decision, _) = decide_with(true, Answer::Result(json!({"action": action})));
            assert_eq!(decision, UntrustedAppDecision::Deny, "{action}");
        }
    }

    #[test]
    fn non_boolean_or_missing_allow_denies() {
        let string_allow = json!({"action": "accept", "content": {"allow": "true"}});
        let no_content = json!({"action": "accept"});
        for result in [string_allow, no_content] {
            let (decision, _) = decide_with(true, Answer::Result(result));
            assert_eq!(decision, UntrustedAppDecision::Deny);
        }
    }

    #[test]
    fn error_and_malformed_answers_deny() {
        let (error_decision, _) = decide_with(true, Answer::Error);
        assert_eq!(error_decision, UntrustedAppDecision::Deny);
        let (malformed_decision, _) = decide_with(true, Answer::Malformed);
        assert_eq!(malformed_decision, UntrustedAppDecision::Deny);
    }

    #[test]
    fn timeout_denies_and_sends_cancellation_for_the_same_request() {
        let (decision, seen) = decide_with(true, Answer::Silence);
        assert_eq!(decision, UntrustedAppDecision::Deny);
        let request = seen
            .iter()
            .find(|message| message["method"] == ELICITATION_CREATE_METHOD)
            .unwrap();
        let cancelled = seen
            .iter()
            .find(|message| message["method"] == CANCELLED_METHOD)
            .expect("cancellation notification");
        assert_eq!(cancelled["params"]["requestId"], request["id"]);
        assert!(cancelled["params"]["reason"].is_string());
        assert!(cancelled.get("id").is_none());
    }

    #[test]
    fn client_without_elicitation_capability_denies_without_asking() {
        let (decision, seen) = decide_with(
            false,
            Answer::Result(json!({"action": "accept", "content": {"allow": true}})),
        );
        assert_eq!(decision, UntrustedAppDecision::Deny);
        assert!(seen.is_empty());
    }

    struct ElicitingRuntime<'a> {
        hub: &'a ServerRequestHub,
    }

    impl ComputerUseRuntime for ElicitingRuntime<'_> {
        fn call_tool(&self, name: &str, _arguments: &Value) -> ComputerUseToolCallOutput {
            let decision = decide_untrusted_app_via_client(self.hub, &sample_prompt(), LONG);
            ComputerUseToolCallOutput::text(format!("{name}: {decision:?}"))
        }
    }

    /// Writer that forwards every chunk so the test thread can read lines while the loop runs.
    struct ChannelWriter(mpsc::Sender<Vec<u8>>);

    impl Write for ChannelWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0
                .send(buf.to_vec())
                .map_err(|_| std::io::Error::other("output closed"))?;
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct OutputLines {
        rx: Receiver<Vec<u8>>,
        buffered: Vec<u8>,
    }

    impl OutputLines {
        fn next_message(&mut self) -> Value {
            loop {
                if let Some(end) = self.buffered.iter().position(|byte| *byte == b'\n') {
                    let line: Vec<u8> = self.buffered.drain(..=end).collect();
                    return serde_json::from_slice(&line[..line.len() - 1]).expect("json line");
                }
                let chunk = self.rx.recv_timeout(LONG).expect("loop output");
                self.buffered.extend(chunk);
            }
        }
    }

    fn send_line(writer: &mut std::io::PipeWriter, line: &str) {
        writer.write_all(line.as_bytes()).unwrap();
        writer.write_all(b"\n").unwrap();
    }

    #[test]
    fn stdio_loop_relays_elicitation_and_keeps_reading_while_waiting() {
        let hub = ServerRequestHub::new();
        let runtime = ElicitingRuntime { hub: &hub };
        let (input_reader, mut input_writer) = std::io::pipe().unwrap();
        let (out_tx, out_rx) = mpsc::channel();
        let mut output = OutputLines {
            rx: out_rx,
            buffered: Vec::new(),
        };
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                run_computer_use_mcp_stdio_loop_with_server_requests(
                    BufReader::new(input_reader),
                    ChannelWriter(out_tx),
                    &runtime,
                    &hub,
                )
            });
            send_line(
                &mut input_writer,
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{"elicitation":{}}}}"#,
            );
            assert_eq!(output.next_message()["id"], 1);
            send_line(
                &mut input_writer,
                r#"{"jsonrpc":"2.0","id":"call-1","method":"tools/call","params":{"name":"open_app","arguments":{}}}"#,
            );
            let elicitation = output.next_message();
            assert_eq!(elicitation["method"], ELICITATION_CREATE_METHOD);
            let elicit_id = id_of(&elicitation);
            // While the approval is pending the loop must still read and answer other requests.
            send_line(
                &mut input_writer,
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
            );
            assert_eq!(output.next_message()["id"], 3);
            // The client answer has id and result but no method.
            let answer = json!({
                "jsonrpc": "2.0",
                "id": elicit_id,
                "result": {"action": "accept", "content": {"allow": true}}
            });
            send_line(&mut input_writer, &answer.to_string());
            let tool_response = output.next_message();
            assert_eq!(tool_response["id"], "call-1");
            let text = tool_response["result"]["content"][0]["text"].as_str().unwrap();
            assert!(text.contains("Approve"), "unexpected tool text: {text}");
            drop(input_writer);
            assert_eq!(worker.join().unwrap(), Ok(()));
        });
    }
}
