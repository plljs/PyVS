//! `poem Androidlogin`：把本机 PoemAI 会话接到 Happy 手机 App。
//!
//! 流程：读取/建立凭据（账号登录）→ 建会话 → 循环：手机发来的消息交给 `QueryProcessor`，
//! 事件推回手机，工具权限由手机审批，手机点"停止"取消当前查询。Ctrl+C 正常收尾。

use poem_android::cli_args::{self, Action, Args};
use poem_android::credentials::Credentials;
use poem_android::envelope::TurnStatus;
use poem_android::session::{HappySession, SessionMeta};
use poem_android::{HappyError, login};
use poem_config::ConfigOverrides;
use poem_gui_core::permission::{PermissionDecision, PermissionResolution};
use poem_gui_core::query::{QueryOrigin, QueryProcessor, QueryRequest};
use poem_gui_core::runtime::GuiRuntime;
use poem_protocol::QueryEvent;
use std::sync::Arc;
use std::time::Duration;

fn main() {
    if !poem_hardening::may_start_process() {
        eprintln!("安全加固未能应用，拒绝启动 poem-android。请修复此环境后重试。");
        std::process::exit(1);
    }

    let raw: Vec<String> = std::env::args().skip(1).collect();
    // 兼容 `poem-android Androidlogin ...` 与直接 `poem-android ...` 两种调用。
    let raw = match raw.first().map(String::as_str) {
        Some("Androidlogin") => raw[1..].to_vec(),
        _ => raw,
    };
    let args = match cli_args::parse(&raw, std::env::var("HAPPY_SERVER_URL").ok().as_deref()) {
        Ok(a) => a,
        Err(HappyError::Usage(text)) if raw.iter().any(|a| a == "-h" || a == "--help") => {
            println!("{text}");
            std::process::exit(0);
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let code = rt.block_on(run(args));
    std::process::exit(code);
}

fn creds_path() -> Result<std::path::PathBuf, HappyError> {
    Credentials::default_path().ok_or_else(|| HappyError::Credentials("找不到用户数据目录".into()))
}

async fn run(args: Args) -> i32 {
    match run_inner(args).await {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("错误: {e}");
            1
        }
    }
}

async fn run_inner(args: Args) -> Result<(), HappyError> {
    let path = creds_path()?;
    match args.action {
        Action::Status => {
            match Credentials::load(&path) {
                Ok(c) => println!(
                    "已登录: 服务器 {}\n凭据文件: {}",
                    c.server_url,
                    path.display()
                ),
                Err(_) => println!(
                    "未登录。运行 `poem Androidlogin --user <用户名>` 登录（首次可加 --register 注册）。"
                ),
            }
            return Ok(());
        }
        Action::Logout => {
            login::clear_username();
            match std::fs::remove_file(&path) {
                Ok(()) => println!("已删除本机凭据: {}", path.display()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    println!("本机没有保存的凭据。")
                }
                Err(e) => return Err(HappyError::Credentials(e.to_string())),
            }
            return Ok(());
        }
        Action::Serve | Action::Relogin => {}
    }

    // 复用凭据：服务器必须一致，否则 token 对不上。
    let existing = if args.action == Action::Relogin {
        None
    } else {
        Credentials::load(&path).ok()
    };
    let creds = match existing {
        Some(c) if c.server_url == args.server => {
            println!(
                "使用已保存的登录（{}）。需要换账号请加 --relogin。",
                c.server_url
            );
            c
        }
        other => {
            if other.is_some() {
                println!("已保存的登录属于另一台服务器，重新登录。");
            }
            let username = match &args.username {
                Some(u) => u.clone(),
                None => prompt_line("用户名: ")?,
            };
            let password = match &args.password {
                Some(p) => p.clone(),
                None => prompt_line("密码: ")?,
            };
            // 验证码:自己向服务器取,把 SVG 存成临时文件让用户打开查看,输入后由 login/register 统一核验。
            let captcha = prompt_captcha(&args.server).await?;
            let device = login::DeviceInfo::this_device();
            let outcome = if args.register {
                login::register(&args.server, &username, &password, &captcha, &device).await?
            } else {
                match login::login(&args.server, &username, &password, &captcha, &device).await? {
                    login::LoginStep::Done(o) => o,
                    login::LoginStep::TwoFactor(p) => {
                        let code = prompt_line("两步验证码: ")?;
                        login::login_2fa(&args.server, &p, &code).await?
                    }
                }
            };
            outcome.credentials.save(&path)?;
            login::save_username(&outcome.username)?;
            println!(
                "已登录账号 {}，凭据已保存: {}",
                outcome.username,
                path.display()
            );
            outcome.credentials
        }
    };

    serve(&creds, &args).await
}

/// 取一张验证码,SVG 写到临时目录并打印路径,提示用户输入。
async fn prompt_captcha(server: &str) -> Result<login::Captcha, HappyError> {
    let (id, svg) = login::fetch_captcha(server).await?;
    let path = std::env::temp_dir().join(format!("poem-captcha-{}.svg", std::process::id()));
    std::fs::write(&path, svg)
        .map_err(|e| HappyError::Usage(format!("无法保存验证码图片: {e}")))?;
    println!("验证码图片已保存: {}(用浏览器打开查看)", path.display());
    let code = prompt_line("验证码: ");
    let _ = std::fs::remove_file(&path);
    Ok(login::Captcha {
        id,
        code: code?.trim().to_string(),
    })
}

fn prompt_line(label: &str) -> Result<String, HappyError> {
    use std::io::{BufRead, Write};
    print!("{label}");
    std::io::stdout().flush().ok();
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| HappyError::Usage(e.to_string()))?;
    let line = line.trim_end_matches(['\r', '\n']).to_string();
    if line.is_empty() {
        return Err(HappyError::Usage(
            "需要输入账号信息，或用 --user / --password 指定".into(),
        ));
    }
    Ok(line)
}

