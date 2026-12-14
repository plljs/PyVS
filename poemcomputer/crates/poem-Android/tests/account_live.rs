//! 账号登录联调:真实服务器。需显式运行:
//!   HAPPY_LIVE_URL=http://host:port cargo test -p poem-Android --test account_live -- --ignored --nocapture
//!
//! 电脑端用 Rust 注册并建会话;"手机"用同一账号密码登录(不配对),
//! 取到会话后用自己推导的 content 私钥解开 dataKey,再解密会话元信息。

use poem_android::crypto;
use poem_android::login;
use poem_android::session::{HappySession, SessionMeta};
use serde_json::Value;
use sha2::Digest;

#[tokio::test]
#[ignore]
async fn same_account_sees_computer_session_without_pairing() {
    let base = std::env::var("HAPPY_LIVE_URL").expect("设置 HAPPY_LIVE_URL");
    let user = format!("rs{:08x}", rand::random::<u32>());
    let pw = "Passw0rd-live";

    // 电脑:注册 → 建会话
    // 验证码一次性:每次登录/注册前都要取新的并手动输入(见 `ask_captcha`)。
    let dev = login::DeviceInfo::this_device();
    let cap = ask_captcha(&base).await;
    let pc = login::register(&base, &user, pw, &cap, &dev)
        .await
        .expect("register");
    let meta = SessionMeta {
        path: "D:/work".into(),
        host: "TEST-PC".into(),
        home_dir: "C:/Users/t".into(),
        name: Some("account-live".into()),
        os: Some("windows".into()),
        machine_id: None,
        desktop: true,
    };
    let session = HappySession::connect(&pc.credentials, meta)
        .await
        .expect("connect");
    let sid = session.session_id().to_string();

    // 手机:同账号密码登录,没有扫码配对
    let cap = ask_captcha(&base).await;
    let phone = match login::login(&base, &user, pw, &cap, &dev)
        .await
        .expect("login")
    {
        login::LoginStep::Done(o) => o,
        _ => panic!("unexpected 2fa"),
    };
    assert_eq!(
        phone.credentials.content_public_key, pc.credentials.content_public_key,
        "两端推导出同一个 content 公钥"
    );

    let http = reqwest::Client::new();
    let list: Value = http
        .get(format!("{base}/v1/sessions"))
        .bearer_auth(&phone.credentials.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let item = list["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == sid)
        .expect("手机看到了电脑建的会话");

    // 用手机侧的 content 私钥解 dataKey,再解 metadata
    let master = phone_master(&base, &user, pw, &ask_captcha(&base).await).await;
    // boxSeedKeypair:私钥 = SHA-512(seed)[..32](与 login::box_seed_public_key 同一步)
    let seed = login::derive_key(&master, "Happy EnCoder", &["content"]);
    let sk_bytes: [u8; 32] = sha2::Sha512::digest(seed)[..32].try_into().unwrap();
    let (sk, pk) = crypto::box_keypair(sk_bytes);
    assert_eq!(
        pk.as_bytes(),
        &phone.credentials.content_pub().unwrap().as_bytes()[..],
        "私钥与公钥对应"
    );
    let wrapped = crypto::unb64(item["dataEncryptionKey"].as_str().unwrap()).unwrap();
    assert_eq!(wrapped[0], 0);
    let data_key: [u8; 32] = crypto::box_decrypt(&sk, &wrapped[1..])
        .expect("dataKey 能解开")
        .try_into()
        .unwrap();
    let meta_plain = crypto::decrypt(
        &data_key,
        &crypto::unb64(item["metadata"].as_str().unwrap()).unwrap(),
    )
    .expect("metadata 能解密");
    assert_eq!(meta_plain["host"], "TEST-PC");
    println!("phone decrypted session metadata: {meta_plain}");
}

/// 取验证码,SVG 存到临时文件,从标准输入读答案(需 `--nocapture`)。
async fn ask_captcha(base: &str) -> login::Captcha {
    use std::io::BufRead;
    let (id, svg) = login::fetch_captcha(base).await.expect("captcha");
    let path = std::env::temp_dir().join(format!("poem-live-captcha-{id}.svg"));
    std::fs::write(&path, svg).unwrap();
    println!("验证码图片: {} ;输入验证码后回车:", path.display());
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).unwrap();
    login::Captcha {
        id,
        code: line.trim().to_string(),
    }
}

/// 重新走一遍登录拿 masterSecret(login() 只返回 Credentials,不暴露主密钥)。
async fn phone_master(base: &str, user: &str, pw: &str, cap: &login::Captcha) -> [u8; 32] {
    let http = reqwest::Client::new();
    let ticket = login::verify_captcha(base, cap, login::CaptchaScene::Login)
        .await
        .expect("verify");
    let s: Value = http
        .post(format!("{base}/v1/login/salt"))
        .json(&serde_json::json!({"username": user}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let s = s.get("data").unwrap_or(&s).clone();
    let salt = crypto::unb64(s["salt"].as_str().unwrap()).unwrap();
    let (auth, wrap) = login::derive_keys(pw, &salt, s["iterations"].as_u64().unwrap() as u32);
    let v: Value = http
        .post(format!("{base}/v1/login/login"))
        .json(&serde_json::json!({"username": user, "authKey": crypto::b64(&auth), "captchaTicket": ticket,
            "deviceId": login::device_id(), "deviceName": "live-test", "platform": "windows"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    login::unwrap_secret(&wrap, v["wrappedSecret"].as_str().unwrap()).unwrap()
}
