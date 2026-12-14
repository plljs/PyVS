# poem-agent-bridge

Migration adapters keep the original agent running and expose its public protocol through a shared Rust event vocabulary. They are not replacements for the original plugin ecosystems.

```rust,no_run
use poem_agent_bridge::{BridgeConfig, EngineSession, EventKind, ApprovalDecision};
# async fn example(config: BridgeConfig) -> Result<(), Box<dyn std::error::Error>> {
let mut session = EngineSession::connect(config, std::path::Path::new("./events"), None).await?;
session.start("Inspect this project").await?;
while session.running() {
    for event in session.next().await? {
        if event.kind == EventKind::ApprovalRequested {
            // Replace with a real human approval UI. Never let the model self-approve.
            session.decide(event.data["requestId"].clone(), ApprovalDecision::Deny).await?;
        }
        // Persisted before delivery; render snapshots as replacement, deltas as append.
        println!("{}", serde_json::to_string(&event)?);
    }
}
session.close();
# Ok(()) }
```

Use a run deadline around the loop. `close()` disconnects and shuts down an owned stdio child; a Gateway disconnect alone cannot confirm a remote run stopped. `cancel()` uses supported remote operations. DSH does not offer a native approval or cross-process resume API; retain the same `EngineSession` for follow-up prompts.

`poem-engine-host migrate dsh ./new-plugin` creates a self-contained MCP package. Edit engine.json and install through the existing Poem plugin manager. See `docs/agent-plugin-migration-20261008.md` in the workspace for capability boundaries and verification.
