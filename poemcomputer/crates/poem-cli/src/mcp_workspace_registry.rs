//! Process-owned MCP controllers keyed by canonical workspace identity.
//! Switching a GUI selection never transfers ownership of background queries.
use crate::{CliContext, mcp_runtime_controller::McpRuntimeController};
use poem_i18n::{t, t_with_params};
use std::{
    collections::BTreeMap,
    sync::{Arc, Condvar, Mutex},
    time::Duration,
};

pub type WorkspaceMcpOwner = Arc<Mutex<McpRuntimeController>>;
const MAX_WORKSPACES: usize = 64;

#[derive(Default)]
struct RegistryState {
    stopped: bool,
    owners: BTreeMap<String, WorkspaceMcpOwner>,
}

#[derive(Default)]
pub struct WorkspaceMcpRegistry {
    state: Mutex<RegistryState>,
    monitor: Mutex<Option<SourceMonitor>>,
    shutdown_gate: Mutex<()>,
}

struct SourceMonitor {
    signal: Arc<(Mutex<bool>, Condvar)>,
    thread: std::thread::JoinHandle<()>,
}

impl WorkspaceMcpRegistry {
    /// A bounded passive sweep also observes external CLI/config edits without
    /// relying on platform watcher delivery. It never starts an MCP transport.
    pub fn start_source_monitor(self: &Arc<Self>) -> Result<(), String> {
        self.start_source_monitor_with_interval(Duration::from_secs(5))
    }

    pub(crate) fn start_source_monitor_with_interval(
        self: &Arc<Self>,
        interval: Duration,
    ) -> Result<(), String> {
        if interval < Duration::from_millis(10) {
            return Err(t("cli.mcpWorkspaceRegistry.monitorIntervalTooSmall"));
        }
        let mut slot = self
            .monitor
            .lock()
            .map_err(|_| t("cli.mcpWorkspaceRegistry.monitorLockPoisoned"))?;
        if self
            .state
            .lock()
            .map_err(|_| t("cli.mcpWorkspaceRegistry.registryLockPoisoned"))?
            .stopped
        {
            return Err(t("cli.mcpWorkspaceRegistry.shutDown"));
        }
        if let Some(monitor) = slot.as_ref() {
            if !monitor.thread.is_finished() {
                return Ok(());
            }
            if let Some(finished) = slot.take() {
                let _ = finished.thread.join();
                tracing::warn!("{}", t("cli.log.mcpMonitorTerminated"));
            }
        }
        let signal = Arc::new((Mutex::new(false), Condvar::new()));
        let thread_signal = signal.clone();
        let registry = Arc::downgrade(self);
        let thread = std::thread::Builder::new()
            .name("mcp-source-monitor".into())
            .spawn(move || {
                loop {
                    let (stop, changed) = &*thread_signal;
                    let guard = stop.lock().unwrap_or_else(|error| error.into_inner());
                    let (guard, _) = changed
                        .wait_timeout_while(guard, interval, |stop| !*stop)
                        .unwrap_or_else(|error| error.into_inner());
                    if *guard {
                        break;
                    }
                    drop(guard);
                    let Some(registry) = registry.upgrade() else {
                        break;
                    };
                    registry.revalidate_sources();
                }
            })
            .map_err(|error| {
                t_with_params(
                    "cli.mcpWorkspaceRegistry.monitorStartFailed",
                    &[("error", error.to_string().as_str())],
                )
            })?;
        *slot = Some(SourceMonitor { signal, thread });
        Ok(())
    }

    fn stop_source_monitor(&self) {
        let monitor = self
            .monitor
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if let Some(monitor) = monitor {
            let (stop, changed) = &*monitor.signal;
            *stop.lock().unwrap_or_else(|error| error.into_inner()) = true;
            changed.notify_all();
            // The final strong registry reference may be released by its own
            // sweep. Disposal there must never attempt to join itself.
            if monitor.thread.thread().id() != std::thread::current().id() {
                let _ = monitor.thread.join();
            }
        }
    }
    pub fn for_context(&self, context: &CliContext) -> Result<WorkspaceMcpOwner, String> {
        let key = poem_plugins::identity::workspace_key(&context.workspace_root)?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| t("cli.mcpWorkspaceRegistry.registryLockPoisoned"))?;
        if state.stopped {
            return Err(t("cli.mcpWorkspaceRegistry.shutDown"));
        }
        if let Some(owner) = state.owners.get(&key) {
            return Ok(owner.clone());
        }
        // Never evict a live owner's providers to make space for another view.
        if state.owners.len() >= MAX_WORKSPACES {
            return Err(t_with_params(
                "cli.mcpWorkspaceRegistry.workspaceLimit",
                &[("max", MAX_WORKSPACES.to_string().as_str())],
            ));
        }
        let mut controller = McpRuntimeController::new();
        controller.restrict_to_workspace(context)?;
        let owner = Arc::new(Mutex::new(controller));
        state.owners.insert(key, owner.clone());
        Ok(owner)
    }

    pub fn shutdown(&self) {
        // Every caller must observe complete retirement, including a concurrent
        // exit hook that arrives after the first caller drained the map.
        let _shutdown = self
            .shutdown_gate
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let owners = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.stopped = true;
            std::mem::take(&mut state.owners)
        };
        self.stop_source_monitor();
        // Provider cleanup must not hold the registry lock or prevent other
        // callers from observing terminal shutdown.
        for owner in owners.into_values() {
            owner
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .retire();
        }
    }

    pub fn revalidate_sources(&self) -> usize {
        let owners = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.owners.values().cloned().collect::<Vec<_>>()
        };
        owners.into_iter().fold(0usize, |count, owner| {
            count.saturating_add(
                owner
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .revalidate_source_bindings(),
            )
        })
    }
}

