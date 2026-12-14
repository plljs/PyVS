//! Host-independent question channel for untrusted app launches.
//!
//! A bare-name app whose file lies outside the trusted system directories needs the user's
//! explicit approval (see [`crate::computer_use_vdesk::authorize_launch`]). This module turns that
//! question into a plain callback: the host (GUI or TUI) registers one handler with
//! [`set_untrusted_app_prompt_handler`], and [`ChannelUntrustedAppApprover`] forwards each request
//! to it.
//!
//! Fail closed: a missing handler, a timeout, a panic or a failed worker thread all come back as
//! `Deny`. The handler runs on its own thread so that a host dialog cannot block the caller past
//! [`UNTRUSTED_APP_PROMPT_TIMEOUT`]. A handler that times out keeps running until it returns, but
//! its late answer is discarded.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::{Arc, RwLock, mpsc};
use std::time::Duration;

use crate::computer_use_vdesk::{UntrustedAppApprover, UntrustedAppDecision};

/// How long the host has to answer one question before the launch is denied.
pub const UNTRUSTED_APP_PROMPT_TIMEOUT: Duration = Duration::from_secs(120);

/// Shown to the user whenever an untrusted path is asked about.
const UNTRUSTED_REASON: &str = "该路径不在受信任的系统目录内（SystemRoot、System32、SysWOW64、Program Files）。批准只对该精确路径有效，且仅限本次会话，不会被保存。";

/// One question for the host. Text fields are display-safe: control characters and bidi
/// overrides are escaped, and the path is complete and normalized.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UntrustedAppPrompt {
    pub app_name: String,
    pub full_path: String,
    pub reason: String,
}

impl UntrustedAppPrompt {
    fn new(app_name: &str, full_path: &Path) -> Self {
        Self {
            app_name: sanitize_for_display(app_name),
            full_path: sanitize_for_display(&normalize_full_path(full_path)),
            reason: UNTRUSTED_REASON.to_string(),
        }
    }
}

/// Host callback. It may block until the user answers and is called on a worker thread.
pub type UntrustedAppPromptHandler =
    Arc<dyn Fn(UntrustedAppPrompt) -> UntrustedAppDecision + Send + Sync>;

/// Holds the handler a host registered. Reads and writes are safe from any thread.
#[derive(Default)]
pub(crate) struct UntrustedAppPromptRegistry {
    handler: RwLock<Option<UntrustedAppPromptHandler>>,
}

impl UntrustedAppPromptRegistry {
    pub(crate) const fn new() -> Self {
        Self { handler: RwLock::new(None) }
    }

    pub(crate) fn set(&self, handler: UntrustedAppPromptHandler) {
        *self.handler.write().unwrap_or_else(|poison| poison.into_inner()) = Some(handler);
    }

    pub(crate) fn get(&self) -> Option<UntrustedAppPromptHandler> {
        self.handler.read().unwrap_or_else(|poison| poison.into_inner()).clone()
    }
}

static GLOBAL_REGISTRY: UntrustedAppPromptRegistry = UntrustedAppPromptRegistry::new();

/// Registers (or replaces) the process-wide handler. Works before or after the hidden desktop
/// is created, because the approver reads the handler on every question.
pub fn set_untrusted_app_prompt_handler<F>(handler: F)
where
    F: Fn(UntrustedAppPrompt) -> UntrustedAppDecision + Send + Sync + 'static,
{
    GLOBAL_REGISTRY.set(Arc::new(handler));
}

/// Approver that asks the host through a handler. It reads the handler on each request, so
/// registration order does not matter. With no handler it denies, like `DenyUntrustedApps`.
#[derive(Clone)]
pub struct ChannelUntrustedAppApprover {
    registry: Option<Arc<UntrustedAppPromptRegistry>>,
    timeout: Duration,
}

impl ChannelUntrustedAppApprover {
    /// Uses the process-wide handler and [`UNTRUSTED_APP_PROMPT_TIMEOUT`].
    pub fn new() -> Self {
        Self { registry: None, timeout: UNTRUSTED_APP_PROMPT_TIMEOUT }
    }

    #[cfg(test)]
    fn with_registry(registry: Arc<UntrustedAppPromptRegistry>, timeout: Duration) -> Self {
        Self { registry: Some(registry), timeout }
    }

    fn current_handler(&self) -> Option<UntrustedAppPromptHandler> {
        match &self.registry {
            Some(registry) => registry.get(),
            None => GLOBAL_REGISTRY.get(),
        }
    }
}

