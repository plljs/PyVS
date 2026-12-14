use poem_agent::{AgentId, AgentSpec};
use poem_cli::{CliContext, agent_board_mcp::AgentBoardMcpServer};
use poem_mcp::{McpJsonRpcId, StdioServerConfig, StdioToolService};
use poem_protocol::SessionId;
use serde_json::{Value, json};
use std::io::Cursor;

struct Fixture {
    context: CliContext,
    session: SessionId,
    root: tempfile::TempDir,
    _environment: Environment,
    _home: tempfile::TempDir,
}

// This integration binary owns its environment; serialize its six fixtures.
static ENVIRONMENT: std::sync::Mutex<()> = std::sync::Mutex::new(());
struct Environment {
    previous: std::cell::RefCell<Vec<(&'static str, Option<std::ffi::OsString>)>>,
    _guard: std::sync::MutexGuard<'static, ()>,
}
impl Environment {
    fn new() -> Self {
        Self {
            previous: Default::default(),
            _guard: ENVIRONMENT.lock().unwrap_or_else(|e| e.into_inner()),
        }
    }
    fn set(&self, key: &'static str, value: impl AsRef<std::ffi::OsStr>) {
        self.previous
            .borrow_mut()
            .push((key, std::env::var_os(key)));
        unsafe { std::env::set_var(key, value) };
    }
}
impl Drop for Environment {
    fn drop(&mut self) {
        for (key, value) in self.previous.get_mut().drain(..).rev() {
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

impl Fixture {
    fn handles(&self) -> poem_cli::session_agent_state::SessionAgentHandles {
        self.context
            .session_agent_state
            .handles_for_session(
                &self.session,
                poem_cli::runtime::compatible_agent_tasks_root(self.root.path(), &self.session),
            )
            .unwrap()
    }
    fn new() -> Self {
        let environment = Environment::new();
        let home = tempfile::tempdir().unwrap();
        environment.set("POEM_CONFIG_DIR", home.path().join("config"));
        environment.set("CLAUDE_CONFIG_DIR", home.path().join("config"));
        environment.set("USERPROFILE", home.path());
        environment.set("HOME", home.path());
        environment.set("APPDATA", home.path());
        environment.set("LOCALAPPDATA", home.path());
        environment.set("XDG_CONFIG_HOME", home.path());
        let root = tempfile::tempdir_in(home.path()).unwrap();
        let session = SessionId::new(format!("board-mcp-{}", uuid::Uuid::new_v4())).unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(root.path());
        context.runtime_config.project.permissions.allow = vec![
            "CreateAgentChannel".into(),
            "UpsertAgentChannel".into(),
            "SubscribeAgentChannel".into(),
            "UnsubscribeAgentChannel".into(),
            "SetAgentChannelSubscriptions".into(),
            "PostAgentChannel".into(),
        ];
        Self {
            context,
            session,
            root,
            _environment: environment,
            _home: home,
        }
    }
    fn service(&self) -> AgentBoardMcpServer {
        AgentBoardMcpServer::new(self.context.clone(), self.session.clone()).unwrap()
    }
    fn launch(&self, name: &str, parent: Option<&AgentId>) -> AgentId {
        let handles = self.handles();
        let id = AgentId::new(name).unwrap();
        handles
            .control_plane
            .launch(
                format!("seed-{name}"),
                parent,
                AgentSpec {
                    id: id.clone(),
                    role: "reviewer".into(),
                    prompt: "PRIVATE_TASK".into(),
                    background: true,
                    capabilities: Vec::new(),
                    subscriptions: Vec::new(),
                    max_runtime_secs: None,
                    max_message_rounds: None,
                },
            )
            .unwrap();
        id
    }
    fn child(&self, name: &str) -> AgentBoardMcpServer {
        let mut context = self.context.clone();
        context.agent_worker_name = Some(name.into());
        context.capability_policy = Some(poem_cli::command::AgentCapabilityPolicy::default());
        AgentBoardMcpServer::new(context, self.session.clone()).unwrap()
    }
    fn journal(&self, _service: &AgentBoardMcpServer) -> Vec<u8> {
        let path = poem_cli::runtime::compatible_agent_tasks_root(self.root.path(), &self.session)
            .join("agent-supervisor.jsonl");
        assert!(self.handles().is_current());
        std::fs::read(path).unwrap()
    }
}

fn invoke(
    service: &AgentBoardMcpServer,
    id: impl Into<McpJsonRpcId>,
    name: &str,
    input: Value,
) -> Value {
    service.call_tool(&id.into(), name, input).unwrap()
}
fn success(result: Value) -> Value {
    assert_eq!(result["isError"], false, "{result}");
    result["structuredContent"].clone()
}
fn create(service: &AgentBoardMcpServer, name: &str, agents: &[&str]) -> String {
    success(invoke(
        service,
        format!("create-{name}"),
        "CreateAgentChannel",
        json!({"name":name,"agent_ids":agents}),
    ))["channel_id"]
        .as_str()
        .unwrap()
        .into()
}

#[test]
fn board_mcp_catalog_matches_native_tools_and_executes_real_stdio_storage() {
    let fixture = Fixture::new();
    let service = fixture.service();
    let catalog = service.list_tools();
    assert_eq!(catalog.len(), 8);
    // Enumerating the full registry preflights shell containment even though this
    // fixture executes only board tools. Explicit fixture configuration avoids
    // depending on an installed platform sandbox for schema comparison.
    let mut schema_context = fixture.context.clone();
    schema_context.runtime_config.project.sandbox = Some(json!({"enabled": false}));
    let native =
        poem_cli::runtime::plugin_host_tool_schemas(&schema_context, &fixture.session).unwrap();
    for advertised in &catalog {
        let tool = native
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == advertised["name"])
            .unwrap();
        assert_eq!(advertised["inputSchema"], tool["input_schema"]);
        assert!(!advertised.to_string().contains("PRIVATE_TASK"));
    }
    let frames = [
        json!({"jsonrpc":"2.0","id":0,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":"init","method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"CreateAgentChannel","arguments":{"name":"stdio"}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"ListAgentChannels"}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"Bash","arguments":{"command":"echo BAD"}}}),
    ];
    let input = frames
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let mut output = Vec::new();
    poem_mcp::run_stdio_server_io_with_service(
        Cursor::new(input),
        &mut output,
        &service,
        StdioServerConfig::default(),
    )
    .unwrap();
    let rows = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[0]["error"]["code"], -32002);
    assert_eq!(rows[1]["id"], "init");
    assert_eq!(rows[1]["result"]["capabilities"], json!({"tools":{}}));
    assert_eq!(rows[2]["result"]["tools"], json!(catalog));
    let channel = success(rows[3]["result"].clone())["channel_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        success(rows[4]["result"].clone())["channels"][0]["channel_id"],
        channel
    );
    assert_eq!(rows[5]["error"]["code"], -32602);
    // Observe storage independently of the protocol adapter.
    let snapshot = fixture.handles().supervisor.snapshot().unwrap();
    assert!(snapshot.channel_registry.contains_key(&channel));
}

