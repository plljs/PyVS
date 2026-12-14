use super::*;
use std::io::{Read, Write};

#[tokio::test]
#[ignore = "requires explicit live account credentials in environment"]
async fn live_new_api_read_only() {
    let username = std::env::var("POEM_APICLUB_TEST_USERNAME").expect("test username");
    let password = std::env::var("POEM_APICLUB_TEST_PASSWORD").expect("test password");
    let session = AccountSession::login(&username, &password, None)
        .await
        .unwrap();
    let catalog = session.pricing().await.unwrap();
    let mut fetched = 0;
    let mut usable = 0;
    let mut model_count = 0;
    for page in 1..=1000 {
        let tokens = session.token_page(page).await.unwrap();
        assert!(!tokens.items.is_empty() || tokens.total == 0);
        fetched += tokens.items.len();
        for token in tokens.items {
            if token.unavailable_reason(0).is_some() {
                continue;
            }
            let models = catalog.models_for(&token).unwrap();
            if models.is_empty() {
                continue;
            }
            let key = session.token_key(token.id).await.unwrap();
            assert!(key.starts_with("sk-") && key.len() > 10);
            usable += 1;
            model_count += models.len();
        }
        if fetched >= tokens.total {
            break;
        }
        assert!(page < 1000);
    }
    println!(
        "Live read-only validation: {fetched} tokens, {usable} usable, {model_count} allowed model entries; no credentials saved"
    );
}

fn token() -> AccountToken {
    serde_json::from_value(json!({"id":7,"user_id":42,"name":"Example","status":1,"expired_time":-1,"remain_quota":100,"used_quota":20,"unlimited_quota":false,"group":"standard","model_limits_enabled":false,"model_limits":""})).unwrap()
}

fn catalog() -> PricingCatalog {
    serde_json::from_value(json!({
        "data":[
            {"model_name":"chat","quota_type":0,"billing_mode":"tiered_expr","billing_expr":"p * 2 + c * 10","model_ratio":1,"enable_groups":["standard"],"supported_endpoint_types":["openai"]},
            {"model_name":"gpt-image","quota_type":1,"model_price":1,"enable_groups":["standard","premium"],"supported_endpoint_types":["image-generation","openai"]},
            {"model_name":"private","quota_type":0,"enable_groups":["premium"],"supported_endpoint_types":["openai"]}
        ],
        "group_ratio":{"standard":0.1,"premium":2},"usable_group":{"standard":"Standard","premium":"Premium"},"auto_groups":["standard"],
        "supported_endpoint":{"openai":{"path":"/v1/chat/completions","method":"POST"},"image-generation":{"path":"/v1/images/generations","method":"POST"}}
    })).unwrap()
}

#[test]
fn groups_limits_prices_and_routes() {
    let c = catalog();
    let mut t = token();
    let models = c.models_for(&t).unwrap();
    assert_eq!(
        models.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
        ["chat", "gpt-image"]
    );
    assert_eq!(models[0].route.base_url, "https://ai.apiclub.top/v1");
    assert_eq!(
        models[0].pricing.billing_expr.as_deref(),
        Some("p * 2 + c * 10")
    );
    assert_eq!(models[0].pricing.price_per_request, None);
    assert_eq!(models[1].pricing.price_per_request, Some(0.1));
    assert_eq!(preferred_model(&models, None).unwrap().name, "chat");
    assert_eq!(
        preferred_model(&models, Some("gpt-image")).unwrap().name,
        "gpt-image"
    );
    t.model_limits_enabled = true;
    t.model_limits = " gpt-image, private ".into();
    assert_eq!(c.models_for(&t).unwrap().len(), 1);
    t.model_limits.clear();
    assert!(c.models_for(&t).unwrap().is_empty());
}

#[test]
fn auto_group_scope_is_not_all_groups() {
    let c = catalog();
    let mut t = token();
    t.group = "auto".into();
    let models = c.models_for(&t).unwrap();
    assert_eq!(models.len(), 2);
    assert!(models[1].pricing.price_per_request.is_none());
    t.auto_groups = Some(vec!["premium".into()]);
    let models = c.models_for(&t).unwrap();
    assert_eq!(models.len(), 2);
    assert!(!models.iter().any(|m| m.name == "chat"));
    t.auto_groups = Some(vec![]);
    assert!(c.models_for(&t).unwrap().is_empty());
}

