use poem_mcp::{McpProvider, McpRequestControl, RealMcpProvider};
use std::{fs, time::Duration};
fn fixture(label: &str, version: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("poem-audit-{}-{}.py", std::process::id(), label));
    let script=r#"import sys,json
for line in sys.stdin:
 r=json.loads(line)
 if 'id' not in r: continue
 m=r['method'];p=r.get('params') or {}
 if m=='initialize': result={'protocolVersion':'VERSION','serverInfo':{'name':'audit','version':'1'},'capabilities':{'tools':{}}}
 elif m=='tools/list':
  result={'tools':[{'name':'second' if p.get('cursor') else 'first','inputSchema':{'type':'object'}}]}
  if not p.get('cursor'):result['nextCursor']='page-2'
 elif m=='tools/call':result={'content':[{'type':'text','text':'ok'}]}
 else:result={}
 print(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':result}),flush=True)
"#.replace("VERSION",version);
    fs::write(&path, script).unwrap();
    path
}
#[test]
fn controlled_and_plain_connections_collect_all_pages() {
    let script = fixture("pages", "2025-06-18");
    let args = vec!["-u".into(), script.display().to_string()];
    let mut normal = RealMcpProvider::stdio_with_args("python", args.clone())
        .with_timeout(Duration::from_secs(5));
    normal.connect().unwrap();
    let normal_count = normal.list_tools_metadata().unwrap().len();
    drop(normal);
    let mut controlled =
        RealMcpProvider::stdio_with_args("python", args).with_timeout(Duration::from_secs(5));
    controlled
        .connect_with_control(&McpRequestControl::default())
        .unwrap();
    let controlled_count = controlled.list_tools_metadata().unwrap().len();
    drop(controlled);
    fs::remove_file(script).unwrap();
    println!(
        "AUDIT pagination normal={} controlled={}",
        normal_count, controlled_count
    );
    assert_eq!(normal_count, 2);
    assert_eq!(
        controlled_count, 2,
        "All connection paths must collect every page"
    );
}
#[test]
fn unsupported_negotiated_version_is_rejected() {
    let script = fixture("version", "2099-01-01");
    let mut provider =
        RealMcpProvider::stdio_with_args("python", vec!["-u".into(), script.display().to_string()])
            .with_timeout(Duration::from_secs(5));
    let accepted = provider
        .connect_with_control(&McpRequestControl::default())
        .is_ok();
    drop(provider);
    fs::remove_file(script).unwrap();
    println!("AUDIT unsupported_protocol_2099_accepted={}", accepted);
    assert!(!accepted, "Unknown negotiated versions must be rejected");
}

#[test]
fn http_negotiated_version_header_is_sent() {
    for (index, version) in ["2025-06-18", "2025-03-26"].into_iter().enumerate() {
        use std::{
            io::{BufRead, BufReader},
            process::{Command, Stdio},
        };
        let marker =
            std::env::temp_dir().join(format!("poem-audit-http-{}.txt", std::process::id()));
        let script = r#"import json,sys
from http.server import BaseHTTPRequestHandler,HTTPServer
class H(BaseHTTPRequestHandler):
 def log_message(self,*a):pass
 def do_GET(self):self.send_response(405);self.end_headers()
 def do_POST(self):
  r=json.loads(self.rfile.read(int(self.headers.get('Content-Length','0'))));m=r.get('method')
  if m=='tools/list' and self.headers.get('MCP-Protocol-Version')!=sys.argv[2]:
   open(sys.argv[1],'w').write('missing_protocol_header');status=400;body=json.dumps({'error':'MCP-Protocol-Version required'}).encode()
  elif 'id' not in r:status=202;body=b''
  else:
   status=200;result={'protocolVersion':sys.argv[2],'capabilities':{'tools':{}},'serverInfo':{'name':'strict','version':'1'}} if m=='initialize' else {'tools':[]}
   body=json.dumps({'jsonrpc':'2.0','id':r['id'],'result':result}).encode()
  self.send_response(status);self.send_header('Content-Type','application/json');self.send_header('Content-Length',str(len(body)));self.end_headers();self.wfile.write(body)
s=HTTPServer(('127.0.0.1',0),H);print(s.server_port,flush=True);s.serve_forever()
"#;
        let mut child = Command::new("python")
            .args(["-u", "-c", script, &marker.display().to_string(), version])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let mut provider = RealMcpProvider::http(format!("http://127.0.0.1:{}/mcp", line.trim()))
            .with_timeout(Duration::from_secs(3));
        let result = provider.connect_with_control(&McpRequestControl::default());
        drop(provider);

        let mut connection = poem_mcp::TransportConnection::new(
            poem_mcp::TransportConfig::streamable_http(format!(
                "http://127.0.0.1:{}/mcp",
                line.trim()
            ))
            .with_timeout(Duration::from_secs(3)),
        );
        connection.connect().unwrap();
        let initialize = poem_mcp::McpJsonRpcWireRequest::new(
            1,
            "initialize",
            Some(serde_json::json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "transport-audit", "version": "1"}
            })),
        );
        let initialize_result = if index == 0 {
            connection.send_wire_request(initialize)
        } else {
            connection.send_wire_request_with_control(initialize, &McpRequestControl::default())
        };
        assert!(initialize_result.unwrap().error.is_none());
        connection
            .send_notification(poem_mcp::McpJsonRpcWireNotification::new(
                "notifications/initialized",
                None,
            ))
            .unwrap();
        let tools_list =
            poem_mcp::McpJsonRpcWireRequest::new(2, "tools/list", Some(serde_json::json!({})));
        let tools_result = if index == 0 {
            connection.send_wire_request(tools_list)
        } else {
            connection.send_wire_request_with_control(tools_list, &McpRequestControl::default())
        };
        assert!(tools_result.unwrap().error.is_none());
        drop(connection);

        let missing = fs::read_to_string(&marker).unwrap_or_default() == "missing_protocol_header";
        let _ = child.kill();
        let _ = child.wait();
        let _ = fs::remove_file(marker);
        println!(
            "AUDIT strict_http_missing_version_header={} connect_failed={}",
            missing,
            result.is_err()
        );
        assert!(!missing);
        assert!(
            result.is_ok(),
            "Strict HTTP server rejected connection: {:?}",
            result
        );
    }
}

#[test]
fn importing_python_plugin_dependencies_does_not_mutate_the_package() {
    use std::collections::HashMap;
    let root = std::env::temp_dir().join(format!(
        "poem-import-audit-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    fs::write(root.join("dependency.py"), "value = 1\n").unwrap();
    let source = fixture("import-source", "2025-06-18");
    let original = fs::read_to_string(&source).unwrap();
    fs::remove_file(source).unwrap();
    fs::write(
        root.join("server.py"),
        format!("import dependency\n{original}"),
    )
    .unwrap();
    let env = HashMap::from([
        ("PLUGIN_ROOT".into(), root.display().to_string()),
        ("PYTHONDONTWRITEBYTECODE".into(), "0".into()),
    ]);
    let mut provider = RealMcpProvider::stdio_with_args_and_env(
        "python",
        vec!["-u".into(), root.join("server.py").display().to_string()],
        env,
    )
    .with_timeout(Duration::from_secs(5));
    provider
        .connect_with_control(&McpRequestControl::default())
        .unwrap();
    drop(provider);
    assert!(
        !root.join("__pycache__").exists(),
        "Implicit Python imports must not invalidate plugin content grants"
    );
}
