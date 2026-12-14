//! Live "enabled" switch.
//!
//! Isolation, desktop scope and screenshot mode are applied when the server starts, because they
//! decide which driver and which desktop it runs on. The on/off switch does not need a restart:
//! this wrapper re-reads `settings.json` before every call, so turning Computer Use off in
//! Settings stops the agent on its very next action, and turning it back on resumes it.
//!
//! Fail closed: an unreadable or corrupt settings file counts as "off". The file is read at most
//! once per [`RECHECK_INTERVAL`] (it only changes when the user clicks a switch), and a stale
//! "on" can therefore last at most that long.

use crate::computer_use::{
    ComputerUseRuntime, ComputerUseRuntimeCapabilities, ComputerUseToolCallOutput,
};
use crate::jsonrpc::McpJsonRpcId;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Longest a changed switch can go unnoticed.
pub const RECHECK_INTERVAL: Duration = Duration::from_millis(500);

/// What the gate tells the user and the model while Computer Use is off.
pub const OFF_MESSAGE: &str = "Computer Use is turned off in Settings > Computer Use. Ask the user to turn it back on; no desktop action was performed.";

/// Where the switch is read from.
pub trait EnabledSource: Send + Sync {
    /// `true` only when the file is readable and says enabled.
    fn enabled(&self) -> bool;
}

/// Reads `enabled` from the plugin's settings file.
pub struct SettingsFileSource {
    path: PathBuf,
}

impl SettingsFileSource {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl EnabledSource for SettingsFileSource {
    fn enabled(&self) -> bool {
        crate::settings::load(&self.path).map(|settings| settings.enabled).unwrap_or(false)
    }
}

/// Lets a gate wrap a runtime that something else (the status observer) also needs to read.
pub struct Shared<R>(pub std::sync::Arc<R>);

impl<R: ComputerUseRuntime + Send> ComputerUseRuntime for Shared<R> {
    fn capabilities(&self) -> ComputerUseRuntimeCapabilities {
        self.0.capabilities()
    }
    fn call_tool(&self, name: &str, arguments: &Value) -> ComputerUseToolCallOutput {
        self.0.call_tool(name, arguments)
    }
    fn finish_turn(&self) -> Result<(), String> {
        self.0.finish_turn()
    }
    fn cancel_pending_processes(&self) {
        self.0.cancel_pending_processes();
    }
    fn begin_tool_request(&self, request_id: &McpJsonRpcId) -> Result<(), String> {
        self.0.begin_tool_request(request_id)
    }
    fn cancel_tool_request(&self, request_id: &McpJsonRpcId) -> bool {
        self.0.cancel_tool_request(request_id)
    }
    fn finish_tool_request(&self, request_id: &McpJsonRpcId) {
        self.0.finish_tool_request(request_id);
    }
}

/// Called after every call with the tool name and whether it succeeded.
pub type CallObserver = Box<dyn Fn(&str, bool) + Send + Sync>;

/// Runtime that refuses every desktop call while the switch is off.
pub struct LiveGatedRuntime<R, S> {
    inner: R,
    source: S,
    interval: Duration,
    cache: Mutex<Option<(Instant, bool)>>,
    observer: Option<CallObserver>,
}

impl<R, S: EnabledSource> LiveGatedRuntime<R, S> {
    pub fn new(inner: R, source: S) -> Self {
        Self::with_interval(inner, source, RECHECK_INTERVAL)
    }

    pub fn with_interval(inner: R, source: S, interval: Duration) -> Self {
        Self { inner, source, interval, cache: Mutex::new(None), observer: None }
    }

    /// Reports every finished call (used to publish the recent-action list).
    pub fn with_observer(mut self, observer: CallObserver) -> Self {
        self.observer = Some(observer);
        self
    }

    fn enabled(&self) -> bool {
        let mut cache = self.cache.lock().unwrap_or_else(|poison| poison.into_inner());
        if let Some((at, value)) = *cache
            && at.elapsed() < self.interval
        {
            return value;
        }
        let value = self.source.enabled();
        *cache = Some((Instant::now(), value));
        value
    }
}

impl<R: ComputerUseRuntime, S: EnabledSource> ComputerUseRuntime for LiveGatedRuntime<R, S> {
    fn capabilities(&self) -> ComputerUseRuntimeCapabilities {
        // The tool list stays the same while off. A host caches it, so hiding the tools would
        // leave the model without them after the user turns the switch back on, until the host
        // happens to list again. Every call is refused instead, with the reason.
        self.inner.capabilities()
    }