#[test]
fn board_mcp_write_approval_deny_ask_read_rules_and_host_write_switch() {
    let fixture = Fixture::new();
    let main = fixture.service();
    let channel = create(&main, "policy", &[]);
    for mode in ["unapproved", "ask", "deny", "readonly"] {
        let mut context = fixture.context.clone();
        context.runtime_config.project.permissions.allow.clear();
        if mode == "ask" {
            context.runtime_config.project.permissions.ask = vec!["PostAgentChannel".into()];
        }
        if mode == "deny" {
            context.runtime_config.project.permissions.deny = vec!["PostAgentChannel".into()];
        }
        if mode != "unapproved" {
            context.runtime_config.project.permissions.allow = vec!["PostAgentChannel".into()];
        }
        if mode == "readonly" {
            context.allow_write = false;
        }
        let service = AgentBoardMcpServer::new(context, fixture.session.clone()).unwrap();
        let before = fixture.journal(&main);
        let denied = invoke(
            &service,
            mode,
            "PostAgentChannel",
            json!({"channel_id":channel,"message":"SECRET","notify":false}),
        );
        assert_eq!(denied["isError"], true, "{mode}: {denied}");
        assert!(!denied.to_string().contains("SECRET"));
        success(invoke(
            &service,
            "read",
            "ReadAgentChannel",
            json!({"channel_id":channel}),
        ));
        assert_eq!(before, fixture.journal(&main));
    }
    let mut context = fixture.context.clone();
    context.runtime_config.project.permissions.allow = vec!["ReadAgentChannel".into()];
    context.runtime_config.project.permissions.ask = vec!["ReadAgentChannel".into()];
    let service = AgentBoardMcpServer::new(context, fixture.session.clone()).unwrap();
    assert_eq!(
        invoke(
            &service,
            1,
            "ReadAgentChannel",
            json!({"channel_id":channel})
        )["isError"],
        true
    );
    success(invoke(
        &main,
        "approved",
        "PostAgentChannel",
        json!({"channel_id":channel,"message":"approved","notify":false}),
    ));
}

