//! "Take over" chat mode: before the built-in model runs, ask the plugin the user chose whether it
//! wants to answer this message.
//!
//! The plugin gets `slotRequest {id:"chat:takeover", context:{sessionId, userMessageId,
//! assistantMessageId, text}}` and answers by publishing `status` with
//! `state:"claimed"` (it handles the reply itself, via `chat.append`/`tools.call`) or
//! `state:"declined"`. Anything else (no answer in time, an error, the plugin not running) means
//! the built-in model answers, so a broken plugin can never block chat.
//!
//! After a claim the plugin has `REPLY_WAIT` to start answering. One character is enough, so a
//! streaming reply counts as soon as its first piece arrives. If nothing shows up, the user is asked
//! whether to keep waiting or to let the built-in model answer instead. The wait has no upper limit:
//! while that dialog is open Poem keeps waiting, and the dialog closes by itself if the plugin starts
//! answering. Choosing "keep waiting" waits another `REPLY_WAIT`, and so on.
//!
//! Only one plugin may take over at a time: if several are set to `takeover`, the first one in
//! plugin-id order is asked and the rest are ignored for that message.

use crate::GuiState;
use serde_json::{Map, Value, json};
use std::time::{Duration, Instant};

pub const TAKEOVER_SLOT: &str = "chat:takeover";
/// How long the plugin has to decide whether to claim. Short on purpose: this delays the built-in reply.
pub const DECISION_TIMEOUT: Duration = Duration::from_secs(5);
/// After a claim: how long the plugin has to write its first character before the user is asked.
pub const REPLY_WAIT: Duration = Duration::from_secs(60);

/// Sessions whose current turn a plugin has claimed: session id -> plugin id. While an entry exists
/// that plugin (and only that plugin) may `chat.append` into the session even though a turn is open.
fn claims() -> &'static std::sync::Mutex<std::collections::HashMap<String, String>> {
    static CLAIMS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, String>>,
    > = std::sync::OnceLock::new();
    CLAIMS.get_or_init(Default::default)
}

pub fn is_claimed_by(session_id: &str, plugin_id: &str) -> bool {
    claims()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(session_id)
        .is_some_and(|owner| owner == plugin_id)
}

