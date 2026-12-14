//! GUI 常驻的手机中继会话。
//!
//! 手机的会话列表来自中继上的 `/v1/sessions`，而会话只有在电脑端调用
//! `HappySession::connect` 时才会创建。GUI 配对只保存凭据，如果不在这里建会话，
//! 手机就会一直显示“该电脑没有任何会话”。
//!
//! 行为：有凭据就连（启动时、配对成功后），连不上按退避重试，断开（凭据被删）时关闭。
//! 手机发来的消息交给 `QueryProcessor`，事件推回手机，工具权限由手机审批。
//!
//! ## 子 Agent 控制协议(手机 RPC)
//!
//! 所有方法经中继 RPC 调用,params 为 JSON 对象。成功返回下表的结果;失败统一返回 `{"error": "<说明>"}`。
//!
//! | 方法 | params | 结果 |
//! |---|---|---|
//! | `subagent.list` | `{id}` 主会话 id | `{agents: [AgentStatus], capabilities: {interrupt: true}}` |
//! | `subagent.transcript` | `{id}` 主会话 id, `agentId` | `{agentId, messages: [{role, text}], warnings, truncated}` |
//! | `subagent.continue` | `{sessionId, workerId, message}` | `{ok: true}` |
//! | `subagent.stop` | `{sessionId, workerId}` | `{ok: true}` |
//! | `subagent.resume` | `{sessionId, workerId}` | `{ok: true}` |
//! | `subagent.interrupt` | `{sessionId, workerId}` | `{ok: true}` |
//!
//! - `sessionId` 是子 Agent 所属的主会话 id(必填);`workerId` 是子 Agent 的 id(必填)。
//! - `subagent.continue` 的 `message` 必填,去掉空白后不能为空,UTF-8 字节数上限 32768;超出直接拒绝,不截断。
//!   已完成的子 Agent 会被重新打开并执行,运行中或暂停中的会排队;暂停后必须显式 resume 才执行。
//! - `AgentStatus` 字段为 snake_case,手机用到的有 `id`、`status`、`role`、`session_id`。
//!   `status` 取值:`pending`/`running`/`working`/`waiting`/`waiting_for_message` 为运行中(可 stop、可 continue 排队);
//!   `completed` 可 continue(重新打开);`failed`/`stopped`/`killed`/`cancelled` 为终态,不可 stop/continue。
//!   `subagent.resume` 只对有可恢复后台任务的子 Agent 成功,否则返回电脑端的错误原文。
//!   `subagent.interrupt` 只暂停有完整恢复元数据的后台任务,不终止它或级联暂停后代。
//!   客户端仅在 list 返回 capabilities.interrupt=true 时显示新增暂停操作,以兼容旧电脑端。
//! - 错误:
//!   - `missing sessionId` / `missing workerId` / `missing message`:必填参数缺失或为空。
//!   - `message too long (max 32768 bytes)`:消息超长。
//!   - `worker not found in parent session`:`workerId` 不属于该 `sessionId` 的子 Agent(协调者 Agent 不可经手机控制)。
//!   - 其它为电脑端桥接层返回的错误原文(如子 Agent 已终止、没有可恢复的任务)。
//!
//! 同一套校验与桥接调用与电脑界面的 `continue_agent_worker` / `stop_agent_worker` / `resume_agent_worker` / `interrupt_agent_worker` 相同。

use poem_android::credentials::Credentials;
use poem_android::envelope::TurnStatus;
use poem_android::relay_queue::{Enqueued, MessageQueue, Pending, pick_session_id};
use poem_android::session::{HappySession, RpcExt, SessionMeta};
use poem_config::ConfigOverrides;
use poem_gui_core::permission::{PermissionDecision, PermissionResolution};
use poem_gui_core::runtime::GuiRuntime;
use poem_protocol::QueryEvent;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

static APP: std::sync::OnceLock<AppHandle> = std::sync::OnceLock::new();
static LIVE: Mutex<Option<Arc<HappySession>>> = Mutex::new(None);
static TASK: Mutex<Option<tauri::async_runtime::JoinHandle<()>>> = Mutex::new(None);

const RETRY_MIN: Duration = Duration::from_secs(3);
const RETRY_MAX: Duration = Duration::from_secs(60);

/// 确保中继会话任务在跑；已在跑则什么都不做。
/// GUI 启动时登记一次应用句柄，之后配对/启动都只需 `ensure_started()`。
pub fn init(app: AppHandle) {
    let _ = APP.set(app);
    discard_orphan_credentials();
    ensure_started();
}

pub fn ensure_started() {
    let Some(app) = APP.get().cloned() else {
        return;
    };
    let mut guard = TASK.lock().unwrap_or_else(|e| e.into_inner());
    if guard.as_ref().is_some_and(|h| !h.inner().is_finished()) {
        return;
    }
    *guard = Some(tauri::async_runtime::spawn(supervise(app)));
}

/// 停止中继会话（断开手机时调用）。
pub fn stop() {
    if let Some(handle) = TASK.lock().unwrap_or_else(|e| e.into_inner()).take() {
        handle.abort();
    }
}

fn load_creds() -> Option<Credentials> {
    Credentials::load(&Credentials::default_path()?).ok()
}

/// 凭据文件存在但没有对应的账号登录记录(`account.json`):是旧版扫码配对留下的孤儿凭据,
/// 指向的服务器和令牌都已作废。留着它会让中继对死地址无限重试,账号窗口也会显示成"未登录"却不干净。
/// 启动时清掉。返回是否清理了。
pub fn discard_orphan_credentials() -> bool {
    let Some(path) = Credentials::default_path() else {
        return false;
    };
    if !path.exists() || poem_android::login::load_username().is_some() {
        return false;
    }
    let removed = std::fs::remove_file(&path).is_ok();
    if removed {
        eprintln!(
            "[mobile-relay] 已清理旧版扫码配对遗留的凭据: {}",
            path.display()
        );
    }
    removed
}

fn host_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "unknown".into())
}

/// 前端事件:服务器撤销了本机令牌(被移除设备/踢下线/改密码),本地凭据已清除,需重新登录。
pub const SESSION_EXPIRED_EVENT: &str = "account-session-expired";

/// 令牌被服务器拒绝:清凭据与用户名记录、通知前端,中继不再重试。
/// 若磁盘上的凭据已换成别的令牌(用户刚重新登录),不动它。
fn on_token_rejected(app: &AppHandle, rejected: &Credentials) {
    let current_is_same = load_creds().is_none_or(|c| c.token == rejected.token);
    if current_is_same {
        crate::commands::account::clear_credentials();
    }
    *LIVE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    eprintln!("[mobile-relay] 令牌已被服务器撤销，已清除本地登录");
    if current_is_same {
        let _ = app.emit(SESSION_EXPIRED_EVENT, ());
    }
}

