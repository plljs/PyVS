//! Login window (WebView2 via wry/tao). Opens the login page, waits until the site has stored its
//! access token, then reads the cookies (including HttpOnly `cf_clearance`) and closes the window.
//! The browser profile is a throw-away directory, so nothing persists after login.

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::{Duration, Instant};
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::window::WindowBuilder;
use wry::{WebContext, WebViewBuilder};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Session {
    pub user_agent: String,
    pub token: String,
    /// `name=value; name2=value2`
    pub cookie_header: String,
}

const TIMEOUT: Duration = Duration::from_secs(300);
const POLL: Duration = Duration::from_millis(1000);

const PROBE: &str = r#"(()=>{try{let t=null;for(let i=0;i<localStorage.length;i++){const k=localStorage.key(i);let v=localStorage.getItem(k);if(typeof v!=='string')continue;v=v.replace(/^"|"$/g,'');if(/^eyJ[\w-]+\.[\w-]+\.[\w-]+$/.test(v)){t=v;if(k==='auth_token')break;}}return JSON.stringify({ua:navigator.userAgent,token:t});}catch(e){return JSON.stringify({token:null});}})()"#;

/// Extracts `(user_agent, token)` from the probe result; `None` while the user is not logged in.
pub fn parse_probe(raw: &str) -> Option<(String, String)> {
    // The webview hands back the script's string result JSON-encoded.
    let inner: String = serde_json::from_str(raw).unwrap_or_else(|_| raw.to_string());
    let value: serde_json::Value = serde_json::from_str(&inner).ok()?;
    let token = value.get("token")?.as_str()?.to_string();
    let ua = value.get("ua").and_then(|v| v.as_str()).unwrap_or_default().to_string();
    (!token.is_empty()).then_some((ua, token))
}

enum UserEvent {
    Probe(String),
}

/// Runs the login window to completion on the calling (main) thread.
pub fn run_window(profile_dir: &Path) -> Result<Session, String> {
    std::fs::create_dir_all(profile_dir).map_err(|e| e.to_string())?;
    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = WindowBuilder::new()
        .with_title("Helunox - 请登录")
        .with_inner_size(LogicalSize::new(1000.0, 760.0))
        .build(&event_loop)
        .map_err(|e| e.to_string())?;
    let mut context = WebContext::new(Some(profile_dir.to_path_buf()));
    let webview = WebViewBuilder::new_with_web_context(&mut context)
        .with_url(crate::LOGIN_URL)
        .build(&window)
        .map_err(|e| e.to_string())?;

    let started = Instant::now();
    let mut outcome: Option<Result<Session, String>> = None;
    event_loop.run_return(|event, _, control_flow| {
        *control_flow = ControlFlow::WaitUntil(Instant::now() + POLL);
        match event {
            Event::NewEvents(StartCause::ResumeTimeReached { .. } | StartCause::Init) => {
                if started.elapsed() > TIMEOUT {
                    outcome = Some(Err("登录超时（5 分钟）".into()));
                    *control_flow = ControlFlow::Exit;
                    return;
                }
                let proxy = proxy.clone();
                let _ = webview.evaluate_script_with_callback(PROBE, move |raw| {
                    let _ = proxy.send_event(UserEvent::Probe(raw));
                });
            }
            Event::UserEvent(UserEvent::Probe(raw)) => {
                if outcome.is_none() {
                    if let Some((ua, token)) = parse_probe(&raw) {
                        let cookies = webview.cookies_for_url(crate::SITE).unwrap_or_default();
                        let cookie_header = cookies
                            .iter()
                            .map(|c| format!("{}={}", c.name(), c.value()))
                            .collect::<Vec<_>>()
                            .join("; ");
                        outcome = Some(Ok(Session { user_agent: ua, token, cookie_header }));
                        *control_flow = ControlFlow::Exit;
                    }
                }
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                if outcome.is_none() {
                    outcome = Some(Err("登录窗口已关闭，未完成登录".into()));
                }
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });
    drop(webview);
    drop(window);
    let _ = std::fs::remove_dir_all(profile_dir);
    outcome.unwrap_or_else(|| Err("登录窗口异常退出".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_requires_a_token() {
        assert_eq!(parse_probe(r#""{\"ua\":\"UA\",\"token\":null}""#), None);
        assert_eq!(
            parse_probe(r#""{\"ua\":\"UA\",\"token\":\"eyJa.b.c\"}""#),
            Some(("UA".into(), "eyJa.b.c".into()))
        );
        assert_eq!(parse_probe("garbage"), None);
    }
}