fn host_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "unknown".into())
}

async fn serve(creds: &Credentials, args: &Args) -> Result<(), HappyError> {
    let cwd = match &args.cwd {
        Some(p) => p.clone(),
        None => std::env::current_dir().map_err(|e| HappyError::Credentials(e.to_string()))?,
    };
    let home = dirs::home_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let meta = SessionMeta {
        path: cwd.to_string_lossy().into_owned(),
        host: host_name(),
        home_dir: home,
        name: cwd.file_name().map(|n| n.to_string_lossy().into_owned()),
        os: Some(std::env::consts::OS.into()),
        machine_id: None,
        desktop: false,
    };
    let mut session = HappySession::connect(creds, meta).await?;
    println!(
        "会话已建立 ({})。在手机上发消息即可；Ctrl+C 退出。",
        session.session_id()
    );

    let mut inbox = session.user_messages().expect("user_messages 只取一次");
    let mut abort = session.abort_signal();
    let session = Arc::new(session);
    let runtime = Arc::new(GuiRuntime::new(Some(cwd.to_string_lossy().into_owned())));

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => { println!("\n正在退出…"); break; }
            msg = inbox.recv() => {
                let Some(prompt) = msg else { break };
                run_turn(&session, &runtime, &cwd, prompt, &mut abort).await;
            }
        }
    }
    match Arc::try_unwrap(session) {
        Ok(s) => s.close().await,
        Err(_) => eprintln!("会话仍被引用，跳过优雅关闭"),
    }
    Ok(())
}