async fn supervise(app: AppHandle) {
    let mut delay = RETRY_MIN;
    loop {
        // 凭据没了（被断开）就退出；之后配对成功会重新 ensure_started。
        let Some(creds) = load_creds() else { return };
        match serve_once(&creds, &app).await {
            Ok(()) => delay = RETRY_MIN,
            Err(poem_android::HappyError::TokenRejected) => {
                on_token_rejected(&app, &creds);
                return;
            }
            Err(e) => {
                eprintln!("[mobile-relay] 会话失败: {e}；{}s 后重试", delay.as_secs());
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(RETRY_MAX);
                continue;
            }
        }
        tokio::time::sleep(RETRY_MIN).await;
    }
}

async fn serve_once(creds: &Credentials, app: &AppHandle) -> Result<(), poem_android::HappyError> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let home = poem_config::default_user_home_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let host = host_name();
    let meta = SessionMeta {
        path: cwd.to_string_lossy().into_owned(),
        host: host.clone(),
        home_dir: home,
        name: Some(format!("PoemAI · {host}")),
        os: Some(std::env::consts::OS.into()),
        // 同账号下多台电脑靠它区分:手机按 machineId 分组选择电脑
        machine_id: Some(poem_android::login::device_id()),
        desktop: true,
    };
    let mut session = HappySession::connect_with(creds, meta, Some(rpc_ext(app.clone()))).await?;
    poem_android::session::relay_log(&format!("会话已建立 ({})", session.session_id()));

    let Some(mut inbox) = session.user_messages() else {
        return Ok(());
    };
    let mut abort = session.abort_signal();
    let mut rejected = session.rejected();
    let session = Arc::new(session);
    *LIVE.lock().unwrap_or_else(|e| e.into_inner()) = Some(session.clone());
    // 重连/重建信箱时,电脑上可能已有弹窗在等:补登记,手机进来就能看到。
    replay_pending(&session);
    // 与 GUI 共用同一个运行时，手机看到、改动的就是电脑上真实的会话。
    let runtime = app.state::<crate::GuiState>().runtime.clone();

    // Archive only pages requested by the phone; never scan/upload all local history.
    let mut token_rejected = false;
    // 手机消息先进有界队列,按到达顺序执行;电脑正忙时留在队列里等,而不是丢弃。
    let mut queue = MessageQueue::new(QUEUE_CAP);
    let mut told_busy = false;
    'serve: loop {
        // 队列空:阻塞等下一条;队列非空:只顺手收已到的,然后尝试执行队首。
        if queue.is_empty() {
            let raw = tokio::select! {
                raw = inbox.recv() => match raw { Some(r) => r, None => break 'serve },
                _ = rejected.wait_for(|r| *r) => { token_rejected = true; break 'serve }
            };
            enqueue(&session, &mut queue, &raw);
        }
        while let Ok(raw) = inbox.try_recv() {
            enqueue(&session, &mut queue, &raw);
        }
        let Some(lease) = runtime.try_start_query() else {
            if !told_busy {
                poem_android::session::relay_log("电脑正忙,消息排队");
                told_busy = true;
                if let Some(front) = queue.front() {
                    session.notify(
                        front.target.as_deref(),
                        &format!(
                            "电脑正在处理别的任务,消息已排队(队列中 {} 条),稍后自动执行",
                            queue.len()
                        ),
                    );
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(500)) => {}
                raw = inbox.recv() => match raw { Some(r) => enqueue(&session, &mut queue, &r), None => break 'serve },
                _ = rejected.wait_for(|r| *r) => { token_rejected = true; break 'serve }
            }
            continue;
        };
        told_busy = false;
        let Some(item) = queue.pop() else {
            runtime.end_query_if(lease.id);
            continue;
        };
        let current = app_session_id(app);
        let picked = pick_session_id(
            item.target.as_deref(),
            |id| runtime.session_handler.get_session(id).is_some(),
            current,
        );
        match picked {
            Err(msg) => {
                poem_android::session::relay_log(&format!("选会话失败: {msg}"));
                runtime.end_query_if(lease.id);
                session.notify(item.target.as_deref(), &msg);
            }
            Ok(session_id) => {
                if item.target.is_some() {
                    // 只为同步工作目录等界面状态;查询用的会话 id 已显式指定,不依赖它成败。
                    if let Some(id) = session_id.clone() {
                        let _ = crate::commands::session::switch_session(
                            id,
                            None,
                            app.state::<crate::GuiState>(),
                        );
                    }
                }
                poem_android::session::relay_log(&format!("开始执行 会话={:?}", session_id));
                session.set_target(item.target.clone());
                // 查询必须在会话自己的工作目录里跑,否则会话的 agent 状态存储根对不上。
                let turn_cwd = session_id
                    .as_deref()
                    .and_then(|id| runtime.session_handler.get_session(id))
                    .and_then(|s| s.working_directory)
                    .map(|p| p.trim().to_string())
                    .filter(|p| !p.is_empty())
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|| {
                        crate::commands::config::try_load_config_internal()
                            .map(|c| std::path::PathBuf::from(c.working_directory))
                            .unwrap_or_else(|_| cwd.clone())
                    });
                // 手机选了电脑的某个供应商/模型:只对本轮生效,不改全局激活配置;找不到就提示并回退默认。
                // 会话所在项目的采样类覆盖也从 turn_cwd 读取。
                // Key 不符合规则:只拒绝这一轮,不执行、不回退默认模型,并把原因发给手机显示。
                if let Some(msg) = item
                    .model
                    .as_ref()
                    .and_then(crate::model_sync_push::invalid_phone_key_message)
                {
                    poem_android::session::relay_log("手机带来的 Key 不符合规则,已拒绝本轮");
                    session.notify(item.target.as_deref(), &msg);
                    session.set_target(None);
                    runtime.end_query_if(lease.id);
                    continue;
                }
                let overrides = match &item.model {
                    Some(choice) => match crate::model_sync_push::overrides_for(
                        choice,
                        Some(turn_cwd.as_path()),
                    ) {
                        Ok(o) => Some(o),
                        Err(msg) => {
                            session.notify(item.target.as_deref(), &msg);
                            None
                        }
                    },
                    // 手机没选:传 None,由 GUI 发送流程按电脑当前激活的供应商/模型(含 Key)处理。
                    None => None,
                };
                run_turn(
                    &session,
                    &runtime,
                    app,
                    &turn_cwd,
                    lease,
                    item.prompt,
                    session_id,
                    overrides,
                    &mut abort,
                )
                .await;
                session.set_target(None);
            }
        }
    }
    *LIVE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    if token_rejected {
        return Err(poem_android::HappyError::TokenRejected);
    }
    if let Ok(s) = Arc::try_unwrap(session) {
        s.close().await;
    }
    Ok(())
}

/// 队列容量:超出时告知手机而不是静默丢弃。
const QUEUE_CAP: usize = 16;

/// 解开手机消息(可能带目标会话)并入队;队列满则通知手机。
fn enqueue(session: &Arc<HappySession>, queue: &mut MessageQueue, raw: &str) {
    let (target, rest) = poem_android::session::split_target(raw);
    let (model, prompt) = poem_android::session::split_model(rest);
    let target = target.map(str::to_string);
    poem_android::session::relay_log(&format!(
        "入队 target={:?} 提示词长度={} 带模型={}",
        target,
        prompt.chars().count(),
        model.is_some()
    ));
    let pending = Pending {
        target: target.clone(),
        prompt: prompt.to_string(),
        model,
    };
    if queue.push(pending) == Enqueued::Full {
        session.notify(
            target.as_deref(),
            "电脑端排队的消息过多,这条消息未被接收,请稍后重发",
        );
    }
}

/// 把 `/name args` 拆成 (name, args);不是斜杠命令(普通文本、路径、`//` 开头)返回 None。
/// 名字只认字母数字和 `-_:.`,所以 `/home/me/x.rs 看一下` 这类以路径开头的文本不会被误当成命令。
fn slash_from_prompt(prompt: &str) -> Option<(String, String)> {
    let t = prompt.trim_start();
    let rest = t.strip_prefix('/')?;
    let name: String = rest
        .chars()
        .take_while(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
        .collect();
    if name.is_empty() {
        return None;
    }
    let after = &rest[name.len()..];
    // 名字后面必须是空白或结尾;`/etc/passwd` 里名字后面跟的是 `/`,不是命令
    if !after.is_empty() && !after.starts_with(char::is_whitespace) {
        return None;
    }
    Some((name.to_ascii_lowercase(), after.trim().to_string()))
}

#[allow(clippy::too_many_arguments)]
async fn run_turn(
    session: &Arc<HappySession>,
    runtime: &Arc<GuiRuntime>,
    app: &AppHandle,
    cwd: &std::path::Path,
    lease: poem_gui_core::runtime::QueryLease,
    prompt: String,
    session_id: Option<String>,
    overrides: Option<ConfigOverrides>,
    abort: &mut tokio::sync::watch::Receiver<u64>,
) {
    // 走和电脑界面完全相同的发送流程(写入会话、推送界面事件、报错也显示在界面里),
    // 手机只是旁路收事件、审批权限。先交还队列占的查询槽,流程里会自己重新占用。
    runtime.end_query_if(lease.id);
    let Some(session_id) = session_id else {
        session.notify(None, "电脑上没有可用的会话,请先在电脑上新建一个会话");
        session.finish_turn(TurnStatus::Failed);
        return;
    };

    // 手机附件(可选):取回落盘到 <工作目录>/.poem/attachments,路径写进 prompt。
    let (refs, text) = poem_android::attachments::split_attachments(&prompt);
    let prompt = if refs.is_empty() {
        prompt.clone()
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

    // 手机输入的 /命令(/goal /compact /model 等):和电脑输入框一样走 GUI 的斜杠命令执行器。
    // 命令输出回给手机;命令要求继续执行任务(如 /goal 设好目标后的首轮提示)时,把它当作本轮提示词。
    let prompt = match slash_from_prompt(&prompt) {
        None => prompt,
        Some((command, args)) => {
            let state = app.state::<crate::GuiState>();
            let handler = state.runtime.session_handler.clone();
            let baseline: std::collections::HashSet<String> = handler
                .get_messages_for_session(&session_id)
                .into_iter()
                .map(|m| m.id)
                .collect();
            poem_android::session::relay_log(&format!(
                "手机斜杠命令 /{command} 参数={args:?} 会话={session_id}"
            ));
            match crate::commands::slash_command::execute_gui_slash_command(
                command.clone(),
                args,
                session_id.clone(),
                state,
                app.clone(),
            )
            .await
            {
                Ok(resp) => {
                    let mut output = resp.output.trim().to_string();
                    if let Some(next) = resp.session_id.as_ref().filter(|id| *id != &session_id) {
                        output.push_str(&format!("\n电脑命令产生的会话 ID：{next}\n微信可用 /computer {next} 继续该会话。"));
                    }
                    if output.is_empty() {
                        output = format!("/{command} 已执行");
                    }
                    // Most GUI commands already persist their output; clear/resume/fork and
                    // control-only responses do not. Persist these too so reconnecting clients
                    // can recover a result rather than waiting for a transient notice forever.
                    let persisted = handler
                        .get_messages_for_session(&session_id)
                        .iter()
                        .any(|m| {
                            !baseline.contains(&m.id)
                                && m.status == "command"
                                && m.content.trim() == output.trim()
                        });
                    if !persisted {
                        if let Err(error) = crate::commands::slash_command::append_command_output(
                            &handler,
                            &session_id,
                            &command,
                            &output,
                        ) {
                            session.notify(
                                Some(session_id.as_str()),
                                &format!("命令已执行，但保存回执失败，请勿重复执行：{error}"),
                            );
                        }
                    }
                    session.notify(Some(session_id.as_str()), &output);
                    // 命令改了会话(换标题、清空、压缩):让电脑界面重新读取
                    let _ = app.emit("session-refresh", json!({"sessionId": session_id}));
                    match resp
                        .follow_up_prompt
                        .map(|p| p.trim().to_string())
                        .filter(|p| !p.is_empty())
                    {
                        Some(next) => next,
                        None => {
                            session.finish_turn(TurnStatus::Completed);
                            return;
                        }
                    }
                }
                Err(e) => {
                    let output = format!("/{command} 执行失败: {e}");
                    let _ = crate::commands::slash_command::append_command_output(
                        &handler,
                        &session_id,
                        &command,
                        &output,
                    );
                    session.notify(Some(session_id.as_str()), &output);
                    session.finish_turn(TurnStatus::Failed);
                    return;
                }
            }
        }
    };

    let perm_session = session.clone();
    let handle = tokio::runtime::Handle::current();
    let permission: poem_gui_core::permission::PermissionDecisionCallback =
        Arc::new(move |tool_use_id, tool_name, input, _updates, _worker| {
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
        });
    let emit_session = session.clone();
    let tap: Arc<dyn Fn(&QueryEvent) + Send + Sync> = Arc::new(move |ev: &QueryEvent| {
        if !matches!(ev, QueryEvent::PermissionRequested { .. }) {
            emit_session.emit(ev);
        }
    });
    let (profile_id, model) = if overrides.is_some() {
        (None, None)
    } else {
        match crate::commands::config::list_api_profiles() {
            Ok(profiles) => {
                // 取该会话自己的有效配置(含工作区单独设置),和电脑 GUI 发送时一致
                let state = app.state::<crate::GuiState>();
                let effective = crate::commands::config::try_effective_config_for_session(
                    Some(session_id.as_str()),
                    &state,
                )
                .ok();
                crate::model_sync_push::active_for_session(&profiles, effective.as_ref())
            }
            Err(_) => (None, None),
        }
    };
    poem_android::session::relay_log(&format!(
        "供应商 profile={profile_id:?} model={model:?} 手机指定={}",
        overrides.is_some()
    ));
    if overrides.is_none() && profile_id.is_none() {
        // 找不到可用的供应商:不让它带着空 Key 去请求,直接明确告诉用户
        session.notify(Some(session_id.as_str()), "电脑上没有找到可用的 API 供应商。请在电脑「设置 › API」里添加并激活一个,或在手机上选择一个供应商。");
    }
    let hooks = crate::commands::core::MobileHooks {
        tap: Some(tap),
        permission: Some(permission),
        overrides,
        profile_id,
        model,
    };

    let state = app.state::<crate::GuiState>();
    let query = crate::commands::core::process_query_for_mobile(
        prompt,
        session_id.clone(),
        hooks,
        state,
        app.clone(),
    );
    tokio::pin!(query);

    let baseline = *abort.borrow_and_update();
    let status = loop {
        tokio::select! {
            res = &mut query => break match res {
                Ok(_) => TurnStatus::Completed,
                Err(e) => {
                    let detail = format!("{e:?}");
                    eprintln!("[mobile-relay] 查询失败: {detail}");
                    poem_android::session::relay_log(&format!("查询失败: {detail}"));
                    session.notify(Some(session_id.as_str()), &format!("电脑端执行失败: {detail}"));
                    TurnStatus::Failed
                }
            },
            changed = abort.changed() => {
                if changed.is_ok() && *abort.borrow() != baseline {
                    runtime.cancel_query();
                    let _ = tokio::time::timeout(Duration::from_secs(15), &mut query).await;
                    break TurnStatus::Cancelled;
                }
            }
        }
    };
    poem_android::session::relay_log(&format!("本轮结束 status={status:?}"));
    session.finish_turn(status);
}

const METHODS: &[&str] = &[
    "sessions.list",
    "sessions.create",
    "sessions.rename",
    "sessions.delete",
    "sessions.fork",
    "sessions.rollback",
    "sessions.messages",
    "question.answer",
    "question.cancel",
    "permission.answer",
    "permission.list",
    "popups.pending",
    "settings.get",
    "permission.get",
    "permission.set",
    "workdir.set",
    "fs.list",
    "session.abort",
    "slash.list",
    "slash.control",
    "file.read",
    "mcp.list",
    "mcp.toggle",
    "plugins.list",
    "plugins.toggle",
    "subagent.list",
    "subagent.transcript",
    "subagent.continue",
    "subagent.stop",
    "subagent.resume",
    "subagent.interrupt",
];

/// 手机发给子 Agent 的单条消息上限(UTF-8 字节)。超出直接拒绝,不截断。
#[cfg(test)]
use crate::agent_bridge::SUBAGENT_MESSAGE_MAX;

fn str_of(p: &Value, k: &str) -> Option<String> {
    p.get(k).and_then(Value::as_str).map(str::to_string)
}

fn fail(e: impl ToString) -> Value {
    json!({"error": e.to_string()})
}

fn subagent_list_response(
    agents: &[crate::commands::agent::AgentStatus],
) -> Result<Value, serde_json::Error> {
    Ok(json!({"agents": serde_json::to_value(agents)?, "capabilities": {"interrupt": true}}))
}

/// 把一条协议消息压成手机可读的纯文本:文本块原样保留,工具/图片/文档只留一行标记,不输出二进制或工具结果正文。
fn transcript_message_text(m: &poem_protocol::Message) -> String {
    use poem_protocol::ContentBlock as B;
    let mut parts: Vec<String> = Vec::new();
    for b in &m.content {
        match b {
            B::Text { text } => parts.push(text.clone()),
            B::ToolUse { name, .. } => parts.push(format!("[工具] {name}")),
            B::ToolResult { is_error, .. } | B::ToolResultBlocks { is_error, .. } => {
                parts.push(if *is_error {
                    "[工具结果·错误]".to_string()
                } else {
                    "[工具结果]".to_string()
                })
            }
            B::Image { .. } => parts.push("[图片]".to_string()),
            B::Document { .. } => parts.push("[文档]".to_string()),
            _ => {}
        }
    }
    parts.join("\n")
}

/// 事件兜底:消息为空时,把每个事件的 type 与 text/delta 字符串字段拼成行。
fn transcript_events_text(events: &[Value]) -> String {
    let mut lines: Vec<String> = Vec::new();
    for e in events {
        let mut line = String::new();
        if let Some(t) = e.get("type").and_then(Value::as_str) {
            line.push_str(&format!("[{t}] "));
        }
        for k in ["text", "delta"] {
            if let Some(s) = e.get(k).and_then(Value::as_str) {
                line.push_str(s);
            }
        }
        if !line.trim().is_empty() {
            lines.push(line);
        }
    }
    lines.join("\n")
}

/// 取必填字符串参数;缺失或全是空白都视为缺失。
fn required_str(p: &Value, k: &str) -> Result<String, String> {
    str_of(p, k)
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| format!("missing {k}"))
}

/// 子 Agent 操作的公共参数:主会话 id 与子 Agent id 都必填。
fn subagent_target(p: &Value) -> Result<(String, String), String> {
    Ok((required_str(p, "sessionId")?, required_str(p, "workerId")?))
}

/// `subagent.continue` 的消息:必填、非空白,字节数不超过上限。
fn subagent_message(p: &Value) -> Result<String, String> {
    let message = required_str(p, "message")?;
    crate::agent_bridge::validate_subagent_message(&message)?;
    Ok(message)
}

/// 确认子 Agent 确实属于该主会话(`children` 应为该主会话的子 Agent 列表)。
fn check_worker_in_parent(
    children: &[crate::commands::agent::AgentStatus],
    parent: &str,
    worker: &str,
) -> Result<(), String> {
    let found = children
        .iter()
        .any(|s| s.id == worker && s.session_id.as_deref() == Some(parent));
    if found {
        Ok(())
    } else {
        Err("worker not found in parent session".into())
    }
}

/// 列出主会话的子 Agent 并校验 `worker` 属于 `parent`。
async fn ensure_worker_in_parent(
    state: tauri::State<'_, crate::GuiState>,
    parent: &str,
    worker: &str,
) -> Result<(), String> {
    let children = crate::commands::agent::list_child_agents_for_session(parent.to_string(), state)
        .await
        .map_err(|e| format!("{e:?}"))?;
    check_worker_in_parent(&children, parent, worker)
}

/// 按字节上限截断,并保证落在 UTF-8 字符边界上;返回是否发生了截断。
fn cap_text(s: &mut String, max: usize) -> bool {
    if s.len() <= max {
        return false;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
    true
}

/// 手机可以调用的“电脑级”操作，直接复用 GUI 命令，行为与电脑界面一致。
fn rpc_ext(app: AppHandle) -> RpcExt {
    use crate::commands::{ask_user_question as q, session as s};
    let handler: poem_android::session::RpcFn = Arc::new(move |name: String, p: Value| {
        let app = app.clone();
        Box::pin(async move {
            let state = app.state::<crate::GuiState>();
            let id = str_of(&p, "id");
            let need = || fail("missing id");
            match name.as_str() {
                "sessions.list" => {
                    let items = s::list_sessions_blocking(&state.runtime.session_handler)
                        .into_iter()
                        .map(|s| serde_json::to_value(s).unwrap_or_default())
                        .collect();
                    crate::sync_cache::sessions_page(items, &p)
                }
                "sessions.create" => {
                    match s::create_session(
                        str_of(&p, "title"),
                        None,
                        str_of(&p, "workingDirectory"),
                        state,
                    ) {
                        Ok(v) => json!({"session": v}),
                        Err(e) => fail(format!("{e:?}")),
                    }
                }
                "sessions.rename" => {
                    let (Some(id), Some(title)) = (id, str_of(&p, "title")) else {
                        return need();
                    };
                    match s::update_session_title(id, title, state) {
                        Ok(()) => json!({"ok": true}),
                        Err(e) => fail(format!("{e:?}")),
                    }
                }
                "sessions.delete" => {
                    let Some(id) = id else { return need() };
                    match s::delete_session(id, state, app.clone()) {
                        Ok(()) => json!({"ok": true}),
                        Err(e) => fail(format!("{e:?}")),
                    }
                }
                "sessions.fork" => {
                    let Some(id) = id else { return need() };
                    match s::fork_chat_session(id, str_of(&p, "messageId"), state) {
                        Ok(v) => json!({"session": v}),
                        Err(e) => fail(e),
                    }
                }
                "sessions.rollback" => {
                    let (Some(id), Some(mid)) = (id, str_of(&p, "messageId")) else {
                        return need();
                    };
                    match s::truncate_session_before_message(id, mid, state) {
                        Ok(n) => json!({"ok": true, "removed": n}),
                        Err(e) => fail(format!("{e:?}")),
                    }
                }
                "sessions.messages" => {
                    let Some(id) = id else { return need() };
                    let relay_seq = LIVE
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .as_ref()
                        .map(|s| s.sync_cursor())
                        .unwrap_or(0);
                    match s::get_session_messages_by_id_blocking(
                        &state.runtime.session_handler,
                        &id,
                    ) {
                        Ok(m) => {
                            let mut reply = crate::sync_cache::history_page(
                                m.into_iter()
                                    .map(|m| serde_json::to_value(m).unwrap_or_default())
                                    .collect(),
                                &p,
                            );
                            reply["relaySeq"] = json!(relay_seq);
                            reply["running"] = json!(
                                state
                                    .runtime
                                    .session_handler
                                    .get_session(&id)
                                    .is_some_and(|s| s.status == "running")
                            );
                            reply
                        }
                        Err(e) => fail(format!("{e:?}")),
                    }
                }
                "question.answer" => {
                    match serde_json::from_value::<q::SubmitUserQuestionRequest>(p) {
                        Ok(r) => match q::submit_user_question(r) {
                            Ok(()) => json!({"ok": true}),
                            Err(e) => fail(format!("{e:?}")),
                        },
                        Err(e) => fail(e),
                    }
                }
                "permission.answer" => {
                    // 手机批准/拒绝电脑 GUI 的权限请求。decision 用 GUI 同一套词:allow / allow_session / deny / always_allow。
                    let (Some(rid), Some(decision)) =
                        (str_of(&p, "requestId"), str_of(&p, "decision"))
                    else {
                        return fail("missing requestId/decision");
                    };
                    let response = crate::commands::permission::PermissionResponse {
                        decision: decision.trim().to_lowercase(),
                        feedback: str_of(&p, "feedback").filter(|v| !v.trim().is_empty()),
                        edited_rule: None,
                    };
                    match crate::commands::permission::validate_permission_response(&rid, &response)
                        .and_then(|_| {
                            crate::commands::permission::handle_permission_response(
                                rid.clone(),
                                response,
                            )
                        }) {
                        Ok(_) => {
                            clear_permission(&rid);
                            json!({"ok": true})
                        }
                        Err(e) => {
                            clear_permission(&rid);
                            fail(format!("{e}"))
                        }
                    }
                }
                "popups.pending" => {
                    // 手机主动问:此刻电脑上还有哪些弹窗在等(进入对话、从后台回来时用)。
                    json!({
                        "permissions": crate::commands::permission::list_pending_permission_requests(),
                        "questions": crate::commands::ask_user_question::pending_payloads().into_iter().map(|(_, v)| v).collect::<Vec<_>>(),
                    })
                }
                "question.cancel" => match str_of(&p, "requestId") {
                    Some(r) => match q::cancel_user_question(r) {
                        Ok(()) => json!({"ok": true}),
                        Err(e) => fail(format!("{e:?}")),
                    },
                    None => fail("missing requestId"),
                },
                "settings.get" => {
                    // 电脑设置概要(只读,不含任何密钥):手机据此显示电脑当前的工作目录、权限、模型等。
                    match crate::commands::config::active_config(&state) {
                        Ok(c) => json!({
                            "workingDirectory": c.working_directory,
                            "defaultWorkDirectory": c.default_work_directory,
                            "provider": c.provider,
                            "model": c.model,
                            "maxTokens": c.max_tokens,
                            "memoryMode": c.memory_mode,
                            "attachmentAccessRestricted": c.attachment_access_restricted,
                            "permissionRules": c.permission_rules.len(),
                            "permissionResponseTimeoutSecs": c.permission_response_timeout_secs,
                        }),
                        Err(e) => fail(e),
                    }
                }
                "permission.list" => {
                    // 电脑当前支持的权限预设 + 此刻选中的:有几个返回几个,手机按这个渲染。
                    let session_id_for_scope = id.clone();
                    let current =
                        crate::commands::permissions_config::get_permission_preset(id, state)
                            .ok()
                            .flatten();
                    // 列表来自用户级预设定义（内置三项 + 自定义）。`risk` / `restricted` 由预设的内置级别决定，
                    // 与名称无关；旧版手机端只读 id/risk/restricted，新增的 name/description/level 会被忽略。
                    let presets: Vec<serde_json::Value> =
                        crate::commands::permissions_config::list_permission_presets()
                            .into_iter()
                            .map(|preset| {
                                let (risk, restricted) = match preset.level.as_str() {
                                    "ask_external" => (1, true),
                                    "risk_only" => (2, true),
                                    _ => (3, false),
                                };
                                json!({
                                    "id": preset.id,
                                    "name": preset.name,
                                    "description": preset.description,
                                    "level": preset.level,
                                    "builtin": preset.builtin,
                                    "risk": risk,
                                    "restricted": restricted,
                                })
                            })
                            .collect();
                    // `scope`: session = 仅本会话的临时覆盖；global = 设置页的全局默认。旧版手机端忽略这个字段。
                    let scope = if session_id_for_scope
                        .as_deref()
                        .and_then(poem_gui_core::runtime::session_permission_override)
                        .is_some()
                    {
                        "session"
                    } else {
                        "global"
                    };
                    json!({ "current": current, "presets": presets, "scope": scope })
                }
                "permission.get" => {
                    match crate::commands::permissions_config::get_permission_preset(id, state) {
                        Ok(v) => json!({"preset": v}),
                        Err(e) => fail(e),
                    }
                }
                "permission.set" => {
                    // preset: 内置档位（full_access | ask_external | risk_only）或用户自定义预设 id（由后端校验）;
                    // 缺省/null = 清除预设。档位写入用户级设置，对所有工作区生效。
                    let preset = str_of(&p, "preset");
                    // 手机在某个会话里切换：和电脑聊天框一致，只对该会话生效（内存、重启失效）。
                    // `scope: "global"` 或没有会话 id 时才写全局默认。
                    let session_scoped =
                        id.is_some() && str_of(&p, "scope").as_deref() != Some("global");
                    let result = if session_scoped {
                        crate::commands::permissions_config::set_session_permission_preset(
                            id.clone().unwrap_or_default(),
                            preset.clone(),
                        )
                    } else {
                        crate::commands::permissions_config::set_permission_preset(
                            preset.clone(),
                            id.clone(),
                            None,
                            state,
                        )
                    };
                    match result {
                        Ok(()) => {
                            // 通知电脑 GUI:权限预设被手机改了,聊天页和设置页据此重新读取并刷新界面
                            poem_android::session::relay_log(&format!(
                                "手机修改权限预设 会话={id:?} 预设={preset:?}"
                            ));
                            let _ = app.emit(
                                "permission-preset-changed",
                                json!({"sessionId": id, "preset": preset}),
                            );
                            json!({"ok": true})
                        }
                        Err(e) => fail(e),
                    }
                }
                "session.abort" => {
                    // 停止电脑上指定会话正在跑的任务(不论是手机还是电脑自己发起的)。必须给出会话 id;缺省时直接报错,不取消任何查询,避免误停其他会话的任务。
                    let runtime = &state.runtime;
                    let active = runtime.active_query_context();
                    let stopped = match id.as_deref() {
                        Some(sid) => runtime.cancel_query_for_session(sid),
                        None => return fail("missing session id"),
                    };
                    if stopped {
                        let sid = id
                            .clone()
                            .or_else(|| active.as_ref().map(|q| q.session_id.clone()));
                        let _ = crate::events::emit_query_event(
                            &app,
                            "cancelled",
                            json!({
                                "sessionId": sid, "assistantMessageId": active.as_ref().map(|q| q.assistant_message_id.clone()),
                                "message": "已由手机停止", "messageKey": "gui.query.cancelled",
                            }),
                        );
                        let _ = crate::events::emit_query_event(
                            &app,
                            "finished",
                            json!({"sessionId": sid, "cancelled": true}),
                        );
                    }
                    poem_android::session::relay_log(&format!(
                        "手机请求停止 会话={id:?} 停止={stopped}"
                    ));
                    json!({"ok": true, "stopped": stopped})
                }
                "subagent.list" => {
                    // 列出某个主会话的全部子 Agent(含已完成/失败/停止的),只给状态元数据,不含 transcript。
                    let Some(sid) = id.clone() else { return need() };
                    match crate::commands::agent::list_child_agents_for_session(sid, state).await {
                        Ok(list) => match subagent_list_response(&list) {
                            Ok(v) => v,
                            Err(e) => fail(e),
                        },
                        Err(e) => fail(format!("{e:?}")),
                    }
                }
                "subagent.transcript" => {
                    // 读取某个子 Agent 的完整记录,压成手机可读文本(总字节数上限 200000,超出截断并标记 truncated)。
                    let Some(parent) = id.clone() else {
                        return need();
                    };
                    let Some(agent_id) = str_of(&p, "agentId") else {
                        return fail("missing agentId");
                    };
                    match crate::commands::task::get_subagent_transcript(
                        agent_id.clone(),
                        parent,
                        state,
                    ) {
                        Ok(snap) => {
                            const MAX: usize = 200_000;
                            let mut rows: Vec<(String, String)> = snap
                                .messages
                                .iter()
                                .map(|m| (m.role.as_str().to_string(), transcript_message_text(m)))
                                .filter(|(_, t)| !t.trim().is_empty())
                                .collect();
                            if snap.messages.is_empty() && !snap.events.is_empty() {
                                rows.push((
                                    "event".to_string(),
                                    transcript_events_text(&snap.events),
                                ));
                            }
                            let mut messages: Vec<Value> = Vec::new();
                            let mut total = 0usize;
                            let mut truncated = false;
                            for (role, mut text) in rows {
                                let remaining = MAX - total;
                                if text.len() > remaining {
                                    cap_text(&mut text, remaining);
                                    truncated = true;
                                }
                                total += text.len();
                                messages.push(json!({"role": role, "text": text}));
                                if truncated {
                                    break;
                                }
                            }
                            json!({"agentId": agent_id, "messages": messages, "warnings": snap.warnings, "truncated": truncated})
                        }
                        Err(e) => fail(format!("{e:?}")),
                    }
                }
                "subagent.continue" => {
                    // 给子 Agent 发后续消息:已完成的会被重新打开执行,运行中的排队。复用电脑端 continue_agent_worker。
                    let (sid, worker) = match subagent_target(&p) {
                        Ok(v) => v,
                        Err(e) => return fail(e),
                    };
                    let message = match subagent_message(&p) {
                        Ok(m) => m,
                        Err(e) => return fail(e),
                    };
                    if let Err(e) = ensure_worker_in_parent(state.clone(), &sid, &worker).await {
                        return fail(e);
                    }
                    match crate::commands::agent::continue_agent_worker(
                        worker,
                        message,
                        Some(sid),
                        None,
                        None,
                        state.clone(),
                        app.clone(),
                    ) {
                        Ok(()) => json!({"ok": true}),
                        Err(e) => fail(format!("{e:?}")),
                    }
                }
                "subagent.stop" => {
                    // 停止子 Agent。复用电脑端 stop_agent_worker。
                    let (sid, worker) = match subagent_target(&p) {
                        Ok(v) => v,
                        Err(e) => return fail(e),
                    };
                    if let Err(e) = ensure_worker_in_parent(state.clone(), &sid, &worker).await {
                        return fail(e);
                    }
                    match crate::commands::agent::stop_agent_worker(
                        worker,
                        Some(sid),
                        state.clone(),
                    )
                    .await
                    {
                        Ok(()) => json!({"ok": true}),
                        Err(e) => fail(format!("{e:?}")),
                    }
                }
                "subagent.interrupt" => {
                    let (sid, worker) = match subagent_target(&p) {
                        Ok(v) => v,
                        Err(e) => return fail(e),
                    };
                    if let Err(e) = ensure_worker_in_parent(state.clone(), &sid, &worker).await {
                        return fail(e);
                    }
                    match crate::commands::agent::interrupt_agent_worker(worker, sid, state.clone())
                    {
                        Ok(()) => json!({"ok": true}),
                        Err(e) => fail(format!("{e:?}")),
                    }
                }
                "subagent.resume" => {
                    // 恢复子 Agent 的后台任务。复用电脑端 resume_agent_worker。
                    let (sid, worker) = match subagent_target(&p) {
                        Ok(v) => v,
                        Err(e) => return fail(e),
                    };
                    if let Err(e) = ensure_worker_in_parent(state.clone(), &sid, &worker).await {
                        return fail(e);
                    }
                    match crate::commands::agent::resume_agent_worker(
                        worker,
                        sid,
                        state.clone(),
                        app.clone(),
                    ) {
                        Ok(()) => json!({"ok": true}),
                        Err(e) => fail(format!("{e:?}")),
                    }
                }
                "file.read" => {
                    // 手机点聊天里的文件链接:读电脑上会话工作区内的文本文件(复用电脑预览的读取与路径限制,只读)。
                    // 图片/PDF 体积大,不走中继。内容超过 256KB 截断并标明。
                    let (Some(sid), Some(path)) = (id.clone(), str_of(&p, "path")) else {
                        return fail("missing id/path");
                    };
                    match crate::commands::file_actions::read_workspace_file(path, sid, state) {
                        Ok(f) => {
                            let v = serde_json::to_value(&f).unwrap_or(Value::Null);
                            let kind = v["kind"].as_str().unwrap_or("code").to_string();
                            if kind == "image" || kind == "pdf" {
                                fail("这个文件是图片或 PDF,请在电脑上查看")
                            } else {
                                let text = v["content"].as_str().unwrap_or("");
                                const MAX: usize = 256 * 1024;
                                let truncated = text.len() > MAX;
                                let mut end = text.len().min(MAX);
                                while !text.is_char_boundary(end) {
                                    end -= 1;
                                }
                                json!({"path": v["path"], "kind": kind, "content": &text[..end], "truncated": truncated, "bytes": text.len()})
                            }
                        }
                        Err(e) => fail(e),
                    }
                }
                "slash.control" => {
                    let command = str_of(&p, "command")
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    let args = str_of(&p, "args").unwrap_or_default().trim().to_string();
                    if !matches!(command.as_str(), "goal" | "compose")
                        || !matches!(args.as_str(), "" | "status" | "pause" | "cancel")
                    {
                        return fail(
                            "only goal/compose status, pause and cancel are live controls",
                        );
                    }
                    let Some(sid) = id.or_else(|| app_session_id(&app)) else {
                        return need();
                    };
                    let handler = state.runtime.session_handler.clone();
                    match crate::commands::slash_command::execute_gui_slash_command(
                        command.clone(),
                        args,
                        sid.clone(),
                        state,
                        app.clone(),
                    )
                    .await
                    {
                        Ok(response) => {
                            let output = response.output.trim();
                            if let Err(e) = crate::commands::slash_command::append_control_output(
                                &handler, &sid, &command, output,
                            ) {
                                return fail(e);
                            }
                            let _ = app.emit("session-refresh", json!({"sessionId": sid}));
                            json!({"output": output})
                        }
                        Err(e) => fail(e),
                    }
                }
                "slash.list" => {
                    match crate::commands::slash_command::list_gui_slash_commands(id.clone(), state)
                    {
                        // GuiCommandInfo 自带序列化(name/description/aliases/plugin),整体交给手机;binding 对手机没用,去掉
                        Ok(list) => {
                            json!({"commands": list.iter().filter_map(|c| serde_json::to_value(c).ok()).map(|mut v| {
                        if let Some(o) = v.as_object_mut() { o.remove("binding"); }
                        v
                    }).collect::<Vec<_>>()})
                        }
                        Err(e) => fail(e),
                    }
                }
                "workdir.set" => {
                    let Some(id) = id else { return need() };
                    match s::set_session_working_directory(
                        id,
                        str_of(&p, "workingDirectory"),
                        state,
                    ) {
                        Ok(v) => json!({"session": v}),
                        Err(e) => fail(format!("{e:?}")),
                    }
                }
                "fs.list" => {
                    // 目录浏览(只列子目录,不读文件内容):path 为空时列出盘符(Windows)或根目录。
                    let path = str_of(&p, "path").unwrap_or_default();
                    let default_dir = crate::commands::config::active_config(&state)
                        .ok()
                        .map(|c| c.default_work_directory);
                    let mut dirs: Vec<String> = Vec::new();
                    let (cur, parent) = if path.trim().is_empty() {
                        #[cfg(windows)]
                        for l in b'A'..=b'Z' {
                            let d = format!("{}:\\", l as char);
                            if std::path::Path::new(&d).exists() {
                                dirs.push(d);
                            }
                        }
                        #[cfg(not(windows))]
                        if let Ok(rd) = std::fs::read_dir("/") {
                            for e in rd.flatten() {
                                if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                                    dirs.push(e.path().to_string_lossy().into_owned());
                                }
                            }
                        }
                        (String::new(), None)
                    } else {
                        let pb = std::path::PathBuf::from(path.trim());
                        match std::fs::read_dir(&pb) {
                            Ok(rd) => {
                                for e in rd.flatten() {
                                    if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                                        let name = e.file_name().to_string_lossy().into_owned();
                                        if !name.starts_with('.') {
                                            dirs.push(e.path().to_string_lossy().into_owned());
                                        }
                                    }
                                }
                                let parent = pb
                                    .parent()
                                    .map(|x| x.to_string_lossy().into_owned())
                                    .filter(|x| !x.is_empty())
                                    .unwrap_or_default();
                                (pb.to_string_lossy().into_owned(), Some(parent))
                            }
                            Err(e) => return fail(format!("{e}")),
                        }
                    };
                    dirs.sort_by_key(|d| d.to_lowercase());
                    json!({"path": cur, "parent": parent, "dirs": dirs, "defaultWorkDirectory": default_dir})
                }
                "mcp.list" => match crate::commands::config::list_mcp_servers(state) {
                    Ok(v) => json!({"servers": v}),
                    Err(e) => fail(e),
                },
                "mcp.toggle" => {
                    let Some(id) = id else { return need() };
                    let enabled = p.get("enabled").and_then(Value::as_bool);
                    let r = match enabled {
                        Some(on) => crate::commands::config::set_mcp_server_enabled(id, on, state),
                        None => crate::commands::config::toggle_mcp_server(id, state),
                    };
                    match r {
                        Ok(v) => json!({"servers": v}),
                        Err(e) => fail(format!("{e:?}")),
                    }
                }
                "plugins.list" => match crate::commands::config::list_plugins(state) {
                    Ok(v) => json!({"plugins": v.iter().map(|x| json!({
                        "id": x.id, "name": x.name, "version": x.version, "description": x.description,
                        "enabled": x.enabled, "valid": x.valid, "skills": x.skills_count, "tools": x.tools_count,
                    })).collect::<Vec<_>>()}),
                    Err(e) => fail(e),
                },
                "plugins.toggle" => {
                    let (Some(id), Some(on)) = (id, p.get("enabled").and_then(Value::as_bool))
                    else {
                        return need();
                    };
                    match crate::commands::config::toggle_plugin(id, on, state) {
                        Ok(()) => json!({"ok": true}),
                        Err(e) => fail(e),
                    }
                }
                _ => fail("Method not found"),
            }
        })
    });
    RpcExt {
        methods: METHODS.iter().map(|m| m.to_string()).collect(),
        handler,
    }
}

/// 电脑 GUI 此刻打开的会话 id。
fn app_session_id(app: &AppHandle) -> Option<String> {
    app.state::<crate::GuiState>()
        .runtime
        .session_handler
        .get_current_session()
        .map(|s| s.id)
}

/// 电脑 GUI 自己发起的查询:把事件同步给手机。没有连着的手机返回 None。
/// 手机正在处理自己的消息时(占着同一个映射器)不重复推送。
pub fn gui_tap(session_id: &str) -> Option<Arc<dyn Fn(&QueryEvent) + Send + Sync>> {
    let live = LIVE.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
    live.set_target(Some(session_id.to_string()));
    Some(Arc::new(move |ev: &QueryEvent| {
        if !matches!(ev, QueryEvent::PermissionRequested { .. }) {
            live.emit(ev);
        }
    }))
}

/// 电脑 GUI 的查询结束:收尾手机上的这一轮。
pub fn gui_turn_end() {
    if let Some(s) = LIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        s.finish_turn(TurnStatus::Completed);
        s.set_target(None);
    }
}