    fn call_tool(&self, name: &str, arguments: &Value) -> ComputerUseToolCallOutput {
        if !self.enabled() {
            return ComputerUseToolCallOutput::error_text(OFF_MESSAGE, "computer_use_disabled", name);
        }
        crate::emergency_stop::note_activity();
        let output = self.inner.call_tool(name, arguments);
        if let Some(observer) = &self.observer {
            observer(name, !output.is_error);
        }
        output
    }

    fn finish_turn(&self) -> Result<(), String> {
        self.inner.finish_turn()
    }

    fn cancel_pending_processes(&self) {
        self.inner.cancel_pending_processes();
    }

    fn begin_tool_request(&self, request_id: &McpJsonRpcId) -> Result<(), String> {
        self.inner.begin_tool_request(request_id)
    }

    fn cancel_tool_request(&self, request_id: &McpJsonRpcId) -> bool {
        self.inner.cancel_tool_request(request_id)
    }

    fn finish_tool_request(&self, request_id: &McpJsonRpcId) {
        self.inner.finish_tool_request(request_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct Flag(Arc<AtomicBool>, Arc<AtomicUsize>);
    impl EnabledSource for Flag {
        fn enabled(&self) -> bool {
            self.1.fetch_add(1, Ordering::SeqCst);
            self.0.load(Ordering::SeqCst)
        }
    }

    struct Inner(Arc<AtomicUsize>);
    impl ComputerUseRuntime for Inner {
        fn capabilities(&self) -> ComputerUseRuntimeCapabilities {
            ComputerUseRuntimeCapabilities { desktop_provider: true, ..Default::default() }
        }
        fn call_tool(&self, _name: &str, _arguments: &Value) -> ComputerUseToolCallOutput {
            self.0.fetch_add(1, Ordering::SeqCst);
            ComputerUseToolCallOutput::text("done")
        }
    }

    fn gate(interval: Duration) -> (LiveGatedRuntime<Inner, Flag>, Arc<AtomicBool>, Arc<AtomicUsize>, Arc<AtomicUsize>) {
        let on = Arc::new(AtomicBool::new(true));
        let reads = Arc::new(AtomicUsize::new(0));
        let calls = Arc::new(AtomicUsize::new(0));
        let runtime = LiveGatedRuntime::with_interval(
            Inner(calls.clone()),
            Flag(on.clone(), reads.clone()),
            interval,
        );
        (runtime, on, reads, calls)
    }

    #[test]
    fn turning_it_off_refuses_the_very_next_call_without_reaching_the_desktop() {
        let (runtime, on, _, calls) = gate(Duration::ZERO);
        assert!(!runtime.call_tool("screenshot", &Value::Null).is_error);
        on.store(false, Ordering::SeqCst);
        let refused = runtime.call_tool("left_click", &Value::Null);
        assert!(refused.is_error);
        assert_eq!(calls.load(Ordering::SeqCst), 1, "the refused call never reached the runtime");
        assert!(
            runtime.capabilities().desktop_provider,
            "the tool list is stable while off, so a host that cached it still works after turning it on"
        );
    }

    #[test]
    fn turning_it_back_on_resumes_without_a_restart() {
        let (runtime, on, _, calls) = gate(Duration::ZERO);
        on.store(false, Ordering::SeqCst);
        assert!(runtime.call_tool("screenshot", &Value::Null).is_error);
        on.store(true, Ordering::SeqCst);
        assert!(!runtime.call_tool("screenshot", &Value::Null).is_error);
        assert!(runtime.capabilities().desktop_provider);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_file_is_not_read_on_every_call_within_the_interval() {
        let (runtime, _, reads, _) = gate(Duration::from_secs(3600));
        for _ in 0..20 {
            runtime.call_tool("screenshot", &Value::Null);
        }
        assert_eq!(reads.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn an_unreadable_or_corrupt_file_counts_as_off() {
        let dir = std::env::temp_dir().join(format!("cu-gate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        let source = SettingsFileSource::new(path.clone());
        std::fs::write(&path, r#"{"_schema":1,"enabled":true}"#).unwrap();
        assert!(source.enabled());
        std::fs::write(&path, "{ not json").unwrap();
        assert!(!source.enabled(), "corrupt must fail closed");
        std::fs::write(&path, r#"{"_schema":99,"enabled":true}"#).unwrap();
        assert!(!source.enabled(), "a newer schema must fail closed");
        std::fs::remove_file(&path).unwrap();
        assert!(!source.enabled(), "a missing file means defaults, which is off");
        let _ = std::fs::remove_dir(&dir);
    }
}