/// Registers the claim and removes it again when dropped, on every exit path.
pub struct ClaimGuard(String);
impl ClaimGuard {
    pub fn new(session_id: &str, plugin_id: &str) -> Self {
        claims()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(session_id.to_owned(), plugin_id.to_owned());
        Self(session_id.to_owned())
    }
}
impl Drop for ClaimGuard {
    fn drop(&mut self) {
        claims()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

/// What happened to a claimed reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplyOutcome {
    /// The plugin wrote (at least) a first character.
    Started,
    /// The user chose to let the built-in model answer instead.
    RollBack,
    /// The user pressed stop on this turn.
    Cancelled,
}

/// True when `session_id` holds a non-empty message written by `plugin_id` that is not older than
/// the claimed user message (`after_user_message_id`), i.e. the plugin has started answering *this*
/// message. Even a single character counts.
pub fn plugin_has_started_reply(
    messages: &[poem_gui_core::session::MessageData],
    plugin_id: &str,
    after_user_message_id: &str,
) -> bool {
    let Some(position) = messages.iter().position(|m| m.id == after_user_message_id) else {
        return false;
    };
    messages[position + 1..]
        .iter()
        .any(|m| m.source.as_deref() == Some(plugin_id) && !m.content.trim().is_empty())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// The plugin will write the reply; the built-in model must not run.
    Claimed { plugin_id: String },
    /// Run the built-in model.
    Declined,
}

/// What a published `status` object means for the request with `token`.
///
/// The plugin echoes the request `token` in its status (`{"state":..., "token":<n>}`); matching on
/// that, not on a timestamp, keeps a plugin whose clock differs from ours from being misread, and
/// stops a `claimed` left over from an earlier message from deciding this one.
pub fn interpret_status(status: Option<&Value>, token: u64) -> Option<Decision> {
    let status = status?;
    if status.get("token").and_then(Value::as_u64) != Some(token) {
        return None;
    }
    match status.get("state").and_then(Value::as_str) {
        Some("claimed") => Some(Decision::Claimed {
            plugin_id: String::new(),
        }),
        Some("declined") | Some("error") => Some(Decision::Declined),
        _ => None,
    }
}

fn takeover_plugins(state: &GuiState) -> Vec<String> {
    let Ok(config) = super::config::active_config(state) else {
        return Vec::new();
    };
    let Ok(context) = super::config::cli_context_for_app_config(&config) else {
        return Vec::new();
    };
    let Ok(plugins) = poem_cli::runtime::discover_executable_plugins_for_runtime(&context) else {
        return Vec::new();
    };
    let mut ids = plugins
        .into_iter()
        .filter(|plugin| {
            super::plugin_chat_events::offers_mode(plugin.manifest.ui.as_ref(), "takeover")
        })
        .map(|plugin| plugin.manifest.id)
        .filter(|id| super::plugin_chat_events::chosen_mode(id) == "takeover")
        .collect::<Vec<_>>();
    ids.sort();
    ids
}

fn read_status(plugin_id: &str) -> Option<Value> {
    poem_plugins::plugin_settings::read(plugin_id)
        .ok()
        .and_then(|values| values.get("status").cloned())
}

/// Blocking. Returns `Declined` whenever there is nothing to ask or the plugin does not claim.
///
/// The whole wait, including starting the plugin process, shares one deadline, and the user's stop
/// button ends it early, so this can never hold chat up for longer than `DECISION_TIMEOUT`.
pub fn ask(
    state: &GuiState,
    session_id: &str,
    user_message_id: &str,
    assistant_message_id: &str,
    text: &str,
    cancel: &poem_api::ApiCancellationToken,
) -> Decision {
    let deadline = Instant::now() + DECISION_TIMEOUT;
    let Some(plugin_id) = takeover_plugins(state).into_iter().next() else {
        return Decision::Declined;
    };
    let Ok(config) = super::config::active_config(state) else {
        return Decision::Declined;
    };

    // Starting the process can itself hang: do it on a helper thread and stop waiting at the deadline.
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    {
        let (owned, config, id) = (
            GuiState {
                cron: state.cron.clone(),
                runtime: state.runtime.clone(),
                app_handle: state.app_handle.clone(),
                agent_bridge: state.agent_bridge.clone(),
            },
            config,
            plugin_id.clone(),
        );
        std::thread::spawn(move || {
            let _ = started_tx.send(super::helunox::ensure_running(&owned, &config, &id));
        });
    }
    match started_rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            eprintln!("[plugin-takeover] {plugin_id} not started: {error}");
            return Decision::Declined;
        }
        Err(_) => {
            eprintln!("[plugin-takeover] {plugin_id} did not start in time");
            return Decision::Declined;
        }
    }

    let token = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    // Bounded: the message text goes to the plugin the user explicitly chose, but not unboundedly.
    let text: String = text.chars().take(8000).collect();
    let mut patch = Map::new();
    patch.insert(
        "slotRequest".into(),
        json!({
            "id": TAKEOVER_SLOT,
            "token": token,
            "context": {
                "sessionId": session_id,
                "userMessageId": user_message_id,
                "assistantMessageId": assistant_message_id,
                "text": text,
            }
        }),
    );
    if poem_plugins::plugin_settings::write(&plugin_id, &patch).is_err() {
        return Decision::Declined;
    }
    while Instant::now() < deadline && !cancel.is_cancelled() {
        std::thread::sleep(Duration::from_millis(100));
        match interpret_status(read_status(&plugin_id).as_ref(), token) {
            Some(Decision::Claimed { .. }) => return Decision::Claimed { plugin_id },
            Some(Decision::Declined) => return Decision::Declined,
            None => {}
        }
    }
    // Giving up: mark the request handled so a plugin that is merely slow ignores it, then look once
    // more. A claim that landed in between still counts (otherwise the user would get two replies).
    let mut withdraw = Map::new();
    withdraw.insert("handledRequest".into(), json!(token));
    let _ = poem_plugins::plugin_settings::write(&plugin_id, &withdraw);
    match interpret_status(read_status(&plugin_id).as_ref(), token) {
        Some(Decision::Claimed { .. }) => Decision::Claimed { plugin_id },
        _ => Decision::Declined,
    }
}

