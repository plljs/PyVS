//! 自动化真实服务器联调(测试专用)。验证码答案由 `CAPTCHA_ANSWER_CMD` 指定的命令给出,
//! 该命令收到验证码 id 作为唯一参数,标准输出即答案(测试里用只读脚本从服务器 Redis 取)。
//!
//!   HAPPY_LIVE_URL=http://host:port CAPTCHA_ANSWER_CMD="python D:/poem/.tools/captcha_answer.py" \
//!     cargo test -p poem-Android --test auto_live -- --ignored --nocapture --test-threads=1
//!
//! 覆盖:真实 Rust 电脑端代码走"取验证码 → 统一核验 → 注册/登录";令牌被服务器撤销后,
//! 会话层应停止重连并给出"令牌被拒"信号(不再无限重试)。

use poem_android::login::{self, DeviceInfo};
use poem_android::session::{HappySession, SessionMeta};
use serde_json::{Value, json};
use std::time::Duration;

fn base() -> String {
    std::env::var("HAPPY_LIVE_URL").expect("HAPPY_LIVE_URL")
}

async fn answer_captcha() -> login::Captcha {
    let (id, _svg) = login::fetch_captcha(&base()).await.expect("fetch captcha");
    let cmd = std::env::var("CAPTCHA_ANSWER_CMD").expect("CAPTCHA_ANSWER_CMD");
    let mut parts = cmd.split_whitespace();
    let prog = parts.next().unwrap();
    let out = std::process::Command::new(prog)
        .args(parts)
        .arg(&id)
        .output()
        .expect("run answer cmd");
    login::Captcha {
        id,
        code: String::from_utf8_lossy(&out.stdout).trim().to_string(),
    }
}

fn meta() -> SessionMeta {
    SessionMeta {
        path: "D:/work".into(),
        host: "AUTO-PC".into(),
        home_dir: "C:/Users/t".into(),
        name: Some("auto-live".into()),
        os: Some("windows".into()),
        machine_id: None,
        desktop: true,
    }
}

#[tokio::test]
#[ignore]
async fn register_login_and_token_revocation_stops_the_session() {
    let base = base();
    let user = format!("al{:08x}", rand::random::<u32>());
    let pw = "Passw0rd-auto";
    let dev = DeviceInfo::this_device();

    // 1. 验证码错:核验失败,且不会发出后续请求(返回 captcha_invalid)
    let (id, _) = login::fetch_captcha(&base).await.unwrap();
    let wrong = login::Captcha {
        id,
        code: "zzzz".into(),
    };
    let err = login::register(&base, &user, pw, &wrong, &dev)
        .await
        .err()
        .expect("wrong captcha must fail");
    match &err {
        poem_android::HappyError::Api { status, code, .. } => {
            assert_eq!(*status, 422);
            assert_eq!(code.as_deref(), Some("captcha_invalid"));
            assert!(login::error_message_key(*status, code.as_deref()).contains("aptcha"));
        }
        other => panic!("expected an API error, got: {other}"),
    }

    // 2. 验证码对:注册成功即已登录
    let cap = answer_captcha().await;
    let reg = login::register(&base, &user, pw, &cap, &dev)
        .await
        .expect("register");
    assert_eq!(reg.username, user);
    assert!(!reg.credentials.token.is_empty());

    // 3. 重复注册 -> 用户名已占用
    let cap = answer_captcha().await;
    let dup = login::register(&base, &user, pw, &cap, &dev)
        .await
        .err()
        .expect("duplicate must fail");
    assert!(format!("{dup}").contains("409"), "expected 409, got: {dup}");

    // 4. 登录(同账号第二台设备)
    let dev2 = DeviceInfo {
        id: format!("{:032x}", rand::random::<u128>()),
        name: "second".into(),
        platform: "windows".into(),
        os_name: None,
        os_version: None,
        app_version: None,
        user_agent: None,
        mac: None,
    };
    let cap = answer_captcha().await;
    let step = login::login(&base, &user, pw, &cap, &dev2)
        .await
        .expect("login");
    let second = match step {
        login::LoginStep::Done(o) => o,
        _ => panic!("unexpected 2fa"),
    };
    assert_eq!(
        second.credentials.content_public_key,
        reg.credentials.content_public_key
    );

    // 5. 电脑端会话建立后,服务器撤销这台设备:会话层必须发出"令牌被拒"信号并停止重连
    let session = HappySession::connect(&reg.credentials, meta())
        .await
        .expect("connect");
    let mut rejected = session.rejected();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!*rejected.borrow(), "not rejected while the token is valid");

    let http = reqwest::Client::new();
    let devs: Value = http
        .get(format!("{base}/v1/account/devices"))
        .bearer_auth(&second.credentials.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let first = devs["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] != "second")
        .expect("first device")
        .clone();
    let del = http
        .delete(format!("{base}/v1/account/devices/{}", first["id"]))
        .bearer_auth(&second.credentials.token)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert!(del.status().is_success(), "remove device: {}", del.status());

    let got = tokio::time::timeout(Duration::from_secs(40), async {
        while !*rejected.borrow() {
            if rejected.changed().await.is_err() {
                break;
            }
        }
        *rejected.borrow()
    })
    .await
    .expect("rejected signal within 40s");
    assert!(
        got,
        "session must report the token as rejected after the device was removed"
    );
    println!("session reported token rejection");
}
