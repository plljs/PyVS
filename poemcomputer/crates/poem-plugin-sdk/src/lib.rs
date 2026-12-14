//! Small Rust tool-plugin SDK. Plugins are independent MCP stdio executables.
//! Handlers are synchronous; use a full MCP SDK for async streaming/resources/prompts.
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, Read, Write},
};

pub use serde_json;
type Handler = Box<dyn Fn(Value) -> Result<Value, String> + Send + Sync>;
struct Tool {
    declaration: Value,
    handler: Handler,
}
pub struct Server {
    name: String,
    version: String,
    tools: BTreeMap<String, Tool>,
}

pub fn text(value: impl Into<String>) -> Value {
    json!({"content":[{"type":"text","text":value.into()}],"isError":false})
}

impl Server {
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            tools: BTreeMap::new(),
        }
    }
    /// Handlers validate argument semantics. Schemas are sent to the client unchanged.
    pub fn tool(
        mut self,
        name: &str,
        description: &str,
        schema: Value,
        handler: impl Fn(Value) -> Result<Value, String> + Send + Sync + 'static,
    ) -> Result<Self, String> {
        if name.is_empty()
            || self.tools.contains_key(name)
            || schema.get("type").and_then(Value::as_str) != Some("object")
        {
            return Err(
                "tool name must be unique and input schema must be an object schema".into(),
            );
        }
        self.tools.insert(
            name.into(),
            Tool {
                declaration: json!({"name":name,"description":description,"inputSchema":schema}),
                handler: Box::new(handler),
            },
        );
        Ok(self)
    }
    fn error(id: Value, code: i32, message: &str) -> Value {
        json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
    }
    pub fn dispatch(&self, request: Value) -> Option<Value> {
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        if !request.is_object()
            || request.get("jsonrpc") != Some(&json!("2.0"))
            || !request.get("method").is_some_and(Value::is_string)
            || !(id.is_null() || id.is_string() || id.is_number())
        {
            return Some(Self::error(Value::Null, -32600, "Invalid request"));
        }
        // Notifications never receive a response; server does not advertise async execution.
        if request.get("id").is_none() {
            return None;
        }
        let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
        let result = match request["method"].as_str().unwrap() {
            "initialize" => {
                let requested = params["protocolVersion"].as_str().unwrap_or("");
                let version = if ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"]
                    .contains(&requested)
                {
                    requested
                } else {
                    "2025-11-25"
                };
                json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":self.name,"version":self.version}})
            }
            "ping" => json!({}),
            "tools/list" => {
                if params.get("cursor").is_some() {
                    return Some(Self::error(id, -32602, "Invalid cursor"));
                }
                json!({"tools":self.tools.values().map(|t| t.declaration.clone()).collect::<Vec<_>>()})
            }
            "tools/call" => {
                let Some(tool) = params["name"]
                    .as_str()
                    .and_then(|name| self.tools.get(name))
                else {
                    return Some(Self::error(id, -32602, "Unknown tool"));
                };
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                if !args.is_object() {
                    return Some(Self::error(id, -32602, "Arguments must be an object"));
                }
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    (tool.handler)(args)
                })) {
                    Ok(Ok(value)) if value.get("content").is_some_and(Value::is_array) => value,
                    Ok(Ok(_)) => {
                        json!({"content":[{"type":"text","text":"Handler returned an invalid tool result"}],"isError":true})
                    }
                    Ok(Err(error)) => {
                        json!({"content":[{"type":"text","text":error}],"isError":true})
                    }
                    Err(_) => {
                        json!({"content":[{"type":"text","text":"Tool handler panicked"}],"isError":true})
                    }
                }
            }
            _ => return Some(Self::error(id, -32601, "Method not found")),
        };
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
    /// EOF shuts down cleanly. Bound input/output to keep malformed peers from exhausting memory.
    pub fn serve(&self, mut input: impl BufRead, mut output: impl Write) -> io::Result<()> {
        loop {
            let mut line = Vec::new();
            let count = input
                .by_ref()
                .take(1024 * 1024 + 1)
                .read_until(b'\n', &mut line)?;
            if count == 0 {
                return Ok(());
            }
            if line.len() > 1024 * 1024 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "MCP request exceeds 1 MiB",
                ));
            }
            let response = match serde_json::from_slice(&line) {
                Ok(value) => self.dispatch(value),
                Err(_) => Some(Self::error(Value::Null, -32700, "Parse error")),
            };
            if let Some(response) = response {
                let mut bytes = serde_json::to_vec(&response)?;
                if bytes.len() > 8 * 1024 * 1024 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "MCP response exceeds 8 MiB",
                    ));
                }
                bytes.push(b'\n');
                output.write_all(&bytes)?;
                output.flush()?;
            }
        }
    }
    pub fn run(self) -> io::Result<()> {
        self.serve(io::stdin().lock(), io::stdout().lock())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn server() -> Server {
        Server::new("test", "1")
            .tool("echo", "Echo", json!({"type":"object"}), |args| {
                args["text"]
                    .as_str()
                    .map(text)
                    .ok_or_else(|| "text is required".into())
            })
            .unwrap()
    }
    #[test]
    fn real_stream_survives_parse_error_and_notifications() {
        let input = b"bad\n{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"tools/call\",\"params\":{\"name\":\"echo\",\"arguments\":{\"text\":\"ok\"}}}\n";
        let mut output = Vec::new();
        server().serve(&input[..], &mut output).unwrap();
        let lines = String::from_utf8(output).unwrap();
        let responses: Vec<Value> = lines
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(responses.len(), 2);
        assert_eq!(responses[0]["error"]["code"], -32700);
        assert_eq!(responses[1]["id"], 7);
        assert_eq!(responses[1]["result"]["content"][0]["text"], "ok");
    }
    #[test]
    fn handler_errors_and_protocol_errors_are_distinct() {
        let s = server();
        assert_eq!(
            s.dispatch(
                json!({"jsonrpc":"2.0","id":"a","method":"tools/call","params":{"name":"echo"}})
            )
            .unwrap()["result"]["isError"],
            true
        );
        assert_eq!(
            s.dispatch(
                json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"missing"}})
            )
            .unwrap()["error"]["code"],
            -32602
        );
        assert_eq!(
            s.dispatch(json!({"method":"ping","id":1})).unwrap()["error"]["code"],
            -32600
        );
    }
    #[test]
    fn input_limit_is_enforced() {
        assert!(
            server()
                .serve(&vec![b'x'; 1024 * 1024 + 1][..], Vec::new())
                .is_err()
        );
    }
}