impl Default for ChannelUntrustedAppApprover {
    fn default() -> Self {
        Self::new()
    }
}

impl UntrustedAppApprover for ChannelUntrustedAppApprover {
    fn approve(&self, app_name: &str, full_path: &Path) -> UntrustedAppDecision {
        let Some(handler) = self.current_handler() else {
            return UntrustedAppDecision::Deny;
        };
        let prompt = UntrustedAppPrompt::new(app_name, full_path);
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("untrusted-app-prompt".to_string())
            .spawn(move || {
                // A panic in the host is a refusal, not a launch and not a propagated panic.
                let outcome = catch_unwind(AssertUnwindSafe(move || handler(prompt)))
                    .unwrap_or(UntrustedAppDecision::Deny);
                let _ = tx.send(outcome);
            });
        if spawned.is_err() {
            return UntrustedAppDecision::Deny;
        }
        // Timeout, or the sender dropped without an answer: both are refusals.
        match rx.recv_timeout(self.timeout) {
            Ok(UntrustedAppDecision::Approve) => UntrustedAppDecision::Approve,
            _ => UntrustedAppDecision::Deny,
        }
    }
}

/// Full path as text: no `\\?\` prefix and only backslash separators. Nothing is truncated.
fn normalize_full_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    let text = text
        .strip_prefix(r"\\?\UNC\")
        .map(|rest| format!(r"\\{rest}"))
        .or_else(|| text.strip_prefix(r"\\?\").map(str::to_string))
        .unwrap_or_else(|| text.into_owned());
    text.replace('/', "\\")
}

/// Escapes control characters and bidi overrides as `\u{..}` so that the dialog shows exactly
/// what was received.
pub fn sanitize_for_display(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_control() || is_bidi_control(ch) {
            out.push_str(&format!("\\u{{{:04x}}}", ch as u32));
        } else {
            out.push(ch);
        }
    }
    out
}

fn is_bidi_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::computer_use_vdesk::{
        FileFingerprint, LocatedApp, UntrustedApprovals, authorize_launch, locate_app,
    };
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn fingerprint(_: &Path) -> Option<FileFingerprint> {
        Some(FileFingerprint { len: 10, modified: None })
    }

    fn untrusted(path: &str) -> LocatedApp {
        LocatedApp { path: PathBuf::from(path), trusted: false }
    }

    fn private_registry() -> Arc<UntrustedAppPromptRegistry> {
        Arc::new(UntrustedAppPromptRegistry::new())
    }

    fn register(
        registry: &UntrustedAppPromptRegistry,
        decision: UntrustedAppDecision,
    ) -> (Arc<AtomicUsize>, Arc<Mutex<Vec<UntrustedAppPrompt>>>) {
        let count = Arc::new(AtomicUsize::new(0));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (c, s) = (Arc::clone(&count), Arc::clone(&seen));
        registry.set(Arc::new(move |prompt: UntrustedAppPrompt| {
            c.fetch_add(1, Ordering::SeqCst);
            s.lock().unwrap().push(prompt);
            decision
        }));
        (count, seen)
    }

    fn approver(registry: &Arc<UntrustedAppPromptRegistry>) -> ChannelUntrustedAppApprover {
        ChannelUntrustedAppApprover::with_registry(Arc::clone(registry), UNTRUSTED_APP_PROMPT_TIMEOUT)
    }

    const EXE: &str = r"C:\Users\me\bin\tool.exe";

    #[test]
    fn approve_starts_and_only_the_exact_path_is_remembered() {
        let registry = private_registry();
        let (count, _) = register(&registry, UntrustedAppDecision::Approve);
        let approver = approver(&registry);
        let approvals = UntrustedApprovals::default();

        let started = authorize_launch("tool", untrusted(EXE), &fingerprint, &approvals, &approver);
        assert_eq!(started, Ok(PathBuf::from(EXE)));
        authorize_launch("tool", untrusted(EXE), &fingerprint, &approvals, &approver)
            .expect("same path is reused");
        assert_eq!(count.load(Ordering::SeqCst), 1, "same exact path must not ask again");

        let other = r"C:\Users\me\bin\tool2.exe";
        authorize_launch("tool2", untrusted(other), &fingerprint, &approvals, &approver)
            .expect("approved");
        assert_eq!(count.load(Ordering::SeqCst), 2, "a different path must be asked about");
    }

    #[test]
    fn deny_refuses_the_launch() {
        let registry = private_registry();
        let (count, _) = register(&registry, UntrustedAppDecision::Deny);
        let err = authorize_launch(
            "tool",
            untrusted(EXE),
            &fingerprint,
            &UntrustedApprovals::default(),
            &approver(&registry),
        )
        .expect_err("denied");
        assert!(err.contains("denied"), "{err}");
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn missing_handler_denies() {
        let registry = private_registry();
        let decision = approver(&registry).approve("tool", Path::new(EXE));
        assert_eq!(decision, UntrustedAppDecision::Deny);
    }

    #[test]
    fn server_name_for_dialog_is_sanitized() {
        assert_eq!(sanitize_for_display("evil\u{202E}name"), "evil\\u{202e}name");
        assert_eq!(sanitize_for_display("a\u{1b}[31m"), "a\\u{001b}[31m");
        assert_eq!(sanitize_for_display("plain-server"), "plain-server");
    }

    #[test]
    fn handler_timeout_denies() {
        let registry = private_registry();
        registry.set(Arc::new(|_prompt: UntrustedAppPrompt| {
            std::thread::sleep(Duration::from_millis(400));
            UntrustedAppDecision::Approve
        }));
        let slow = ChannelUntrustedAppApprover::with_registry(
            Arc::clone(&registry),
            Duration::from_millis(20),
        );
        assert_eq!(slow.approve("tool", Path::new(EXE)), UntrustedAppDecision::Deny);
    }

    #[test]
    fn handler_panic_denies_without_propagating() {
        let registry = private_registry();
        registry.set(Arc::new(|_prompt: UntrustedAppPrompt| -> UntrustedAppDecision {
            panic!("host dialog exploded")
        }));
        let result = authorize_launch(
            "tool",
            untrusted(EXE),
            &fingerprint,
            &UntrustedApprovals::default(),
            &approver(&registry),
        );
        assert!(result.is_err(), "a panicking handler must refuse the launch");
    }

    #[test]
    fn prompt_has_full_normalized_path_reason_and_clean_text() {
        let registry = private_registry();
        let (_, seen) = register(&registry, UntrustedAppDecision::Deny);
        let verbatim = Path::new(r"\\?\C:\Users\me/bin\tool.exe");
        let name = "tool\r\n[OK] \u{202E}evil";
        approver(&registry).approve(name, verbatim);

        let prompts = seen.lock().unwrap();
        let prompt = prompts.first().expect("asked once");
        assert_eq!(prompt.full_path, r"C:\Users\me\bin\tool.exe");
        assert!(prompt.reason.contains("该路径不在受信任的系统目录内"), "{}", prompt.reason);
        assert!(!prompt.app_name.chars().any(|c| c.is_control() || c == '\u{202E}'));
        assert!(prompt.app_name.contains(r"\u{000d}\u{000a}"), "{}", prompt.app_name);
        assert!(!prompt.full_path.chars().any(char::is_control));
    }

    #[test]
    fn trusted_resolution_never_calls_the_handler() {
        let registry = private_registry();
        let (count, _) = register(&registry, UntrustedAppDecision::Approve);
        let trusted = vec![PathBuf::from(r"C:\Windows\System32")];
        let located = locate_app(
            "notepad",
            &trusted,
            &[],
            |p| p.to_string_lossy().to_ascii_lowercase().starts_with(r"c:\windows\system32"),
            |_| None,
        )
        .expect("located");
        assert!(located.trusted);

        authorize_launch(
            "notepad",
            located,
            &fingerprint,
            &UntrustedApprovals::default(),
            &approver(&registry),
        )
        .expect("trusted start");
        assert_eq!(count.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn provider_created_before_handler_registration_still_asks() {
        // The approver is installed first, as the provider does; the handler arrives later.
        let registry = private_registry();
        let installed = approver(&registry);
        assert_eq!(installed.approve("tool", Path::new(EXE)), UntrustedAppDecision::Deny);

        let (count, _) = register(&registry, UntrustedAppDecision::Approve);
        assert_eq!(installed.approve("tool", Path::new(EXE)), UntrustedAppDecision::Approve);
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn global_registration_is_used_by_default_approver() {
        set_untrusted_app_prompt_handler(|_prompt| UntrustedAppDecision::Approve);
        let decision = ChannelUntrustedAppApprover::new().approve("tool", Path::new(EXE));
        assert_eq!(decision, UntrustedAppDecision::Approve);
    }
}
