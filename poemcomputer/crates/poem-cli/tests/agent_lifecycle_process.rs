//! Real worker/provider lifecycle controlled by another OS process.
use poem_agent::{AgentId, ControlAgentState};
use poem_cli::{CliContext, runtime::execute_plugin_host_tool};
use poem_protocol::SessionId;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const SESSION: &str = "process-lifecycle-session";
const AGENT: &str = "process-lifecycle-worker";

fn context(root: &Path, endpoint: &str) -> CliContext {
    let mut context = CliContext::snapshot().with_workspace_root(root);
    context
        .config
        .insert("currentSessionId".into(), SESSION.into());
    let tools = [
        "Agent",
        "SendMessage",
        "Read",
        "InterruptAgent",
        "ResumeAgent",
        "ReadAgentConversation",
    ];
    context.capability_policy = Some(poem_cli::command::AgentCapabilityPolicy {
        allowed_tools: Some(tools.iter().map(|s| s.to_string()).collect()),
        ..Default::default()
    });
    context.runtime_config.project.permissions.allow =
        tools.iter().map(|s| s.to_string()).collect();
    // No shell tool is allowed in this provider/worker fixture. The normal
    // registry still preflights shell containment; make that test dependency explicit.
    context.runtime_config.project.sandbox = Some(json!({"enabled": false}));
    context.runtime_config.project.api.provider = Some("openai".into());
    context.runtime_config.project.api.format = "openai".into();
    context.runtime_config.project.api.base_url = Some(endpoint.into());
    context.runtime_config.project.api.api_key = Some("fixture-only".into());
    context.runtime_config.project.api.model = Some("fixture-process-lifecycle".into());
    context.runtime_config.project.api.retry_count = Some(0);
    context.runtime_config.project.api.timeout_ms = Some(30_000);
    context
}

fn tool(context: &CliContext, name: &str, input: Value) -> Value {
    let result = execute_plugin_host_tool(context, &SessionId::new(SESSION).unwrap(), name, input)
        .unwrap_or_else(|error| panic!("{name}: {error}"));
    assert_eq!(result["isError"], false, "{name}: {result}");
    serde_json::from_str(result["content"].as_str().unwrap()).unwrap()
}

fn handles(context: &CliContext) -> poem_cli::session_agent_state::SessionAgentHandles {
    let session = SessionId::new(SESSION).unwrap();
    context
        .session_agent_state
        .handles_for_session(
            &session,
            poem_cli::runtime::compatible_agent_tasks_root(&context.workspace_root, &session),
        )
        .unwrap()
}