#[test]
fn board_mcp_retries_preserve_receipts_and_numeric_string_reconnect_identity() {
    let fixture = Fixture::new();
    fixture.launch("reader", None);
    let main = fixture.service();
    let channel = create(&main, "retry", &["reader"]);
    let input = json!({"channel_id":channel,"message":"report"});
    let first = success(invoke(&main, 7, "PostAgentChannel", input.clone()));
    assert_eq!(first["queued_count"], 1);
    let before = fixture.journal(&main);
    let replay = success(invoke(&main, 7, "PostAgentChannel", input.clone()));
    assert_eq!(first, replay);
    assert_eq!(before, fixture.journal(&main));
    assert_eq!(
        invoke(
            &main,
            7,
            "PostAgentChannel",
            json!({"channel_id":channel,"message":"changed"})
        )["isError"],
        true
    );
    assert_eq!(before, fixture.journal(&main));
    let string_id = success(invoke(&main, "7", "PostAgentChannel", input.clone()));
    assert_ne!(first["post_id"], string_id["post_id"]);
    let reconnected = fixture.service();
    let another = success(invoke(&reconnected, 7, "PostAgentChannel", input));
    assert_ne!(first["post_id"], another["post_id"]);
    let snapshot = fixture.handles().supervisor.snapshot().unwrap();
    let reader = snapshot
        .runs
        .iter()
        .find(|run| run.spec.id.as_str() == "reader")
        .unwrap();
    assert_eq!(reader.pending_messages.len(), 3);
}

#[test]
fn board_mcp_child_acl_capability_filter_identity_and_retirement() {
    let fixture = Fixture::new();
    let child = fixture.launch("child", None);
    fixture.launch("grandchild", Some(&child));
    fixture.launch("sibling", None);
    let main = fixture.service();
    let private = create(&main, "private", &["sibling"]);
    let scoped = fixture.child("child");
    assert_eq!(
        invoke(
            &scoped,
            1,
            "ReadAgentChannel",
            json!({"channel_id":private})
        )["isError"],
        true
    );
    assert_eq!(
        invoke(
            &scoped,
            2,
            "CreateAgentChannel",
            json!({"name":"escape","agent_ids":["sibling"]})
        )["isError"],
        true
    );
    let shared = create(&scoped, "scoped", &["grandchild"]);
    success(invoke(
        &scoped,
        3,
        "PostAgentChannel",
        json!({"channel_id":shared,"message":"scoped"}),
    ));
    let mut context = fixture.context.clone();
    context.agent_worker_name = Some("child".into());
    assert!(AgentBoardMcpServer::new(context.clone(), fixture.session.clone()).is_err());
    context.capability_policy = Some(poem_cli::command::AgentCapabilityPolicy {
        allowed_tools: Some(vec!["ListAgentChannels".into(), "PostAgentChannel".into()]),
        disallowed_tools: vec!["PostAgentChannel".into()],
        ..Default::default()
    });
    let limited = AgentBoardMcpServer::new(context, fixture.session.clone()).unwrap();
    assert_eq!(limited.list_tools().len(), 1);
    assert!(
        limited
            .call_tool(
                &4.into(),
                "PostAgentChannel",
                json!({"channel_id":shared,"message":"escape"})
            )
            .is_err()
    );
    fixture
        .handles()
        .control_plane
        .complete("finish-child", &child, None)
        .unwrap();
    assert!(scoped.list_tools().is_empty());
    assert_eq!(
        invoke(&scoped, 5, "ListAgentChannels", json!({}))["isError"],
        true
    );
    assert!(fixture.child_result("missing").is_err());
    fixture
        .context
        .session_agent_state
        .close_parent(fixture.session.as_str())
        .unwrap();
    assert!(main.list_tools().is_empty());
    assert_eq!(
        invoke(&main, 6, "ListAgentChannels", json!({}))["isError"],
        true
    );
}