/// Waits for a claimed reply to start. Blocking; run it on a blocking thread.
///
/// Every `REPLY_WAIT` without a first character the user is asked; "keep waiting" restarts the
/// timer, "let the built-in model answer" returns `RollBack`. There is no overall deadline.
pub fn supervise_reply(
    state: &GuiState,
    plugin_id: &str,
    session_id: &str,
    user_message_id: &str,
    cancel: &poem_api::ApiCancellationToken,
) -> ReplyOutcome {
    let started = || {
        plugin_has_started_reply(
            &state
                .runtime
                .session_handler
                .get_messages_for_session(session_id),
            plugin_id,
            user_message_id,
        )
    };
    loop {
        let deadline = Instant::now() + REPLY_WAIT;
        while Instant::now() < deadline {
            if started() {
                return ReplyOutcome::Started;
            }
            if cancel.is_cancelled() {
                return ReplyOutcome::Cancelled;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        if started() {
            return ReplyOutcome::Started;
        }
        // Ask. The dialog stays up for as long as the user takes; it is withdrawn if the plugin
        // starts answering or the turn is cancelled in the meantime.
        let keep = "继续等待";
        let roll_back = "改用内置模型回答";
        let outcome = super::ask_user_question::ask_until_answered_or_withdrawn(
            &state.app_handle,
            session_id,
            plugin_id,
            &format!(
                "插件“{plugin_id}”已接管这条消息，但 1 分钟内没有任何回复，疑似无响应。要继续等待吗？"
            ),
            &[
                (keep, "再等 1 分钟；插件一开始回复，这个提示会自动消失。"),
                (roll_back, "放弃这个插件的回复，由内置模型回答这条消息。"),
            ],
            || started() || cancel.is_cancelled(),
        );
        match outcome {
            super::ask_user_question::QuestionOutcome::Answered(answer) if answer == roll_back => {
                return ReplyOutcome::RollBack;
            }
            // "Keep waiting", or the dialog was dismissed: keep waiting another minute.
            super::ask_user_question::QuestionOutcome::Answered(_)
            | super::ask_user_question::QuestionOutcome::Dismissed => {}
            super::ask_user_question::QuestionOutcome::Withdrawn => {
                if cancel.is_cancelled() {
                    return ReplyOutcome::Cancelled;
                }
                return ReplyOutcome::Started;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_claim_that_echoes_this_token_takes_over() {
        let claim = json!({"state": "claimed", "token": 100});
        assert!(matches!(
            interpret_status(Some(&claim), 100),
            Some(Decision::Claimed { .. })
        ));
        // A claim for an earlier or later message, or one with no token, does not count.
        assert_eq!(interpret_status(Some(&claim), 101), None);
        assert_eq!(
            interpret_status(Some(&json!({"state": "claimed"})), 100),
            None
        );
        // The plugin's own clock is irrelevant.
        assert!(matches!(
            interpret_status(
                Some(&json!({"state": "claimed", "token": 100, "updatedAt": 1})),
                100
            ),
            Some(Decision::Claimed { .. })
        ));
    }

    #[test]
    fn declined_error_and_silence_all_leave_the_reply_to_the_model() {
        for state in ["declined", "error"] {
            let status = json!({"state": state, "token": 100});
            assert_eq!(
                interpret_status(Some(&status), 100),
                Some(Decision::Declined)
            );
        }
        // Still working or unknown: keep waiting (the caller times out into Declined).
        assert_eq!(
            interpret_status(Some(&json!({"state": "working", "token": 100})), 100),
            None
        );
        assert_eq!(interpret_status(None, 100), None);
    }

    fn msg(
        id: &str,
        role: &str,
        text: &str,
        source: Option<&str>,
    ) -> poem_gui_core::session::MessageData {
        serde_json::from_value(json!({
            "id": id, "role": role, "content": text, "timestamp": 1, "status": "complete",
            "content_blocks": [], "process_items": [], "tool_uses": [],
            "source": source,
        }))
        .unwrap()
    }

    #[test]
    fn a_claim_belongs_to_one_plugin_and_ends_with_its_guard() {
        assert!(!is_claimed_by("claim-s", "p"));
        {
            let _guard = ClaimGuard::new("claim-s", "p");
            assert!(is_claimed_by("claim-s", "p"));
            assert!(!is_claimed_by("claim-s", "other"));
            assert!(!is_claimed_by("another-session", "p"));
        }
        assert!(!is_claimed_by("claim-s", "p"));
    }

    #[test]
    fn a_single_character_from_the_plugin_counts_as_started() {
        let messages = vec![
            msg("u", "user", "hi", None),
            msg("p", "assistant", "好", Some("apiclub")),
        ];
        assert!(plugin_has_started_reply(&messages, "apiclub", "u"));
    }

    #[test]
    fn nothing_blank_or_foreign_or_older_counts_as_started() {
        // No reply yet.
        assert!(!plugin_has_started_reply(
            &[msg("u", "user", "hi", None)],
            "apiclub",
            "u"
        ));
        // Blank text is not a reply.
        let blank = vec![
            msg("u", "user", "hi", None),
            msg("p", "assistant", "  ", Some("apiclub")),
        ];
        assert!(!plugin_has_started_reply(&blank, "apiclub", "u"));
        // Another plugin's or the model's message is not this plugin's reply.
        let other = vec![
            msg("u", "user", "hi", None),
            msg("p", "assistant", "x", Some("other")),
            msg("m", "assistant", "y", None),
        ];
        assert!(!plugin_has_started_reply(&other, "apiclub", "u"));
        // A reply to an EARLIER message does not count for this one.
        let older = vec![
            msg("p", "assistant", "old reply", Some("apiclub")),
            msg("u", "user", "hi", None),
        ];
        assert!(!plugin_has_started_reply(&older, "apiclub", "u"));
        // The claimed user message is missing: nothing can be attributed to it.
        assert!(!plugin_has_started_reply(
            &[msg("p", "assistant", "x", Some("apiclub"))],
            "apiclub",
            "u"
        ));
    }
}