/// 执行手机发来的一条消息。查询期间手机的"停止"会取消它；任何结局都会收尾轮次。
async fn run_turn(
    session: &Arc<HappySession>,
    runtime: &Arc<GuiRuntime>,
    cwd: &std::path::Path,
    prompt: String,
    abort: &mut tokio::sync::watch::Receiver<u64>,
) {
    // 手机消息可能带控制前缀(目标会话 / 所选供应商 / 附件引用):先拆掉,不能把它们当提示词发给模型。
    let (target, rest) = poem_android::session::split_target(&prompt);
    let (_model, rest) = poem_android::session::split_model(rest);
    let (refs, text) = poem_android::attachments::split_attachments(rest);
    let target = target.map(str::to_string);
    session.set_target(target.clone());
    let prompt = if refs.is_empty() {
        text.to_string()
    } else {
        let results = session
            .fetch_attachments(&refs, &poem_android::attachments::attachments_dir(cwd))
            .await;
        let (mut saved, mut failed) = (Vec::new(), Vec::new());
        for r in results {
            match r {
                Ok(s) => saved.push(s),
                Err(e) => failed.push(e.to_string()),
            }
        }
        poem_android::attachments::compose_query(text, &saved, &failed).0
    };
    let Some(lease) = runtime.try_start_query() else {
        eprintln!("上一条查询仍在运行，忽略新消息");
        session.notify(
            target.as_deref(),
            "电脑正在处理别的任务,这条消息未执行,请稍后重发",
        );
        return;
    };
    let query_id = lease.id;
    let token = lease.token.clone();
    println!("▶ 收到手机消息（{} 个字符）", prompt.chars().count());

    // 权限回调是同步 Fn：用 block_in_place 桥接手机审批（异步），取消时立即拒绝。
    let perm_session = session.clone();
    let perm_cancel = token.clone();
    let handle = tokio::runtime::Handle::current();
    let processor = QueryProcessor::with_workspace_and_overrides(
        runtime.clone(),
        cwd.to_path_buf(),
        ConfigOverrides::default(),
    )
    .with_permission_callback_and_cancellation(
        Arc::new(move |tool_use_id, tool_name, input, _updates, _worker| {
            if perm_cancel.is_cancelled() {
                return PermissionResolution::new(PermissionDecision::Deny);
            }
            let s = perm_session.clone();
            let (id, name, input) = (
                tool_use_id.to_string(),
                tool_name.to_string(),
                input.clone(),
            );
            let decision = tokio::task::block_in_place(|| {
                handle.block_on(async move { s.request_permission(&id, &name, input).await })
            });
            PermissionResolution::new(if decision.is_allow() {
                PermissionDecision::AllowOnce
            } else {
                PermissionDecision::Deny
            })
        }),
        token.clone(),
    );

    let emit_session = session.clone();
    let request = QueryRequest {
        origin: QueryOrigin::Human,
        prompt,
        user_content: Vec::new(),
        session_id: None,
        history: Vec::new(),
    };
    let query = processor.process_with_callback(request, move |ev: &QueryEvent| {
        // 权限事件由 request_permission 自己走 agentState，不重复推送。
        if !matches!(ev, QueryEvent::PermissionRequested { .. }) {
            emit_session.emit(ev);
        }
    });
    tokio::pin!(query);

    let baseline = *abort.borrow_and_update();
    let status = loop {
        tokio::select! {
            res = &mut query => break match res { Ok(_) => TurnStatus::Completed, Err(e) => { eprintln!("查询失败: {e}"); session.notify(target.as_deref(), &format!("命令行端执行失败: {e}")); TurnStatus::Failed } },
            changed = abort.changed() => {
                if changed.is_ok() && *abort.borrow() != baseline {
                    println!("■ 手机请求停止");
                    token.cancel();
                    // 等查询自己收尾（协作式取消）；最多等 15 秒，避免卡死。
                    let _ = tokio::time::timeout(Duration::from_secs(15), &mut query).await;
                    break TurnStatus::Cancelled;
                }
            }
        }
    };
    runtime.end_query_if(query_id);
    session.finish_turn(status);
    session.set_target(None);
    println!("✔ 本轮结束");
}
