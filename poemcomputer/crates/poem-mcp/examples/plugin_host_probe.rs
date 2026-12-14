//! Exercise a real plugin using the same provider used by GUI and CLI.
use poem_mcp::{McpProvider, RealMcpProvider};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let command = args.next().ok_or("expected executable and arguments")?;
    let mut provider = RealMcpProvider::stdio_with_args(command, args.collect())
        .with_timeout(std::time::Duration::from_secs(10));
    provider.connect()?;
    let tools = provider.list_tools_metadata()?;
    if !tools.iter().any(|t| t.name == "echo") {
        return Err("echo tool not discovered".into());
    }
    let result = provider.call_tool("echo", r#"{"text":"插件 UTF-8 ✓"}"#)?;
    provider.disconnect();
    if !result.contains("插件 UTF-8 ✓") {
        return Err(format!("unexpected result: {result}").into());
    }
    println!("PASS real shared MCP provider: initialize, tools/list, tools/call, disconnect");
    Ok(())
}
