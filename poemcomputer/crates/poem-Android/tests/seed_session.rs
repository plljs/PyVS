//! 联调辅助:用已有账号登录并建一个"电脑会话",保持几十秒,方便手机端观察。
//!   HAPPY_LIVE_URL=... SEED_USER=... SEED_PASS=... cargo test -p poem-Android --test seed_session -- --ignored --nocapture
use poem_android::login;
use poem_android::session::{HappySession, RpcExt, SessionMeta};
use serde_json::json;
use std::sync::Arc;

#[tokio::test]
#[ignore]
async fn seed_computer_session() {
    let base = std::env::var("HAPPY_LIVE_URL").expect("HAPPY_LIVE_URL");
    let user = std::env::var("SEED_USER").expect("SEED_USER");
    let pass = std::env::var("SEED_PASS").expect("SEED_PASS");
    // 验证码一次性:取一张,SVG 存临时文件,从标准输入读答案。
    let (id, svg) = login::fetch_captcha(&base).await.expect("captcha");
    let path = std::env::temp_dir().join(format!("poem-seed-captcha-{id}.svg"));
    std::fs::write(&path, svg).unwrap();
    println!("验证码图片: {} ;输入验证码后回车:", path.display());
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    let captcha = login::Captcha {
        id,
        code: line.trim().to_string(),
    };
    let out = match login::login(
        &base,
        &user,
        &pass,
        &captcha,
        &login::DeviceInfo::this_device(),
    )
    .await
    .expect("login")
    {
        login::LoginStep::Done(o) => o,
        _ => panic!("账号开了两步验证,此辅助测试不支持"),
    };
    let meta = SessionMeta {
        path: "D:/work/demo".into(),
        host: "WIN-PC".into(),
        home_dir: "C:/Users/me".into(),
        name: Some("PoemAI · WIN-PC".into()),
        os: Some("windows".into()),
        machine_id: None,
        desktop: true,
    };
    // 模拟 PoemAI GUI 注册的电脑级 RPC:手机靠它列出电脑上的真实会话
    let handler: poem_android::session::RpcFn = Arc::new(|name: String, _p| {
        Box::pin(async move {
            match name.as_str() {
                "sessions.list" => json!({"sessions": [
                    {"id": "demo-1", "title": "示例会话:修复登录页", "status": "idle", "updated_at": "2026-11-04T07:30:00Z"},
                    {"id": "demo-2", "title": "示例会话:部署服务器", "status": "running", "updated_at": "2026-11-04T07:35:00Z"},
                ]}),
                _ => json!({"error": "unsupported in test"}),
            }
        })
    });
    let ext = RpcExt {
        methods: vec!["sessions.list".into()],
        handler,
    };
    let session = HappySession::connect_with(&out.credentials, meta, Some(ext))
        .await
        .expect("connect");
    println!("session up: {}", session.session_id());
    tokio::time::sleep(std::time::Duration::from_secs(600)).await;
    session.close().await;
}