impl Fixture {
    fn child_result(&self, name: &str) -> Result<AgentBoardMcpServer, String> {
        let mut context = self.context.clone();
        context.agent_worker_name = Some(name.into());
        context.capability_policy = Some(poem_cli::command::AgentCapabilityPolicy::default());
        AgentBoardMcpServer::new(context, self.session.clone())
    }
}

#[test]
fn board_mcp_rejects_identity_arguments_and_keeps_sessions_isolated() {
    let fixture = Fixture::new();
    let main = fixture.service();
    let channel = create(&main, "isolated", &[]);
    let other_session = SessionId::new(format!("other-{}", uuid::Uuid::new_v4())).unwrap();
    let other = AgentBoardMcpServer::new(fixture.context.clone(), other_session).unwrap();
    assert_eq!(
        success(invoke(&other, 1, "ListAgentChannels", json!({})))["count"],
        0
    );
    assert_eq!(
        invoke(&other, 2, "ReadAgentChannel", json!({"channel_id":channel}))["isError"],
        true
    );
    let before = fixture.journal(&main);
    for input in [
        json!({"session_id":"other"}),
        json!({"caller":"sibling"}),
        json!({"workspace":"C:/"}),
        json!([]),
    ] {
        assert!(
            main.call_tool(&3.into(), "ListAgentChannels", input)
                .is_err()
        );
    }
    assert_eq!(before, fixture.journal(&main));
    for id in [
        "",
        ".",
        "..",
        "../escape",
        "C:\\escape",
        "x/y",
        "x\\y",
        "x\n",
        " ",
        "合法",
    ] {
        if let Ok(session) = SessionId::new(id) {
            assert!(
                AgentBoardMcpServer::new(fixture.context.clone(), session).is_err(),
                "{id}"
            );
        }
    }
}

#[test]
fn board_mcp_shared_subscription_description_thread_read_and_restart() {
    let fixture = Fixture::new();
    fixture.launch("reader", None);
    let main = fixture.service();
    let channel = create(&main, "collab", &[]);
    success(invoke(
        &main,
        1,
        "UpsertAgentChannel",
        json!({"channel_id":channel,"description":"Collaboration"}),
    ));
    success(invoke(
        &main,
        2,
        "SubscribeAgentChannel",
        json!({"channel_id":channel,"agent_id":"reader"}),
    ));
    let post = success(invoke(
        &main,
        3,
        "PostAgentChannel",
        json!({"channel_id":channel,"message":"Root report","notify":false}),
    ));
    success(invoke(
        &main,
        4,
        "SetAgentChannelSubscriptions",
        json!({"channel_id":channel,"agent_id":"reader","mode":"independent","channel_posts":false,"thread_roots":[post["post_id"]]}),
    ));
    success(invoke(
        &main,
        5,
        "PostAgentChannel",
        json!({"channel_id":channel,"message":"Reply report","reply_to":post["post_id"]}),
    ));
    let page = success(invoke(
        &main,
        6,
        "ReadAgentChannel",
        json!({"channel_id":channel,"view":"threads","query":"Reply"}),
    ));
    assert_eq!(page["total_threads"], 1);
    let before = fixture.journal(&main);
    // Independent registry reconstructs from the verified journal, no workers.
    let mut fresh = fixture.context.clone();
    fresh.session_agent_state = poem_cli::session_agent_state::SessionAgentStateRegistry::default();
    let restored = AgentBoardMcpServer::new(fresh, fixture.session.clone()).unwrap();
    assert_eq!(
        success(invoke(
            &restored,
            6,
            "ReadAgentChannel",
            json!({"channel_id":channel,"view":"threads","query":"Reply"})
        )),
        page
    );
    assert_eq!(before, fixture.journal(&main));
    success(invoke(
        &main,
        7,
        "UnsubscribeAgentChannel",
        json!({"channel_id":channel,"agent_id":"reader"}),
    ));
    let catalog = success(invoke(&restored, 8, "ListAgentChannels", json!({})));
    assert_eq!(catalog["channels"][0]["description"], "Collaboration");
    assert_eq!(catalog["channels"][0]["active_member_count"], 0);
}