/// 提问发出时登记到手机；没有连着的手机就什么都不做。
pub fn publish_question(request_id: &str, payload: &Value) {
    if let Some(s) = LIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        s.publish_question(request_id, payload.clone());
    }
}

/// GUI 触发的工具权限请求:登记到手机(和 AskUserQuestion 同一张表,工具名决定卡片样式)。
pub fn publish_permission(request_id: &str, tool: &str, payload: &Value) {
    if let Some(s) = LIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        s.publish_permission(request_id, tool, payload.clone());
    }
}

pub fn clear_permission(request_id: &str) {
    if let Some(s) = LIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        s.clear_permission(request_id);
    }
}

/// 手机刚连上(或重新连上):把电脑上此刻还在等待的提问和权限请求补登记给它。
/// 解决"电脑先弹出、手机后进入就什么都看不到"。
pub fn replay_pending(session: &HappySession) {
    for p in crate::commands::permission::list_pending_permission_requests() {
        if let Some(id) = p.get("requestId").and_then(Value::as_str) {
            let tool = p.get("toolName").and_then(Value::as_str).unwrap_or("tool");
            let mut p = p.clone();
            if let Some(obj) = p.as_object_mut() {
                obj.insert("origin".into(), json!("gui"));
                obj.insert(
                    "decisions".into(),
                    obj.get("supportedDecisions")
                        .cloned()
                        .unwrap_or_else(|| json!(["allow", "deny"])),
                );
            }
            session.publish_permission(id, tool, p);
        }
    }
    for (id, payload) in crate::commands::ask_user_question::pending_payloads() {
        session.publish_question(&id, payload);
    }
    session.resync_state();
}