#[test]
fn token_availability_and_key_normalization() {
    let mut t = token();
    assert_eq!(t.unavailable_reason(100), None);
    t.remain_quota = 0;
    assert_eq!(t.unavailable_reason(100), Some("quota"));
    t.unlimited_quota = true;
    assert_eq!(t.unavailable_reason(100), None);
    t.expired_time = 100;
    assert_eq!(t.unavailable_reason(100), Some("expired"));
    t.status = 2;
    assert_eq!(t.unavailable_reason(100), Some("disabled"));
    assert_eq!(normalize_key("abc").unwrap(), "sk-abc");
    assert_eq!(normalize_key("sk-abc").unwrap(), "sk-abc");
    for key in ["", "***abc", "abc...", "a b"] {
        assert!(normalize_key(key).is_err());
    }
}

#[test]
fn invalid_routes_and_prices_fail_closed() {
    for path in [
        "//evil.example/v1/chat/completions",
        "/../v1/chat/completions",
        "/v1/chat/completions?x=1",
        "/v1/%2e/chat/completions",
    ] {
        let mut c = catalog();
        c.supported_endpoint.get_mut("openai").unwrap().path = path.into();
        assert!(c.models_for(&token()).is_err());
    }
    let mut c = catalog();
    c.group_ratio.insert("standard".into(), -1.0);
    assert!(c.models_for(&token()).is_err());
    let mut c = catalog();
    c.data[0].supported_endpoint_types = vec!["unknown".into()];
    assert_eq!(c.models_for(&token()).unwrap().len(), 1);
}

// A real HTTP client against a local server verifies cookies are captured and reused,
// rather than accepting a client implementation that only passes JSON parsing tests.
#[tokio::test]
async fn login_session_reuses_cookies_and_reveals_key_by_id() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        for step in 0..4 {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut raw = Vec::new();
            let mut buf = [0; 4096];
            loop {
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0);
                raw.extend_from_slice(&buf[..n]);
                if let Some(end) = raw.windows(4).position(|v| v == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&raw[..end]);
                    let len = headers
                        .lines()
                        .find_map(|l| {
                            l.to_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if raw.len() >= end + 4 + len {
                        break;
                    }
                }
            }
            let request = String::from_utf8(raw).unwrap();
            let lower = request.to_lowercase();
            let (body, cookies) = match step {
                0 => {
                    assert!(request.starts_with("POST /api/user/login?turnstile="));
                    assert!(request.contains("\"username\":\"example\""));
                    (
                        json!({"success":true,"data":{"access_token":"test-bearer","user":{"id":42,"username":"example","group":"standard"}}}),
                        "Set-Cookie: new_api_has_session=1; Path=/; HttpOnly\r\nSet-Cookie: new_api_refresh=test-refresh; Path=/; HttpOnly\r\n",
                    )
                }
                1 => {
                    assert!(request.starts_with("GET /api/pricing "));
                    (
                        serde_json::to_value(catalog_for_http()).unwrap(),
                        "Set-Cookie: new_api_refresh=rotated; Path=/; HttpOnly\r\n",
                    )
                }
                2 => {
                    assert!(request.starts_with("GET /api/token/?p=1&size=20 "));
                    assert!(request.contains("new_api_refresh=rotated"));
                    (
                        json!({"success":true,"data":{"page":1,"page_size":20,"total":1,"items":[{"id":7,"user_id":42,"name":"Example","status":1,"remain_quota":1,"used_quota":0,"unlimited_quota":false,"group":"","model_limits_enabled":false,"model_limits":"","key":"masked***"}]}}),
                        "",
                    )
                }
                _ => {
                    assert!(request.starts_with("POST /api/token/7/key "));
                    (
                        json!({"success":true,"data":{"key":"complete-test-key"}}),
                        "",
                    )
                }
            };
            if step > 0 {
                assert!(lower.contains("authorization: bearer test-bearer"));
                assert!(request.contains("new_api_has_session=1"));
            }
            let body = body.to_string();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n{cookies}Content-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    let session = AccountSession::login_at(&origin, "example", "test-password", None)
        .await
        .unwrap();
    let catalog = session.pricing().await.unwrap();
    let page = session.token_page(1).await.unwrap();
    assert_eq!(page.items[0].group, "standard");
    assert!(catalog.models_for(&page.items[0]).unwrap().is_empty());
    assert_eq!(session.token_key(7).await.unwrap(), "sk-complete-test-key");
    server.join().unwrap();
}

fn catalog_for_http() -> Value {
    json!({"success":true,"data":[],"group_ratio":{},"usable_group":{},"supported_endpoint":{}})
}

#[tokio::test]
async fn http_success_does_not_override_application_error() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let mut buf = [0; 4096];
        let _ = s.read(&mut buf).unwrap();
        let body = r#"{"success":false,"message":"invalid credentials"}"#;
        write!(s,"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
    });
    assert!(
        AccountSession::login_at(&origin, "example", "wrong", None)
            .await
            .is_err()
    );
    server.join().unwrap();
}
