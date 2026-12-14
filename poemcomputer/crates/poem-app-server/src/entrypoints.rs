//! Callable service entrypoints shared by the desktop application and optional legacy binaries.

use crate::{HttpServerConfig, MemOsHttpAdapter, MemOsHttpServer, MemoryApi};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

pub async fn run_memory_http(arguments: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    if arguments.len() > 2 {
        return Err("expected [workspace] [address]".into());
    }
    let mut arguments = arguments.iter().cloned();
    let workspace = arguments
        .next()
        .map(PathBuf::from)
        .map(Ok)
        .unwrap_or_else(std::env::current_dir)?;
    let address: SocketAddr = arguments
        .next()
        .unwrap_or_else(|| "127.0.0.1:8765".into())
        .parse()?;
    let server = bind_memory_http(&workspace, address).await?;
    eprintln!("MemOS HTTP listening on {}", server.local_addr()?);
    server.run().await?;
    Ok(())
}

/// Bind an HTTP adapter in this process; the caller owns its execution and lifetime.
pub async fn bind_memory_http(
    workspace: &Path,
    address: SocketAddr,
) -> Result<MemOsHttpServer, Box<dyn std::error::Error>> {
    poem_config::cache_migration::register_process().map_err(std::io::Error::other)?;
    let database =
        poem_config::cache_migration::workspace_state_directory(&workspace).join("memory.sqlite");
    let api = MemoryApi::open(database).await?;
    let context = crate::memos_generation::context_for_workspace(&workspace)?;
    let cube_context = context.clone();
    let retriever = crate::memos_generation::configured_retriever(&context)?;
    let extractor = crate::memos_generation::configured_extractor(&context)?;
    let model =
        tokio::task::spawn_blocking(move || crate::memos_generation::configured_model(&context))
            .await??;
    let mut adapter = MemOsHttpAdapter::new(api).with_cube_context(cube_context);
    if let Some(model) = model {
        adapter = adapter.with_model(model);
    }
    if let Some(retriever) = retriever {
        adapter = adapter.with_retriever(retriever);
    }
    if let Some(extractor) = extractor {
        adapter = adapter.with_extractor(extractor);
    }
    let server =
        MemOsHttpServer::bind_with_config(address, adapter, HttpServerConfig::from_environment()?)
            .await?;
    Ok(server)
}

/// Run the JSON-RPC transport using the shared in-process application core.
pub async fn run_app_server(workspace: Option<String>) -> Result<(), Box<dyn std::error::Error>> {
    poem_telemetry::init::install_process_logging();
    poem_config::cache_migration::register_process().map_err(std::io::Error::other)?;
    crate::AppServer::new(workspace)
        .run(tokio::io::stdin(), tokio::io::stdout())
        .await?;
    Ok(())
}
