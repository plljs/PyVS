//! Graceful configured-transport conversation consumer for an explicit Cube.
use crate::{
    CliError,
    memos_scheduler_runtime::{DurableDispatchOutcome, DurableWorkerControl},
    memos_service_runtime::MosFacade,
};
use poem_config::memory_scheduler::MemorySchedulerSettings;
use poem_i18n::t;
use poem_memory::SideQueryProvider;
use std::{
    sync::{
        Arc,
        mpsc::{Receiver, RecvTimeoutError, TryRecvError},
    },
    time::Duration,
};

pub struct CubeWorkerOptions {
    pub lease_seconds: i64,
    pub batch_size: usize,
    pub idle_interval: Duration,
}
pub struct CubeWorkerPass {
    pub outcomes: Vec<DurableDispatchOutcome>,
    pub errors: Vec<String>,
}
/// Owned by one host worker; the next canonical Cube/phase survives its passes.
/// No global cursor or workspace identity mutation is needed.
#[derive(Default)]
pub struct CubeDispatchCursor {
    next: Option<(String, usize)>,
}
/// One host maintenance pass over registered Cubes. The legacy workspace Cube
/// stays with its existing canonical dispatcher; aliases are deduplicated.
pub fn dispatch_registered_cubes(
    facade: &MosFacade,
    settings: &MemorySchedulerSettings,
    provider: crate::memos_cube_update_runtime::CubeProviderFactory,
    lease_seconds: i64,
    limit: usize,
) -> Result<Vec<DurableDispatchOutcome>, CliError> {
    dispatch_registered_cubes_scoped(facade, settings, provider, lease_seconds, limit, None)
}
/// Restrict discovery to canonical Cubes authorized by the owning host.
pub fn dispatch_registered_cubes_scoped(
    facade: &MosFacade,
    settings: &MemorySchedulerSettings,
    provider: crate::memos_cube_update_runtime::CubeProviderFactory,
    lease_seconds: i64,
    limit: usize,
    allowed_cubes: Option<&[String]>,
) -> Result<Vec<DurableDispatchOutcome>, CliError> {
    dispatch_registered_cubes_with_cursor(
        facade,
        settings,
        provider,
        lease_seconds,
        limit,
        allowed_cubes,
        &mut CubeDispatchCursor::default(),
    )
}
/// Bounded round-robin over canonical Cube/phase slots. `limit` applies to the
/// entire discovery pass, rather than once per phase of every registered Cube.
pub fn dispatch_registered_cubes_with_cursor(
    facade: &MosFacade,
    settings: &MemorySchedulerSettings,
    provider: crate::memos_cube_update_runtime::CubeProviderFactory,
    lease_seconds: i64,
    limit: usize,
    allowed_cubes: Option<&[String]>,
    cursor: &mut CubeDispatchCursor,
) -> Result<Vec<DurableDispatchOutcome>, CliError> {
    if !settings.enabled {
        return Ok(Vec::new());
    }
    if !facade.context().allow_write {
        return Err(CliError::PermissionDenied);
    }
    if lease_seconds < 3 || limit == 0 || limit > 1000 {
        return Err(CliError::InvalidInput {
            reason: t("cli.memosCubeWorker.invalidDispatchLimit"),
        });
    }
    let settings =
        MemorySchedulerSettings::parse(&serde_json::to_value(settings).map_err(|error| {
            CliError::Config {
                reason: error.to_string(),
            }
        })?)
        .map_err(|reason| CliError::Config { reason })?;
    if let Some(transport) = &settings.transport {
        let transport = poem_config::memos_scheduler_config::SchedulerConfigFactory::parse(
            transport,
            &facade.context().workspace_root,
            &std::env::vars().collect(),
        )
        .map_err(|reason| CliError::Config { reason })?;
        crate::memos_redis_scheduler::validate_transport_binding(facade.context(), &transport)?;
    }
    let workspace =
        crate::memory::memory_access_context(facade.context(), facade.session_id()).workspace_id;
    let mut names = facade
        .cube_registrations()?
        .into_iter()
        .map(|view| view.cube_id)
        .collect::<Vec<_>>();
    let aliases = facade
        .cube_aliases()?
        .into_iter()
        .map(|alias| (alias.alias, alias.cube_id))
        .collect::<std::collections::BTreeMap<_, _>>();
    names.extend(aliases.keys().cloned());
    let mut seen = std::collections::BTreeSet::new();
    let mut outcomes = Vec::new();
    let mut slots = Vec::new();
    for name in names {
        if name == workspace {
            continue;
        }
        // Registrations carry canonical IDs; aliases are only alternate names.
        // Resolve through persistent registration before loading runtime config.
        if let Some(allowed) = allowed_cubes {
            let canonical = aliases.get(&name).unwrap_or(&name);
            if !allowed.contains(canonical) {
                continue;
            }
        }
        let cube = match facade.configured_cube_config(&name, false) {
            Ok(config) => config.settings.cube_id,
            Err(error) => {
                outcomes.push(DurableDispatchOutcome {
                    label: "cube_config".into(),
                    task_ids: Vec::new(),
                    result: None,
                    error: Some(format!("{name}: {error}")),
                });
                continue;
            }
        };
        if cube == workspace || !seen.insert(cube.clone()) {
            continue;
        }
        slots.extend((0..3).map(|phase| (cube.clone(), phase)));
    }
    slots.sort();
    if slots.is_empty() {
        cursor.next = None;
        return Ok(outcomes);
    }
    let start = cursor
        .next
        .as_ref()
        .map(|next| slots.partition_point(|slot| slot < next))
        .unwrap_or(0)
        % slots.len();
    let quantum = limit.div_ceil(slots.len()).max(1);
    let mut remaining = limit;
    for offset in 0..slots.len() {
        if remaining == 0 {
            break;
        }
        let index = (start + offset) % slots.len();
        let (cube, phase_index) = &slots[index];
        let phase = ["query", "answer", "mem_update"][*phase_index];
        let allowance = remaining.min(quantum);
        cursor.next = Some(slots[(index + 1) % slots.len()].clone());
        let result = match phase {
            "query" => facade.cube_dispatch_queries(cube, lease_seconds, allowance),
            "answer" => facade.cube_dispatch_answers(cube, lease_seconds, allowance),
            _ => {
                let mut handlers = std::collections::BTreeMap::new();
                handlers.insert(
                    "mem_update".into(),
                    crate::memos_cube_update_runtime::routed_handler_with_factory(
                        facade.clone(),
                        cube.clone(),
                        settings.clone(),
                        provider.clone(),
                    ),
                );
                crate::memos_scheduler_runtime::DurableSchedulerQueue::for_cube(
                    facade.context().clone(),
                    facade.session_id().clone(),
                    cube.clone(),
                )
                .and_then(|queue| queue.dispatch_registered(lease_seconds, allowance, &handlers))
            }
        };
        match result {
            Ok(result) => {
                let consumed = result
                    .iter()
                    .map(|outcome| outcome.task_ids.len())
                    .sum::<usize>();
                remaining = remaining.saturating_sub(consumed.min(allowance));
                outcomes.extend(result);
            }
            Err(error) => {
                // Transport failure may happen after claim. Reserve its
                // full allowance instead of assuming no work was consumed.
                remaining = remaining.saturating_sub(allowance);
                outcomes.push(DurableDispatchOutcome {
                    label: phase.into(),
                    task_ids: Vec::new(),
                    result: None,
                    error: Some(format!("{cube}: {error}")),
                });
            }
        }
    }
    Ok(outcomes)
}
/// Owned host lifecycle. Dropping the handle requests Stop and joins the worker;
/// an in-flight model operation finishes under its configured timeout first.
pub struct CubeWorkerHandle {
    control: Option<std::sync::mpsc::Sender<DurableWorkerControl>>,
    thread: Option<std::thread::JoinHandle<Result<(), CliError>>>,
}
impl CubeWorkerHandle {
    pub fn spawn(
        facade: MosFacade,
        cube: String,
        settings: MemorySchedulerSettings,
        provider: Arc<dyn SideQueryProvider>,
        options: CubeWorkerOptions,
        observe: impl FnMut(CubeWorkerPass) + Send + 'static,
    ) -> Result<Self, CliError> {
        let (control, receiver) = std::sync::mpsc::channel();
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("memos-cube-worker".into())
            .spawn(move || {
                let ready = ready_tx.clone();
                let result = run_cube_worker_inner(
                    facade,
                    cube,
                    settings,
                    provider,
                    options,
                    &receiver,
                    observe,
                    move || {
                        let _ = ready.send(Ok(()));
                    },
                );
                if let Err(error) = &result {
                    let _ = ready_tx.try_send(Err(error.to_string()));
                }
                result
            })
            .map_err(|error| CliError::Config {
                reason: error.to_string(),
            })?;
        let mut handle = Self {
            control: Some(control),
            thread: Some(thread),
        };
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(handle),
            result => {
                let reason = match result {
                    Ok(Err(reason)) => reason,
                    _ => t("cli.memosCubeWorker.exitedBeforeStartup"),
                };
                let _ = handle.stop_and_join();
                Err(CliError::Config { reason })
            }
        }
    }
    pub fn wake(&self) -> Result<(), CliError> {
        self.control
            .as_ref()
            .ok_or_else(|| CliError::Config {
                reason: t("cli.memosCubeWorker.stopped"),
            })?
            .send(DurableWorkerControl::Wake)
            .map_err(|_| CliError::Config {
                reason: t("cli.memosCubeWorker.exited"),
            })
    }
    pub fn is_finished(&self) -> bool {
        self.thread
            .as_ref()
            .is_none_or(|thread| thread.is_finished())
    }
    pub fn shutdown(mut self) -> Result<(), CliError> {
        self.stop_and_join()
    }
    fn stop_and_join(&mut self) -> Result<(), CliError> {
        if let Some(control) = self.control.take() {
            let _ = control.send(DurableWorkerControl::Stop);
        }
        match self.thread.take() {
            Some(thread) => thread.join().map_err(|_| CliError::Config {
                reason: t("cli.memosCubeWorker.panicked"),
            })?,
            None => Ok(()),
        }
    }
}
impl Drop for CubeWorkerHandle {
    fn drop(&mut self) {
        if let Err(error) = self.stop_and_join() {
            tracing::warn!(%error, "{}", t("cli.log.cubeWorkerShutdownFailed"));
        }
    }
}
/// Processes QUERY -> ANSWER -> UPDATE, including UPDATEs generated this pass.
/// A phase failure does not suppress the other phases. Callers own the worker
/// thread and control channel; no detached threads or implicit service startup.
pub fn run_cube_worker(
    facade: MosFacade,
    cube: String,
    settings: MemorySchedulerSettings,
    provider: Arc<dyn SideQueryProvider>,
    options: CubeWorkerOptions,
    control: &Receiver<DurableWorkerControl>,
    observe: impl FnMut(CubeWorkerPass),
) -> Result<(), CliError> {
    run_cube_worker_inner(
        facade,
        cube,
        settings,
        provider,
        options,
        control,
        observe,
        || {},
    )
}
fn run_cube_worker_inner(
    facade: MosFacade,
    cube: String,
    settings: MemorySchedulerSettings,
    provider: Arc<dyn SideQueryProvider>,
    options: CubeWorkerOptions,
    control: &Receiver<DurableWorkerControl>,
    mut observe: impl FnMut(CubeWorkerPass),
    ready: impl FnOnce(),
) -> Result<(), CliError> {
    let settings =
        MemorySchedulerSettings::parse(&serde_json::to_value(settings).map_err(|error| {
            CliError::Config {
                reason: error.to_string(),
            }
        })?)
        .map_err(|reason| CliError::Config { reason })?;
    if options.lease_seconds < 3
        || options.batch_size == 0
        || options.batch_size > 1000
        || options.idle_interval.is_zero()
    {
        return Err(CliError::InvalidInput {
            reason: t("cli.memosCubeWorker.invalidWorkerOptions"),
        });
    }
    if !facade.context().allow_write {
        return Err(CliError::PermissionDenied);
    }
    if !settings.enabled
        || settings
            .activation_config()
            .map_err(|reason| CliError::Config { reason })?
            .is_some()
    {
        return Err(CliError::Config {
            reason: t("cli.memosCubeWorker.requiresNonActivation"),
        });
    }
    if let Some(transport) = &settings.transport {
        let config = poem_config::memos_scheduler_config::SchedulerConfigFactory::parse(
            transport,
            &facade.context().workspace_root,
            &std::env::vars().collect(),
        )
        .map_err(|reason| CliError::Config { reason })?;
        crate::memos_redis_scheduler::validate_transport_binding(facade.context(), &config)?;
    }
    // Preflight actual identity/configuration and transport before processing.
    let config = facade.configured_cube_config(&cube, false)?;
    let cube = config.settings.cube_id;
    crate::memos_scheduler_runtime::DurableSchedulerQueue::for_cube(
        facade.context().clone(),
        facade.session_id().clone(),
        cube.clone(),
    )?;
    ready();
    let mut next_phase = 0usize;
    loop {
        loop {
            match control.try_recv() {
                Ok(DurableWorkerControl::Stop) | Err(TryRecvError::Disconnected) => return Ok(()),
                Ok(DurableWorkerControl::Wake) => continue,
                Err(TryRecvError::Empty) => break,
            }
        }
        let mut pass = CubeWorkerPass {
            outcomes: Vec::new(),
            errors: Vec::new(),
        };
        let start_phase = next_phase;
        let mut remaining = options.batch_size;
        let quantum = options.batch_size.div_ceil(3).max(1);
        for offset in 0..3 {
            if remaining == 0 {
                break;
            }
            let index = (start_phase + offset) % 3;
            let phase = ["query", "answer", "mem_update"][index];
            next_phase = (index + 1) % 3;
            let allowance = remaining.min(quantum);
            let result = match phase {
                "query" => facade.cube_dispatch_queries(&cube, options.lease_seconds, allowance),
                "answer" => facade.cube_dispatch_answers(&cube, options.lease_seconds, allowance),
                _ => facade.cube_dispatch_updates(
                    &cube,
                    &settings,
                    provider.clone(),
                    options.lease_seconds,
                    allowance,
                ),
            };
            match result {
                Ok(outcomes) => {
                    let consumed = outcomes
                        .iter()
                        .map(|outcome| outcome.task_ids.len())
                        .sum::<usize>();
                    remaining = remaining.saturating_sub(consumed.min(allowance));
                    pass.outcomes.extend(outcomes);
                }
                Err(error) => {
                    remaining = remaining.saturating_sub(allowance);
                    pass.errors.push(format!("{phase}: {error}"));
                }
            }
        }
        let caught_up = pass.errors.is_empty()
            && !pass.outcomes.is_empty()
            && pass.outcomes.iter().all(|outcome| outcome.error.is_none());
        observe(pass);
        // Always recheck Stop/disconnect, even while draining a busy backlog.
        if caught_up {
            continue;
        }
        match control.recv_timeout(options.idle_interval) {
            Ok(DurableWorkerControl::Stop) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Ok(DurableWorkerControl::Wake) | Err(RecvTimeoutError::Timeout) => {}
        }
    }
}