pub fn clear_question(request_id: &str) {
    if let Some(s) = LIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        s.clear_question(request_id);
    }
}

#[cfg(test)]
mod slash_tests {
    use super::slash_from_prompt;

    #[test]
    fn splits_commands_and_ignores_paths() {
        assert_eq!(
            slash_from_prompt("/goal 写完测试"),
            Some(("goal".into(), "写完测试".into()))
        );
        assert_eq!(
            slash_from_prompt("  /Compact"),
            Some(("compact".into(), "".into()))
        );
        assert_eq!(
            slash_from_prompt("/goal pause"),
            Some(("goal".into(), "pause".into()))
        );
        assert_eq!(slash_from_prompt("/etc/passwd 是什么"), None);
        assert_eq!(slash_from_prompt("//注释"), None);
        assert_eq!(slash_from_prompt("普通消息 /goal"), None);
        assert_eq!(slash_from_prompt("/"), None);
    }
}

#[cfg(test)]
mod subagent_tests {
    use super::{
        METHODS, SUBAGENT_MESSAGE_MAX, check_worker_in_parent, subagent_list_response,
        subagent_message, subagent_target,
    };
    use crate::commands::agent::AgentStatus;
    use serde_json::json;

    fn child(id: &str, session: Option<&str>) -> AgentStatus {
        AgentStatus {
            id: id.into(),
            name: id.into(),
            status: "running".into(),
            current_task: None,
            progress: None,
            started_at: None,
            role: None,
            output: None,
            error: None,
            unread_count: 0,
            pending_messages: 0,
            backgrounded: false,
            session_id: session.map(str::to_string),
        }
    }

