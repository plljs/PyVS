//! app-server stdio 协议回环集成测试。
//!
//! 通过 tokio duplex 管道把入站/出站接到 `AppServer::run`，验证协议层的
//! 请求分发、响应帧和错误处理，而不触碰真实模型 provider（`query` 需要真实
//! API 配置，因此本测试只覆盖 `initialize`/`newSession`/未知方法/parse error
//! 这些不依赖 provider 的路径）。

use poem_app_server::AppServer;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// 把一组请求行写入 server 的 stdin，收集 server 写回的响应行。
async fn drive(requests: &[&str]) -> Vec<serde_json::Value> {
    let (mut client_in, server_in) = tokio::io::duplex(8192);
    let (server_out, client_out) = tokio::io::duplex(8192);

    let server = AppServer::new(None);
    let server_task = tokio::spawn(async move {
        let _ = server.run(server_in, server_out).await;
    });

    // 写入所有请求后关闭写端，触发 server 主循环退出。
    let mut payload = String::new();
    for request in requests {
        payload.push_str(request);
        payload.push('\n');
    }
    client_in.write_all(payload.as_bytes()).await.unwrap();
    client_in.shutdown().await.unwrap();
    drop(client_in);

    // 读取所有响应行。
    let mut lines = BufReader::new(client_out).lines();
    let mut responses = Vec::new();
    while let Some(line) = lines.next_line().await.unwrap() {
        if line.trim().is_empty() {
            continue;
        }
        responses.push(serde_json::from_str::<serde_json::Value>(&line).unwrap());
    }

    server_task.await.unwrap();
    responses
}

#[tokio::test]
async fn initialize_returns_server_capabilities() {
    let responses = drive(&[
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"client_name":"test"}}"#,
    ])
    .await;

    assert_eq!(responses.len(), 1);
    let result = &responses[0]["result"];
    assert_eq!(result["server_name"], "poem-app-server");
    assert!(
        result["methods"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m == "query")
    );
}

#[tokio::test]
async fn initialize_reports_the_protocol_version_whether_or_not_the_client_sends_one() {
    // 旧客户端：不带 protocol_version。必须照常成功，并且响应里带上版本。
    // 带更高版本的客户端：server 不拒绝，只如实报告自己实际使用的版本。
    let responses = drive(&[
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"client_name":"old"}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"initialize"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"initialize","params":{"client_name":"new","protocol_version":1}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"initialize","params":{"client_name":"future","protocol_version":99}}"#,
    ])
    .await;

    assert_eq!(responses.len(), 4);
    for response in &responses {
        assert!(
            response.get("error").is_none(),
            "must not reject: {response}"
        );
        assert_eq!(response["result"]["protocol_version"], 1, "{response}");
        // 既有字段原样保留。
        assert_eq!(response["result"]["server_name"], "poem-app-server");
        assert!(response["result"]["methods"].as_array().is_some());
    }
}

#[test]
fn protocol_version_is_backward_and_forward_compatible_on_the_wire() {
    use poem_app_server::protocol::{InitializeParams, InitializeResult, PROTOCOL_VERSION};

    assert_eq!(PROTOCOL_VERSION, 1);

    // 旧客户端发来的请求（没有 protocol_version）仍能解析，且不会凭空多出字段。
    let old_request: InitializeParams =
        serde_json::from_str(r#"{"client_name":"x","client_version":"1"}"#).unwrap();
    assert_eq!(old_request.protocol_version, None);
    let echoed = serde_json::to_value(&old_request).unwrap();
    assert!(echoed.get("protocol_version").is_none(), "{echoed}");

    // 旧 server 的响应（没有 protocol_version）仍能解析，版本缺省为 1。
    let old_response: InitializeResult =
        serde_json::from_str(r#"{"server_name":"s","server_version":"0.1","methods":["query"]}"#)
            .unwrap();
    assert_eq!(old_response.protocol_version, 1);

    // 未知字段被忽略：未来的 server 加了新字段，当前客户端不会因此失败。
    let future_response: InitializeResult = serde_json::from_str(
        r#"{"server_name":"s","server_version":"9","protocol_version":2,"methods":[],"brand_new_field":true}"#,
    )
    .unwrap();
    assert_eq!(future_response.protocol_version, 2);
}

#[tokio::test]
async fn unknown_method_returns_method_not_found() {
    let responses = drive(&[r#"{"jsonrpc":"2.0","id":7,"method":"bogus","params":{}}"#]).await;

    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0]["id"], 7);
    assert_eq!(responses[0]["error"]["code"], -32601);
}

#[tokio::test]
async fn parse_error_is_reported_for_malformed_json() {
    let responses = drive(&[r#"{"jsonrpc":"2.0","id":1,"method":"#]).await;

    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0]["error"]["code"], -32700);
}

#[tokio::test]
async fn shutdown_terminates_loop_after_response() {
    let responses = drive(&[
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"shutdown"}"#,
        // 该请求在 shutdown 之后，不应被处理。
        r#"{"jsonrpc":"2.0","id":3,"method":"initialize"}"#,
    ])
    .await;

    // 只应看到 initialize(1) 和 shutdown(2) 的响应，没有 id=3。
    let ids: Vec<i64> = responses.iter().filter_map(|r| r["id"].as_i64()).collect();
    assert!(ids.contains(&1));
    assert!(ids.contains(&2));
    assert!(!ids.contains(&3));
}

#[tokio::test]
async fn query_with_invalid_params_returns_invalid_params() {
    // query 缺少 prompt 字段 → INVALID_PARAMS，不触及 provider。
    let responses =
        drive(&[r#"{"jsonrpc":"2.0","id":9,"method":"query","params":{"session_id":"s1"}}"#]).await;

    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0]["id"], 9);
    assert_eq!(responses[0]["error"]["code"], -32602);
}
