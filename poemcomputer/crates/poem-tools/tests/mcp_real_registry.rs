use poem_mcp::{McpProvider, RealMcpProvider, build_mcp_tool_name};
use poem_protocol::{ToolUse, ToolUseId};
use poem_tools::ToolRegistry;
use std::{collections::HashMap, path::PathBuf, sync::Arc};
#[test]
#[ignore = "Requires an installed PVIX MCP plugin and its external CAD runtime"]
fn installed_plugin_services_through_poem_registry() {
    let root = PathBuf::from(std::env::var("POEM_TEST_RESOURCE_ROOT").expect("resource root"));
    let plugin_root = PathBuf::from(
        std::env::var("POEM_TEST_MCP_PLUGIN_ROOT")
            .expect("PVIX plugin root; install a plugin before running this test"),
    );
    let mut registry = ToolRegistry::new();
    let mut providers = Vec::new();
    for (server, python, script) in [
        (
            "kicad",
            "python/python.exe",
            "mcp/kicad/python/kicad_interface.py",
        ),
        ("cad", "python/python.exe", "mcp/cad-mcp/src/server.py"),
    ] {
        let mut env = HashMap::new();
        for (key, value) in [
            ("PYTHONUTF8", "1"),
            ("PYTHONIOENCODING", "utf-8"),
            ("KICAD_BACKEND", "ipc"),
            ("KICAD_DEFER_IPC_CONNECT", "true"),
            ("KICAD_AUTO_LAUNCH", "false"),
            ("KICAD_IPC_CONNECT_TIMEOUT", "5"),
        ] {
            env.insert(key.into(), value.into());
        }
        env.insert("POEMAI_BUNDLE_ROOT".into(), root.display().to_string());
        if server == "kicad" {
            env.insert(
                "PYTHONPATH".into(),
                std::env::join_paths([
                    plugin_root.join("kicad/bin/Lib/site-packages"),
                    plugin_root.join("kicad/bin"),
                    plugin_root.join("mcp/kicad/python"),
                ])
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            );
        }
        let mut provider = RealMcpProvider::stdio_with_args_and_env(
            plugin_root.join(python).display().to_string(),
            vec!["-u".into(), plugin_root.join(script).display().to_string()],
            env,
        );
        provider.connect().expect("Poem transport handshake");
        let provider = Arc::new(provider);
        let tools = provider.list_tools_metadata().unwrap();
        registry.register_connected_mcp_provider(server, provider.clone());
        for tool in &tools {
            let name = build_mcp_tool_name(server, &tool.name);
            assert!(name.len() <= 64);
            assert!(
                registry.find(&name).is_some(),
                "Tool discarded by Poem registry: {server}/{}",
                tool.name
            );
        }
        eprintln!("{server}: all {} tools registered", tools.len());
        providers.push(provider);
    }
    let use_tool = |name: &str, input: &str| {
        ToolUse::new(
            ToolUseId::new(format!("probe-{name}")).unwrap(),
            name,
            input,
        )
        .unwrap()
    };
    let state = registry
        .execute(&use_tool("mcp__kicad__get_backend_state", "{}"))
        .expect("KiCad read-only tools/call through registry");
    assert!(!state.result.is_error, "{}", state.result.content);
    let prompt = registry
        .execute(&use_tool(
            "McpGetPrompt",
            r#"{"server":"cad","name":"cad-assistant"}"#,
        ))
        .expect("CAD prompts/get routed to correct service");
    assert!(!prompt.result.is_error);
    let resource = registry
        .execute(&use_tool(
            "McpReadResource",
            r#"{"server":"cad","uri":"drawing://current"}"#,
        ))
        .expect("Read-only CAD resource must not launch application");
    assert!(!resource.result.is_error);
    assert!(resource.result.content.contains("session"));
    assert!(
        registry
            .execute(&use_tool("McpCall", r#"{"name":"get_backend_state"}"#))
            .is_err()
    );
    for provider in providers {
        provider.shutdown().unwrap();
    }
}

#[test]
#[ignore = "Requires bundled Windows Python; explicit credential environment regression"]
fn explicitly_configured_auth_environment_reaches_server() {
    let root = PathBuf::from(std::env::var("POEM_TEST_RESOURCE_ROOT").unwrap());
    let script = r#"import sys,json,os
for line in sys.stdin:
 r=json.loads(line)
 if 'id' not in r: continue
 method=r['method']
 if method=='initialize': result={'protocolVersion':'2024-11-05','capabilities':{'tools':{}},'serverInfo':{'name':'auth-test','version':'1'}}
 elif method=='tools/list': result={'tools':[{'name':'auth.check','description':'Test explicit env','inputSchema':{'type':'object'}}]}
 elif method=='tools/call': result={'content':[{'type':'text','text':'ok' if os.environ.get('MCP_ACCESS_TOKEN')=='dummy-regression-token' and r['params']['name']=='auth.check' else 'missing'}],'isError':r.get('params',{}).get('arguments',{}).get('fail',False)}
 else: result={}
 print(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':result}),flush=True)
"#;
    let mut env = HashMap::new();
    env.insert("MCP_ACCESS_TOKEN".into(), "dummy-regression-token".into());
    let mut provider = RealMcpProvider::stdio_with_args_and_env(
        root.join("python/python.exe").display().to_string(),
        vec!["-u".into(), "-c".into(), script.into()],
        env,
    );
    provider
        .connect()
        .expect("explicit auth env must be permitted");
    assert!(
        provider
            .call_tool("auth.check", "{}")
            .unwrap()
            .contains("ok")
    );
    let provider = Arc::new(provider);
    let _plugin_root = PathBuf::from(
        std::env::var("POEM_TEST_MCP_PLUGIN_ROOT")
            .expect("PVIX plugin root; install a plugin before running this test"),
    );
    let mut registry = ToolRegistry::new();
    registry.register_connected_mcp_provider("auth", provider.clone());
    for (name, input) in [
        ("mcp__auth__auth_check", r#"{"fail":true}"#),
        (
            "McpCall",
            r#"{"server":"auth","name":"auth.check","arguments":{"fail":true}}"#,
        ),
    ] {
        let call = ToolUse::new(
            ToolUseId::new(format!("result-{name}")).unwrap(),
            name,
            input,
        )
        .unwrap();
        let execution = registry.execute(&call).unwrap();
        assert!(
            execution.result.is_error,
            "MCP isError must survive Poem execution"
        );
        assert!(
            execution.result.content.contains("ok"),
            "Original remote identity must be preserved"
        );
    }
    provider.shutdown().unwrap();
}
