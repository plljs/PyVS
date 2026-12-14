use poem_plugin_sdk::{Server, serde_json::json, text};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    Server::new("rust-echo","1.0.0").tool("echo", "Echo text from a Rust plugin",
        json!({"type":"object","properties":{"text":{"type":"string"}},"required":["text"],"additionalProperties":false}),
        |args| {
            if args.as_object().is_none_or(|a| a.len()!=1) { return Err("Expected one text argument".into()); }
            args["text"].as_str().map(text).ok_or_else(|| "Expected text".into())
        })?.run()?;
    Ok(())
}