fn until(label: &str, mut predicate: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(35);
    while !predicate() {
        assert!(Instant::now() < deadline, "timed out: {label}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

struct SessionCleanup(
    poem_cli::session_agent_state::SessionAgentHandles,
    CliContext,
);
impl Drop for SessionCleanup {
    fn drop(&mut self) {
        // Cancel owned background workers before restoring the fixture environment.
        let _ = self.1.session_agent_state.close_parent(SESSION);
        let deadline = Instant::now() + Duration::from_secs(5);
        let agent = AgentId::new(AGENT).unwrap();
        while self.0.has_live_agent(&agent) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

struct Environment(Vec<(&'static str, Option<std::ffi::OsString>)>);
impl Environment {
    fn set(&mut self, key: &'static str, value: &Path) {
        self.0.push((key, std::env::var_os(key)));
        // This binary has one active test; set before starting provider/worker threads.
        unsafe { std::env::set_var(key, value) };
    }
}
impl Drop for Environment {
    fn drop(&mut self) {
        for (key, value) in self.0.drain(..).rev() {
            unsafe {
                if let Some(value) = value {
                    std::env::set_var(key, value);
                } else {
                    std::env::remove_var(key);
                }
            }
        }
    }
}

fn read_request(socket: &mut TcpStream, stopped: &AtomicBool) -> String {
    socket
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut bytes = Vec::new();
    loop {
        assert!(!stopped.load(Ordering::Relaxed), "provider stopped");
        assert!(Instant::now() < deadline, "incomplete provider request");
        assert!(bytes.len() <= 2 * 1024 * 1024, "oversized provider request");
        let mut buffer = [0; 8192];
        match socket.read(&mut buffer) {
            Ok(0) => panic!("provider request closed early"),
            Ok(size) => bytes.extend_from_slice(&buffer[..size]),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) =>
            {
                continue;
            }
            Err(error) => panic!("read provider request: {error}"),
        }
        if let Some(offset) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            let headers = String::from_utf8_lossy(&bytes[..offset]);
            let length: usize = headers
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse().unwrap())
                })
                .expect("bounded content-length request");
            assert!(length <= 2 * 1024 * 1024);
            if bytes.len() >= offset + 4 + length {
                return String::from_utf8(bytes).unwrap();
            }
        }
    }
}

struct Provider {
    endpoint: String,
    stopped: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<Vec<String>>>,
}
impl Provider {
    fn start(root: &Path) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let stopped = Arc::new(AtomicBool::new(false));
        let cancel = stopped.clone();
        let directory = root.to_path_buf();
        let thread = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for round in 1..=3 {
                let deadline = Instant::now() + Duration::from_secs(35);
                let mut socket = loop {
                    if cancel.load(Ordering::Relaxed) {
                        return requests;
                    }
                    assert!(
                        Instant::now() < deadline,
                        "provider round {round} never started"
                    );
                    match listener.accept() {
                        Ok((socket, _)) => break socket,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(10))
                        }
                        Err(error) => panic!("accept provider request: {error}"),
                    }
                };
                requests.push(read_request(&mut socket, &cancel));
                socket
                    .set_write_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let body = format!(
                    "data: {}\n\n",
                    json!({"choices":[{"index":0,"delta":{"role":"assistant","content":format!("PROCESS_RESULT_{round}")},"finish_reason":if round == 2 {Value::Null} else {json!("stop")}}]})
                );
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}").unwrap();
                socket.flush().unwrap();
                std::fs::write(directory.join(format!("request-{round}")), b"ready").unwrap();
                if round == 2 {
                    // The second query really remains in the HTTP/SSE reader until
                    // another process interrupts it. No query-executor substitute.
                    let deadline = Instant::now() + Duration::from_secs(30);
                    loop {
                        if cancel.load(Ordering::Relaxed) {
                            return requests;
                        }
                        assert!(
                            Instant::now() < deadline,
                            "interrupted HTTP request stayed open"
                        );
                        let mut byte = [0];
                        match socket.read(&mut byte) {
                            Ok(0) => break,
                            Ok(_) => panic!("unexpected second request on closing SSE connection"),
                            Err(error)
                                if matches!(
                                    error.kind(),
                                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                                ) => {}
                            Err(error)
                                if matches!(
                                    error.kind(),
                                    std::io::ErrorKind::ConnectionReset
                                        | std::io::ErrorKind::ConnectionAborted
                                ) =>
                            {
                                break;
                            }
                            Err(error) => panic!("observe interrupted HTTP connection: {error}"),
                        }
                    }
                    std::fs::write(directory.join("http-interrupted"), b"closed").unwrap();
                } else {
                    socket.write_all(b"data: [DONE]\n\n").unwrap();
                }
            }
            requests
        });
        Self {
            endpoint,
            stopped,
            thread: Some(thread),
        }
    }
    fn finish(mut self) -> Vec<String> {
        self.thread.take().unwrap().join().unwrap()
    }
}
impl Drop for Provider {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[test]
#[ignore = "subprocess helper invoked by parent test"]
fn lifecycle_worker_process() {
    let root = PathBuf::from(std::env::var_os("POEM_LIFECYCLE_TEST_ROOT").expect("parent fixture"));
    let endpoint = std::env::var("POEM_LIFECYCLE_TEST_ENDPOINT").unwrap();
    let context = context(&root, &endpoint);
    let state = handles(&context);
    let agent = AgentId::new(AGENT).unwrap();
    tool(
        &context,
        "Agent",
        json!({"description":"process lifecycle","prompt":"PROCESS_INITIAL_REQUEST","subagent_type":"process-reviewer","run_in_background":true,"name":AGENT}),
    );
    until("initial query completed", || {
        state.control_plane.snapshot(&agent).unwrap().state == ControlAgentState::Completed
            && !state.has_live_agent(&agent)
    });
    // Simulate loss of the rebuildable projection after the canonical journal
    // commit. The real continuation must recover history from that journal.
    let snapshot =
        poem_cli::agent_runtime::load_subagent_transcript_snapshot(&context, AGENT).unwrap();
    let store = poem_session::FileSessionStore::new(
        poem_config::cache_migration::workspace_state_directory(&root).join("sessions"),
    );
    let child_session = SessionId::new(snapshot.session_id).unwrap();
    assert!(store.event_log_path(&child_session).is_file());
    std::fs::remove_file(store.transcript_path(&child_session)).unwrap();
    std::fs::write(root.join("initial-completed"), b"done").unwrap();
    until("parent continuation", || root.join("continue").exists());
    let receipt = tool(
        &context,
        "SendMessage",
        json!({"to":AGENT,"message":"PROCESS_SECOND_REQUEST","summary":"continue before interruption"}),
    );
    std::fs::write(root.join("first-receipt.json"), receipt.to_string()).unwrap();
    until("external interrupt settled", || {
        state.control_plane.snapshot(&agent).unwrap().state == ControlAgentState::Suspended
            && !state.has_live_agent(&agent)
    });
    std::fs::write(root.join("worker-suspended"), b"settled").unwrap();
    until("external resume completed", || {
        state.control_plane.snapshot(&agent).unwrap().state == ControlAgentState::Completed
    });
    let snapshot =
        poem_cli::agent_runtime::load_subagent_transcript_snapshot(&context, AGENT).unwrap();
    assert!(snapshot.warnings.is_empty(), "{:?}", snapshot.warnings);
    std::fs::write(
        root.join("observer-transcript.json"),
        serde_json::to_vec(&snapshot).unwrap(),
    )
    .unwrap();
}

#[test]
fn another_process_interrupts_resumes_and_acks_real_http_worker() {
    let home = tempfile::tempdir().unwrap();
    let mut environment = Environment(Vec::new());
    for key in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_CONFIG_HOME",
    ] {
        environment.set(key, home.path());
    }
    for key in ["POEM_CONFIG_DIR", "CLAUDE_CONFIG_DIR"] {
        environment.set(key, &home.path().join("config"));
    }
    let directory = tempfile::tempdir_in(home.path()).unwrap();
    let root = directory.path();
    std::fs::create_dir_all(root.join(".poem/agents")).unwrap();
    std::fs::write(root.join(".poem/agents/process-reviewer.md"), "---\nname: process-reviewer\ndescription: Read only reviewer\ntools:\n  - Read\n---\nReview without editing files.\n").unwrap();
    let provider = Provider::start(root);
    let log = std::fs::File::create(root.join("worker.log")).unwrap();
    let mut child = Process(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "lifecycle_worker_process",
                "--ignored",
                "--nocapture",
            ])
            .env("POEM_LIFECYCLE_TEST_ROOT", root)
            .env("POEM_LIFECYCLE_TEST_ENDPOINT", &provider.endpoint)
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap(),
    );
    let alive = || {
        assert!(!root.join("worker-suspended").exists() || root.join("request-2").exists());
        if let Some(status) = child.0.try_wait().unwrap() {
            panic!(
                "worker exited early ({status}): {}",
                std::fs::read_to_string(root.join("worker.log")).unwrap()
            );
        }
    };
    // Keep process-liveness failures legible instead of waiting only on a file.
    let mut alive = alive;
    until("initial worker process", || {
        alive();
        root.join("initial-completed").exists()
    });
    std::fs::write(root.join("continue"), b"start").unwrap();
    until("real pending HTTP query", || {
        alive();
        root.join("request-2").exists() && root.join("first-receipt.json").exists()
    });
    let context = context(root, &provider.endpoint);
    let state = handles(&context);
    let _session_cleanup = SessionCleanup(state.clone(), context.clone());
    let agent = AgentId::new(AGENT).unwrap();
    assert!(
        !state.has_live_agent(&agent),
        "controller must not own the worker"
    );
    let first: Value =
        serde_json::from_slice(&std::fs::read(root.join("first-receipt.json")).unwrap()).unwrap();
    let first_id = first["message_id"].as_str().unwrap();
    assert!(
        state
            .control_plane
            .pending_message_status(&agent, first_id)
            .unwrap()
            .unwrap()
            .acked_at_ms
            .is_none()
    );
    let interrupted = tool(&context, "InterruptAgent", json!({"agent_id":AGENT}));
    assert_eq!(interrupted["status"], "waiting");
    until("worker and HTTP cancellation", || {
        alive();
        root.join("worker-suspended").exists() && root.join("http-interrupted").exists()
    });
    let queued = tool(
        &context,
        "SendMessage",
        json!({"to":AGENT,"message":"PROCESS_AFTER_PAUSE_REQUEST","summary":"queued while paused"}),
    );
    let queued_id = queued["message_id"].as_str().unwrap();
    assert_eq!(
        state.control_plane.snapshot(&agent).unwrap().state,
        ControlAgentState::Suspended
    );
    assert!(
        !root.join("request-3").exists(),
        "sending to paused worker must not run provider"
    );
    let resumed = tool(&context, "ResumeAgent", json!({"agent_id":AGENT}));
    assert_eq!(resumed["recovery_requested"], true);
    until("controller recovery completed", || {
        state.control_plane.snapshot(&agent).unwrap().state == ControlAgentState::Completed
            && !state.has_live_agent(&agent)
    });
    for (id, attempts) in [(first_id, 2), (queued_id, 1)] {
        let receipt = state
            .control_plane
            .pending_message_status(&agent, id)
            .unwrap()
            .unwrap();
        assert!(receipt.acked_at_ms.is_some(), "{id} not acknowledged");
        assert_eq!(receipt.delivery_attempts, attempts);
    }
    until("original process observed recovery", || {
        root.join("observer-transcript.json").exists()
    });
    until("worker process exited", || {
        child.0.try_wait().unwrap().is_some()
    });
    assert!(child.0.wait().unwrap().success());
    let wire = provider.finish();
    assert_eq!(wire.len(), 3);
    assert!(wire[0].contains("PROCESS_INITIAL_REQUEST"));
    assert!(wire[1].contains("PROCESS_SECOND_REQUEST"));
    assert!(
        wire[1].contains("PROCESS_RESULT_1"),
        "completed child continuation lost canonical history without projection"
    );
    assert!(wire[2].contains("PROCESS_SECOND_REQUEST"));
    assert!(
        wire[2].contains("PROCESS_RESULT_1"),
        "cross-process recovery lost original conversation"
    );
    // Recovery drains both queued messages in one model turn while retaining
    // independent delivery attempts and acknowledgements for each receipt.
    assert!(wire[2].contains("PROCESS_AFTER_PAUSE_REQUEST"));
    let transcript = std::fs::read_to_string(root.join("observer-transcript.json")).unwrap();
    assert!(transcript.contains("PROCESS_RESULT_1"));
    assert!(transcript.contains("PROCESS_RESULT_3"));
    let conversation = tool(&context, "ReadAgentConversation", json!({"agent_id":AGENT}));
    assert_eq!(conversation["available"], true);
    assert!(conversation.to_string().contains("PROCESS_RESULT_1"));
    assert!(conversation.to_string().contains("PROCESS_RESULT_3"));
    assert!(!conversation.to_string().contains("fixture-only"));
    let task = state
        .task_manager
        .lock()
        .unwrap()
        .get(&poem_task::TaskId::new(AGENT).unwrap())
        .cloned()
        .unwrap();
    assert_eq!(task.status, poem_task::TaskStatus::Finished);
}
