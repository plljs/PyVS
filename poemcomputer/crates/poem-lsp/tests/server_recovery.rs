//! Native fixture avoids depending on an installed language server or shell.
use poem_lsp::{LspServerConfig, LspServerManager};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, Read, Write};
use std::path::Path;

fn main() {
    if std::env::args().any(|arg| arg == "--lsp-fixture") {
        run_fixture();
        return;
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(check_server_recovery());
    println!("LSP process reuse, crash recovery, document replay, and RPC error tests passed");
}

fn run_fixture() {
    if Path::new("fail-start").exists() {
        std::process::exit(78);
    }
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let mut documents = BTreeMap::<String, Value>::new();
    loop {
        let mut length = None;
        loop {
            let mut header = String::new();
            if input.read_line(&mut header).unwrap_or(0) == 0 {
                return;
            }
            if header.trim().is_empty() {
                break;
            }
            if let Some(value) = header.strip_prefix("Content-Length:") {
                length = Some(value.trim().parse::<usize>().unwrap());
            }
        }
        let mut bytes = vec![0; length.unwrap()];
        if input.read_exact(&mut bytes).is_err() {
            return;
        }
        let message: Value = serde_json::from_slice(&bytes).unwrap();
        let method = message["method"].as_str().unwrap_or("");
        let document = &message["params"]["textDocument"];
        match method {
            "textDocument/didOpen" => {
                let uri = document["uri"].as_str().unwrap().to_string();
                assert!(!documents.contains_key(&uri), "duplicate didOpen");
                documents.insert(uri, document.clone());
            }
            "textDocument/didChange" => {
                let previous = documents
                    .get_mut(document["uri"].as_str().unwrap())
                    .unwrap();
                assert!(document["version"].as_i64() > previous["version"].as_i64());
                previous["version"] = document["version"].clone();
                previous["text"] = message["params"]["contentChanges"][0]["text"].clone();
            }
            "textDocument/didClose" => {
                documents.remove(document["uri"].as_str().unwrap());
            }
            "fixture/crash" => std::process::exit(77),
            "exit" => return,
            _ => {}
        }
        let Some(id) = message.get("id") else {
            continue;
        };
        let response = match method {
            "fixture/error" => json!({"jsonrpc":"2.0", "id":id,
                "error":{"code":-32601,"message":"unsupported fixture method"}}),
            "fixture/malformed" => json!({"jsonrpc":"2.0", "id":-1, "result":null}),
            "initialize" => json!({"jsonrpc":"2.0", "id":id, "result":{"capabilities":{}}}),
            _ => json!({"jsonrpc":"2.0", "id":id,
                "result":{"pid":std::process::id(),"documents":documents}}),
        };
        let body = response.to_string();
        write!(output, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        output.flush().unwrap();
        if method == "fixture/exit-after-response" {
            return;
        }
    }
}

async fn state(manager: &LspServerManager, file: &Path) -> Value {
    manager
        .execute_async(file, "fixture/state", json!({}))
        .await
        .unwrap()["result"]
        .clone()
}

async fn check_server_recovery() {
    let workspace = tempfile::tempdir().unwrap();
    let file = workspace.path().join("main.fixture");
    let other_file = workspace.path().join("other.fixture");
    let uri = url::Url::from_file_path(&file).unwrap().to_string();
    let manager = LspServerManager::new();
    manager
        .register(LspServerConfig {
            language_id: "fixture".into(),
            command: std::env::current_exe()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            args: vec!["--lsp-fixture".into()],
            extensions: vec!["fixture".into()],
            root_uri: Some(
                url::Url::from_directory_path(workspace.path())
                    .unwrap()
                    .to_string(),
            ),
        })
        .await;

    manager
        .did_open(&file, "fixture", "initial 你好")
        .await
        .unwrap();
    let first = state(&manager, &file).await;
    assert_eq!(first["documents"][&uri]["text"], "initial 你好");
    let pid = first["pid"].clone();
    assert_eq!(
        state(&manager, &file).await["pid"],
        pid,
        "healthy server was restarted"
    );
    manager.did_change(&file, "edited 🙂").await.unwrap();
    manager.did_change(&file, "latest 你好").await.unwrap();
    assert_eq!(
        state(&manager, &file).await["documents"][&uri]["version"],
        3
    );
    manager
        .did_open(&file, "fixture", "reopened text")
        .await
        .unwrap();
    assert_eq!(
        state(&manager, &file).await["documents"][&uri]["version"],
        4
    );

    let error = manager
        .execute_async(&file, "fixture/error", json!({}))
        .await
        .unwrap_err();
    assert!(error.contains("unsupported fixture method"));
    assert_eq!(
        state(&manager, &file).await["pid"],
        pid,
        "RPC error restarted a healthy process"
    );

    assert!(
        manager
            .execute_async(&file, "fixture/crash", json!({}))
            .await
            .is_err()
    );
    assert_eq!(manager.status().await[0].1, "failed");
    let restarted = state(&manager, &file).await;
    assert_ne!(restarted["pid"], pid);
    assert_eq!(restarted["documents"][&uri]["text"], "reopened text");
    assert_eq!(restarted["documents"][&uri]["version"], 4);

    manager
        .did_open(&other_file, "fixture", "close before restart")
        .await
        .unwrap();
    assert!(
        manager
            .execute_async(&file, "fixture/crash", json!({}))
            .await
            .is_err()
    );
    manager.did_close(&other_file).await.unwrap();
    std::fs::write(workspace.path().join("fail-start"), "").unwrap();
    assert!(
        manager
            .did_change(&file, "retained during failed startup")
            .await
            .is_err()
    );
    std::fs::remove_file(workspace.path().join("fail-start")).unwrap();
    let restarted = state(&manager, &file).await;
    assert_eq!(restarted["documents"].as_object().unwrap().len(), 1);
    assert_eq!(
        restarted["documents"][&uri]["text"],
        "retained during failed startup"
    );
    manager
        .did_change(&file, "version after restart")
        .await
        .unwrap();
    assert_eq!(
        state(&manager, &file).await["documents"][&uri]["version"],
        6
    );

    let pid = state(&manager, &file).await["pid"].clone();
    assert!(
        manager
            .execute_async(&file, "fixture/malformed", json!({}))
            .await
            .is_err()
    );
    assert_ne!(state(&manager, &file).await["pid"], pid);
    let response = manager
        .execute_async(&file, "fixture/exit-after-response", json!({}))
        .await
        .unwrap();
    let pid = response["result"]["pid"].clone();
    for _ in 0..100 {
        if manager.status().await[0].1 == "disconnected" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(manager.status().await[0].1, "disconnected");
    assert_ne!(state(&manager, &file).await["pid"], pid);
    manager.did_close(&file).await.unwrap();
    assert_eq!(state(&manager, &file).await["documents"], json!({}));
    manager.shutdown_all().await;
}
