//! Standards-compliant MCP stdio server entry point.
//!
//! The loop intentionally owns the wire framing and lifecycle state.  It never writes
//! diagnostics to stdout, so it can be launched directly by MCP clients.

use crate::{
    McpJsonRpcHandler, McpJsonRpcId, McpJsonRpcMessage, McpJsonRpcWireRequest,
    McpJsonRpcWireResponse, McpRegistry,
};
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};

pub const MCP_PROTOCOL_2025_06_18: &str = "2025-06-18";
pub const MCP_PROTOCOL_2026_07_28: &str = "2026-07-28";
pub const MAX_STDIO_MESSAGE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct StdioServerConfig {
    pub server_name: String,
    pub server_version: String,
    pub max_message_bytes: usize,
}

impl Default for StdioServerConfig {
    fn default() -> Self {
        Self {
            server_name: "PoemAI".into(),
            server_version: env!("CARGO_PKG_VERSION").into(),
            max_message_bytes: MAX_STDIO_MESSAGE_BYTES,
        }
    }
}

/// Host-bound executable tools. The host owns caller identity, authorization and
/// storage; JSON-RPC arguments never establish that authority. One service
/// instance belongs to one stdio connection.
pub trait StdioToolService {
    fn list_tools(&self) -> Vec<Value>;
    /// Protocol/argument errors use Err; execution failures use an MCP
    /// tools/call result with isError=true.
    fn call_tool(&self, id: &McpJsonRpcId, name: &str, arguments: Value) -> Result<Value, String>;
}

pub fn run_stdio_server_with_service(
    service: &dyn StdioToolService,
    config: StdioServerConfig,
) -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    run_stdio_server_io_with_service(stdin.lock(), stdout.lock(), service, config)
}

/// Uses exactly the same framing and lifecycle as the executable stdio entry.
pub fn run_stdio_server_io_with_service<R: BufRead, W: Write>(
    input: R,
    output: W,
    service: &dyn StdioToolService,
    config: StdioServerConfig,
) -> io::Result<()> {
    run_stdio_server_io_inner(
        input,
        output,
        McpRegistry::new(crate::AuthPolicy::default()),
        config,
        Some(service),
    )
}

pub fn run_stdio_server(registry: McpRegistry) -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    run_stdio_server_io(
        stdin.lock(),
        stdout.lock(),
        registry,
        StdioServerConfig::default(),
    )
}

pub fn run_stdio_server_with_registry(
    registry: McpRegistry,
    config: StdioServerConfig,
) -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    run_stdio_server_io(stdin.lock(), stdout.lock(), registry, config)
}

fn run_stdio_server_io<R: BufRead, W: Write>(
    input: R,
    output: W,
    registry: McpRegistry,
    config: StdioServerConfig,
) -> io::Result<()> {
    run_stdio_server_io_inner(input, output, registry, config, None)
}