impl Drop for WorkspaceMcpRegistry {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_share_one_owner_and_other_workspaces_are_independent() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("a")).unwrap();
        std::fs::create_dir(root.path().join("b")).unwrap();
        let registry = WorkspaceMcpRegistry::default();
        let a = CliContext::snapshot().with_workspace_root(root.path().join("a"));
        let alias = CliContext::snapshot().with_workspace_root(root.path().join("a/../a"));
        let b = CliContext::snapshot().with_workspace_root(root.path().join("b"));
        let first = registry.for_context(&a).unwrap();
        assert!(Arc::ptr_eq(&first, &registry.for_context(&alias).unwrap()));
        assert!(!Arc::ptr_eq(&first, &registry.for_context(&b).unwrap()));
        first.lock().unwrap().sync_without_startup(&a);
        first.lock().unwrap().sync_without_startup(&b);
        assert!(
            first
                .lock()
                .unwrap()
                .disconnect_for_context(&b, "same")
                .is_err()
        );
        registry
            .for_context(&b)
            .unwrap()
            .lock()
            .unwrap()
            .sync_without_startup(&b);
        assert!(
            first
                .lock()
                .unwrap()
                .disconnect_for_context(&a, "same")
                .is_ok()
        );
    }

    #[test]
    fn shutdown_rejects_new_lookups_and_retained_contexts_cannot_reopen_owner() {
        let registry = WorkspaceMcpRegistry::default();
        let context = CliContext::snapshot();
        let owner = registry.for_context(&context).unwrap();
        registry.shutdown();
        assert!(registry.for_context(&context).is_err());
        assert!(
            McpRuntimeController::connect_shared_provider(
                &owner,
                &context,
                "late",
                &Default::default()
            )
            .is_err()
        );
        assert!(
            owner
                .lock()
                .unwrap()
                .sync_without_startup(&context)
                .is_empty()
        );
        registry.shutdown();
    }

    #[test]
    fn concurrent_shutdown_waits_until_retained_owners_are_retired() {
        let registry = Arc::new(WorkspaceMcpRegistry::default());
        let context = CliContext::snapshot();
        let owner = registry.for_context(&context).unwrap();
        let guard = owner.lock().unwrap();
        std::thread::scope(|scope| {
            let first = registry.clone();
            scope.spawn(move || first.shutdown());
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while !registry.state.lock().unwrap().stopped {
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(1));
            }
            let second = registry.clone();
            let (started, starting) = std::sync::mpsc::channel();
            let (done, finished) = std::sync::mpsc::channel();
            scope.spawn(move || {
                started.send(()).unwrap();
                second.shutdown();
                done.send(()).unwrap();
            });
            starting.recv_timeout(Duration::from_secs(2)).unwrap();
            assert_eq!(
                finished.recv_timeout(Duration::from_millis(50)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            );
            drop(guard);
            finished.recv_timeout(Duration::from_secs(2)).unwrap();
        });
        assert!(
            owner
                .lock()
                .unwrap()
                .sync_without_startup(&context)
                .is_empty()
        );
    }

    #[test]
    fn finished_monitor_is_replaced_and_long_wait_is_interruptible() {
        let registry = Arc::new(WorkspaceMcpRegistry::default());
        let thread = std::thread::spawn(|| {});
        let id = thread.thread().id();
        while !thread.is_finished() {
            std::thread::yield_now();
        }
        *registry.monitor.lock().unwrap() = Some(SourceMonitor {
            signal: Arc::new((Mutex::new(false), Condvar::new())),
            thread,
        });
        assert!(
            registry
                .start_source_monitor_with_interval(Duration::ZERO)
                .is_err()
        );
        registry
            .start_source_monitor_with_interval(Duration::from_secs(3600))
            .unwrap();
        assert_ne!(
            registry
                .monitor
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .thread
                .thread()
                .id(),
            id
        );
        registry.shutdown();
        assert!(registry.monitor.lock().unwrap().is_none());
    }
}