    #[test]
    fn list_advertises_interrupt_without_changing_legacy_agent_fields() {
        let agents = vec![child("w1", Some("sess-a"))];
        let response = subagent_list_response(&agents).unwrap();
        assert_eq!(response["capabilities"]["interrupt"], true);
        assert_eq!(response["agents"], serde_json::to_value(&agents).unwrap());
        assert_eq!(response["agents"][0]["session_id"], "sess-a");
        assert_eq!(response["agents"][0]["backgrounded"], false);
    }

    #[test]
    fn method_table_exposes_subagent_controls() {
        for m in [
            "subagent.list",
            "subagent.transcript",
            "subagent.continue",
            "subagent.stop",
            "subagent.resume",
            "subagent.interrupt",
        ] {
            assert!(METHODS.contains(&m), "missing method {m}");
        }
    }

    #[test]
    fn worker_must_belong_to_parent_session() {
        let children = vec![child("w1", Some("sess-a")), child("w2", Some("sess-b"))];
        assert!(check_worker_in_parent(&children, "sess-a", "w1").is_ok());
        assert_eq!(
            check_worker_in_parent(&children, "sess-a", "w2").unwrap_err(),
            "worker not found in parent session"
        );
        assert!(check_worker_in_parent(&children, "sess-a", "nope").is_err());
        assert!(check_worker_in_parent(&[child("w1", None)], "sess-a", "w1").is_err());
    }

    #[test]
    fn parent_and_worker_are_required() {
        assert_eq!(
            subagent_target(&json!({"sessionId": "s", "workerId": "w"})).unwrap(),
            ("s".into(), "w".into())
        );
        assert_eq!(
            subagent_target(&json!({"workerId": "w"})).unwrap_err(),
            "missing sessionId"
        );
        assert_eq!(
            subagent_target(&json!({"sessionId": "s", "workerId": "  "})).unwrap_err(),
            "missing workerId"
        );
    }

    #[test]
    fn message_too_long_is_rejected_not_truncated() {
        let ok = "a".repeat(SUBAGENT_MESSAGE_MAX);
        assert_eq!(
            subagent_message(&json!({"message": ok.clone()})).unwrap(),
            ok
        );
        let too_long = "a".repeat(SUBAGENT_MESSAGE_MAX + 1);
        assert!(
            subagent_message(&json!({"message": too_long}))
                .unwrap_err()
                .starts_with("message too long")
        );
        assert_eq!(
            subagent_message(&json!({"message": "   "})).unwrap_err(),
            "missing message"
        );
    }
}