fn run_stdio_server_io_inner<R: BufRead, W: Write>(
    mut input: R,
    mut output: W,
    registry: McpRegistry,
    config: StdioServerConfig,
    service: Option<&dyn StdioToolService>,
) -> io::Result<()> {
    let handler = McpJsonRpcHandler::new(&registry);
    let mut initialize_received = false;
    let mut initialized = false;
    let mut line = Vec::new();
    loop {
        line.clear();
        let count = input
            .by_ref()
            .take(config.max_message_bytes.saturating_add(1) as u64)
            .read_until(b'\n', &mut line)?;
        if count == 0 {
            break;
        }
        if line.len() > config.max_message_bytes {
            write_error(
                &mut output,
                McpJsonRpcId::Number(0),
                -32600,
                "MCP message exceeds configured limit",
            )?;
            // Close instead of treating the oversized frame's tail as a new
            // request. Neither buffering nor draining is attacker-unbounded.
            break;
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let value: Value = match serde_json::from_slice(line.trim_ascii()) {
            Ok(value) => value,
            Err(_) => {
                write_error(&mut output, McpJsonRpcId::Number(0), -32700, "Parse error")?;
                continue;
            }
        };
        let Some(method) = value.get("method").and_then(Value::as_str) else {
            write_error(
                &mut output,
                McpJsonRpcId::Number(0),
                -32600,
                "Invalid Request",
            )?;
            continue;
        };
        let id = value
            .get("id")
            .and_then(|v| serde_json::from_value::<McpJsonRpcId>(v.clone()).ok());
        if id.is_none() {
            // JSON-RPC notifications never receive a response, including
            // notifications/initialized.  Treat the lifecycle notification
            // as state only and silently ignore all other notifications.
            if method == "notifications/initialized"
                && initialize_received
                && value.get("jsonrpc").and_then(Value::as_str) == Some("2.0")
            {
                initialized = true;
            }
            continue;
        }
        let id = id.unwrap();
        if value.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            write_error(&mut output, id, -32600, "Invalid JSON-RPC version")?;
            continue;
        }
        if method == "initialize" {
            if initialize_received {
                write_error(&mut output, id, -32600, "initialize called more than once")?;
                continue;
            }
            initialize_received = true;
            let requested = value
                .pointer("/params/protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(MCP_PROTOCOL_2025_06_18);
            // This server implements the stateful 2025 lifecycle only.
            let protocol = match requested {
                "2024-11-05" | "2025-03-26" => requested,
                _ => MCP_PROTOCOL_2025_06_18,
            };
            write_response(
                &mut output,
                McpJsonRpcWireResponse::ok(
                    id,
                    json!({
                        "protocolVersion": protocol,
                        "capabilities": if service.is_some() {json!({"tools":{}})} else {json!({"tools": {}, "resources": {}, "prompts": {}})},
                        "serverInfo": {"name": config.server_name, "version": config.server_version}
                    }),
                ),
            )?;
            continue;
        }
        if !initialize_received || !initialized {
            write_error(&mut output, id, -32002, "Server not initialized")?;
            continue;
        }
        let request: McpJsonRpcWireRequest = match serde_json::from_value(value.clone()) {
            Ok(request) => request,
            Err(_) => {
                write_error(&mut output, id, -32600, "Invalid Request")?;
                continue;
            }
        };
        if let Some(service) = service {
            let params = request.params.unwrap_or_else(|| json!({}));
            let result = match method {
                "ping" => Ok(json!({})),
                "tools/list" => {
                    if !params.is_object() || params.get("cursor").is_some() {
                        Err("This tool catalog does not accept pagination cursors".into())
                    } else {
                        Ok(json!({"tools":service.list_tools()}))
                    }
                }
                "tools/call" => match (
                    params.get("name").and_then(Value::as_str),
                    params.get("arguments"),
                ) {
                    (Some(name), None) => service.call_tool(&id, name, json!({})),
                    (Some(name), Some(arguments)) if arguments.is_object() => {
                        service.call_tool(&id, name, arguments.clone())
                    }
                    _ => {
                        Err("tools/call requires name:string and optional arguments:object".into())
                    }
                },
                _ => {
                    write_error(&mut output, id, -32601, "Method not found")?;
                    continue;
                }
            };
            write_response(
                &mut output,
                match result {
                    Ok(result) => McpJsonRpcWireResponse::ok(id, result),
                    Err(error) => McpJsonRpcWireResponse::error(id, -32602, error),
                },
            )?;
            continue;
        }
        let internal = crate::McpJsonRpcRequest {
            id: request.id.as_stable_string(),
            method: request.method,
            params_json: request.params.unwrap_or_else(|| json!({})).to_string(),
        };
        let response = match method {
            "ping" => McpJsonRpcWireResponse::ok(id, json!({})),
            _ => {
                let result = handler.handle(internal, None);
                let parsed: Value =
                    serde_json::from_str(result.result_json.as_deref().unwrap_or("{}"))
                        .unwrap_or_else(|_| json!({"content":[]}));
                match result.error {
                    Some(error) => {
                        let code = if matches!(
                            method,
                            "tools/list"
                                | "tools/call"
                                | "resources/list"
                                | "resources/read"
                                | "resources/templates/list"
                                | "prompts/list"
                                | "prompts/get"
                        ) {
                            -32602
                        } else {
                            -32601
                        };
                        McpJsonRpcWireResponse::error(id, code, error)
                    }
                    None => McpJsonRpcWireResponse::ok(id, parsed),
                }
            }
        };
        write_response(&mut output, response)?;
    }
    Ok(())
}

fn write_response<W: Write>(output: &mut W, response: McpJsonRpcWireResponse) -> io::Result<()> {
    serde_json::to_writer(&mut *output, &McpJsonRpcMessage::Response(response))
        .map_err(io::Error::other)?;
    output.write_all(b"\n")?;
    output.flush()
}

fn write_error<W: Write>(
    output: &mut W,
    id: McpJsonRpcId,
    code: i64,
    message: &str,
) -> io::Result<()> {
    write_response(output, McpJsonRpcWireResponse::error(id, code, message))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct Service(std::cell::Cell<usize>);
    impl StdioToolService for Service {
        fn list_tools(&self) -> Vec<Value> {
            vec![json!({"name":"real","inputSchema":{"type":"object"}})]
        }
        fn call_tool(
            &self,
            id: &McpJsonRpcId,
            name: &str,
            arguments: Value,
        ) -> Result<Value, String> {
            if name != "real" {
                return Err("Unknown tool".into());
            }
            self.0.set(self.0.get() + 1);
            Ok(
                json!({"content":[{"type":"text","text":arguments.to_string()}],"structuredContent":{"id":id},"isError":false}),
            )
        }
    }

    #[test]
    fn executable_service_keeps_lifecycle_arguments_ids_and_errors() {
        let frames = [
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"1.0","id":0,"method":"initialize"}),
            json!({"jsonrpc":"2.0","id":1,"method":"initialize"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"real"}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":"3","method":"tools/call","params":{"name":"real","arguments":{"text":"hello"}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/list","params":{"cursor":"bad"}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"real","arguments":null}}),
            json!({"jsonrpc":"2.0","id":6,"method":"resources/list"}),
            json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"unknown"}}),
            json!({"jsonrpc":"2.0","id":8,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","method":"tools/call","params":{"name":"real"}}),
        ];
        let input = frames
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        let service = Service(std::cell::Cell::new(0));
        let mut output = Vec::new();
        run_stdio_server_io_with_service(
            Cursor::new(input),
            &mut output,
            &service,
            StdioServerConfig::default(),
        )
        .unwrap();
        let rows = output
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 9);
        assert_eq!(rows[0]["error"]["code"], -32600);
        assert_eq!(rows[1]["result"]["capabilities"], json!({"tools":{}}));
        assert_eq!(rows[2]["error"]["code"], -32002);
        assert_eq!(rows[3]["id"], "3");
        assert_eq!(rows[3]["result"]["structuredContent"]["id"], "3");
        assert_eq!(rows[4]["error"]["code"], -32602);
        assert_eq!(rows[5]["error"]["code"], -32602);
        assert_eq!(rows[6]["error"]["code"], -32601);
        assert_eq!(rows[7]["error"]["code"], -32602);
        assert_eq!(rows[8]["result"]["tools"], json!(service.list_tools()));
        assert_eq!(
            service.0.get(),
            1,
            "only one initialized, valid request was executed"
        );
    }

    #[test]
    fn oversized_frames_stop_with_bounded_reading_even_for_whitespace() {
        for input in [vec![b' '; 4096], vec![b'x'; 4096]] {
            let mut reader = Cursor::new(input);
            let mut output = Vec::new();
            run_stdio_server_io(
                &mut reader,
                &mut output,
                McpRegistry::new(crate::AuthPolicy::default()),
                StdioServerConfig {
                    max_message_bytes: 32,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(reader.position(), 33);
            let response: Value = serde_json::from_slice(&output).unwrap();
            assert_eq!(response["error"]["code"], -32600);
        }
    }
    #[test]
    fn stdio_lifecycle_negotiates_and_rejects_pre_initialize_calls() {
        let input = Cursor::new(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\",\"params\":{}}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2026-07-28\"}}\n{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n{\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\",\"params\":{\"progressToken\":\"test\"}}\n{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"ping\"}\n".to_vec());
        let mut output = Vec::new();
        run_stdio_server_io(
            input,
            &mut output,
            McpRegistry::new(crate::AuthPolicy::default()),
            StdioServerConfig::default(),
        )
        .unwrap();
        let lines: Vec<Value> = output
            .split(|b| *b == b'\n')
            .filter(|l| !l.is_empty())
            .map(|l| serde_json::from_slice(l).unwrap())
            .collect();
        assert_eq!(lines[0]["error"]["code"], -32002);
        assert_eq!(
            lines[1]["result"]["protocolVersion"],
            MCP_PROTOCOL_2025_06_18
        );
        assert_eq!(lines.len(), 3, "notifications must not produce responses");
        assert_eq!(lines[2]["result"], json!({}));
    }
}
