//! GUI lifecycle for the shared native scheduled-input queue.
use poem_gui_core::cron::NativeCronQueue;
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

#[derive(Default)]
pub(crate) struct GuiCronDriver {
    queue: NativeCronQueue,
    worker: Option<tauri::async_runtime::JoinHandle<()>>,
}

impl GuiCronDriver {
    pub(crate) fn shutdown(&mut self) {
        if let Some(worker) = self.worker.take() {
            worker.abort();
        }
        self.queue.shutdown();
    }
}

pub(crate) fn start(app: &AppHandle) {
    let host = app.clone();
    let worker = tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            let state = host.state::<crate::GuiState>();
            let selected = state.runtime.session_handler.get_current_session();
            let Some(lease) = state.runtime.try_start_query() else {
                continue;
            };
            let guard =
                crate::commands::core::QueryRuntimeGuard::new(state.runtime.clone(), lease.id);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis();
            let contexts = state
                .runtime
                .cli_contexts
                .lock()
                .iter()
                .map(|(session, context)| (session.clone(), context.clone()))
                .collect::<Vec<_>>();
            let scopes = contexts
                .into_iter()
                .map(|(session, context)| (session, context.lock().workspace_root.clone()))
                .collect::<Vec<_>>();
            let selected_scope = selected.as_ref().and_then(|session| {
                match crate::commands::config::try_effective_config_for_session(
                    Some(&session.id),
                    &state,
                ) {
                    Ok(config) => Some((
                        session.id.clone(),
                        PathBuf::from(
                            session
                                .working_directory
                                .as_deref()
                                .filter(|root| !root.trim().is_empty())
                                .unwrap_or(&config.working_directory),
                        ),
                    )),
                    Err(error) => {
                        eprintln!("GUI scheduled configuration unavailable: {error}");
                        None
                    }
                }
            });
            let input = {
                let mut driver = state.cron.lock().unwrap();
                let current = if let Some((session, root)) = selected_scope {
                    driver
                        .queue
                        .poll(&session, &root, now)
                        .map(|input| input.map(|input| (session, root, input)))
                } else {
                    driver.queue.shutdown();
                    Ok(None)
                };
                match current {
                    Ok(Some(input)) => Ok(Some(input)),
                    Ok(None) => driver.queue.poll_initialized(
                        &scopes,
                        selected.as_ref().map(|session| session.id.as_str()),
                        now,
                    ),
                    Err(error) => Err(error),
                }
            };
            let input = match input {
                Ok(Some(input)) => input,
                Ok(None) => continue,
                Err(error) => {
                    eprintln!("GUI scheduled poll failed: {error}");
                    continue;
                }
            };
            let (session, root, input) = input;
            if let Some(system) = &input.system {
                let message = poem_gui_core::session::MessageData {
                    id: system.uuid.clone(),
                    role: "system".into(),
                    content: system.content.clone(),
                    content_blocks: vec![poem_protocol::ContentBlock::Text {
                        text: system.content.clone(),
                    }],
                    is_meta: false,
                    skill_context: Vec::new(),
                    timestamp: chrono::Utc::now().timestamp_millis(),
                    status: "complete".into(),
                    thinking: None,
                    process_items: Vec::new(),
                    tool_use: None,
                    tool_uses: Vec::new(),
                    source: None,
                };
                if let Err(error) = state
                    .runtime
                    .session_handler
                    .add_message_to_session(&session, message)
                {
                    state
                        .cron
                        .lock()
                        .unwrap()
                        .queue
                        .requeue(session.clone(), root, input);
                    eprintln!("GUI scheduled system message remains pending: {error}");
                    continue;
                }
            }
            let result = crate::commands::core::process_query_internal(
                input.prompt,
                None,
                Some(session.clone()),
                None,
                None,
                None,
                None,
                false,
                None,
                input.origin,
                Some((lease, guard)),
                state,
                host.clone(),
            )
            .await;
            if let Err(error) = result {
                // Execution may already have effects. Preserve the real error; do not replay automatically.
                eprintln!("GUI scheduled query failed for {session}: {error}");
                let _ = host
                    .state::<crate::GuiState>()
                    .runtime
                    .session_handler
                    .record_runtime_event(
                        &session,
                        "scheduled_task_failed",
                        serde_json::json!({"error":error.to_string()}),
                    );
            }
        }
    });
    app.state::<crate::GuiState>().cron.lock().unwrap().worker = Some(worker);
}
