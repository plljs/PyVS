//! `poem Androidlogin` 的参数解析（纯函数，便于单测）。
//!
//! 用法：
//!   poem Androidlogin [--server <url>] [--user <用户名>] [--password <密码>] [--register] [--relogin] [--logout] [--status] [--cwd <目录>]
//! 账号登录:用户名/密码也可来自环境变量 `POEM_USER` / `POEM_PASSWORD`(密码不建议写在命令行里)。
//! 服务器地址优先级：`--server` > 环境变量 `HAPPY_SERVER_URL` > 默认 `https://www.poemai.top:27197`。

use crate::HappyError;
use std::fmt;
use std::path::PathBuf;

pub const DEFAULT_SERVER: &str = "https://www.poemai.top:27197";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// 登录（若已有凭据则直接复用）并持续服务手机消息。
    Serve,
    /// 忽略已保存的凭据,重新登录后服务。
    Relogin,
    /// 删除本机凭据。
    Logout,
    /// 打印登录状态。
    Status,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Args {
    pub action: Action,
    pub server: String,
    pub username: Option<String>,
    pub password: Option<String>,
    /// 用户名不存在时注册新账号。
    pub register: bool,
    pub cwd: Option<PathBuf>,
}

impl fmt::Debug for Args {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Args")
            .field("action", &self.action)
            .field("server", &"[redacted]")
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "[redacted]"))
            .field("register", &self.register)
            .field("cwd", &self.cwd)
            .finish()
    }
}

pub fn usage() -> &'static str {
    "用法: poem Androidlogin [--server <url>] [--user <用户名>] [--password <密码>] [--register] [--relogin | --logout | --status] [--cwd <目录>]
       --server    中继服务器地址（默认读 HAPPY_SERVER_URL，再退回 https://www.poemai.top:27197）
       --user      账号用户名（也可用环境变量 POEM_USER）
       --password  账号密码（也可用环境变量 POEM_PASSWORD；不填则运行时询问）
       --register  注册新账号，而不是登录
       --relogin   忽略已保存的登录，重新登录
       --logout    删除本机保存的登录并退出
       --status    显示当前登录状态并退出
       --cwd       会话的工作目录（默认当前目录）"
}

/// 解析 `Androidlogin` 之后的参数。`env_server` 为环境变量里的服务器地址。
pub fn parse(args: &[String], env_server: Option<&str>) -> Result<Args, HappyError> {
    parse_with_env(
        args,
        env_server,
        std::env::var("POEM_USER").ok(),
        std::env::var("POEM_PASSWORD").ok(),
    )
}

/// 同 [`parse`],账号环境变量由调用方传入(便于测试)。
pub fn parse_with_env(
    args: &[String],
    env_server: Option<&str>,
    env_user: Option<String>,
    env_password: Option<String>,
) -> Result<Args, HappyError> {
    let bad = |m: String| HappyError::Usage(format!("参数错误: {m}\n{}", usage()));
    let mut action = Action::Serve;
    let mut server: Option<String> = None;
    let mut username = env_user.filter(|v| !v.trim().is_empty());
    let mut password = env_password.filter(|v| !v.is_empty());
    let mut register = false;
    let mut cwd = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--relogin" => action = merge(action, Action::Relogin).map_err(&bad)?,
            "--logout" => action = merge(action, Action::Logout).map_err(&bad)?,
            "--status" => action = merge(action, Action::Status).map_err(&bad)?,
            "--server" => {
                server = Some(
                    it.next()
                        .ok_or_else(|| bad("--server 缺少参数".into()))?
                        .clone(),
                )
            }
            "--cwd" => {
                cwd = Some(PathBuf::from(
                    it.next().ok_or_else(|| bad("--cwd 缺少参数".into()))?,
                ))
            }
            "--user" => {
                username = Some(
                    it.next()
                        .ok_or_else(|| bad("--user 缺少参数".into()))?
                        .clone(),
                )
            }
            "--password" => {
                password = Some(
                    it.next()
                        .ok_or_else(|| bad("--password 缺少参数".into()))?
                        .clone(),
                )
            }
            "--register" => register = true,
            "-h" | "--help" => return Err(HappyError::Usage(usage().to_string())),
            other => return Err(bad(format!("未知参数: {other}"))),
        }
    }
    let server = server
        .or_else(|| {
            env_server
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| DEFAULT_SERVER.to_string());
    let url = url::Url::parse(&server).map_err(|e| bad(format!("服务器地址无效: {e}")))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(bad("服务器地址必须是 http/https".into()));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(bad("服务器 URL 不得内嵌用户名或密码".into()));
    }
    if url.scheme() == "http" {
        let loopback = match url.host() {
            Some(url::Host::Ipv4(address)) => address.is_loopback(),
            Some(url::Host::Ipv6(address)) => address.is_loopback(),
            Some(url::Host::Domain(host)) => {
                host.trim_end_matches('.').eq_ignore_ascii_case("localhost")
            }
            None => false,
        };
        if !loopback {
            return Err(bad(
                "远程中继必须使用 HTTPS；明文 HTTP 仅允许 loopback".into()
            ));
        }
    }
    Ok(Args {
        action,
        server: server.trim_end_matches('/').to_string(),
        username,
        password,
        register,
        cwd,
    })
}

fn merge(cur: Action, new: Action) -> Result<Action, String> {
    if cur == Action::Serve {
        Ok(new)
    } else {
        Err("--relogin / --logout / --status 只能选一个".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str], env: Option<&str>) -> Result<Args, HappyError> {
        parse_with_env(
            &a.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            env,
            None,
            None,
        )
    }

    #[test]
    fn defaults() {
        let a = p(&[], None).unwrap();
        assert_eq!(a.action, Action::Serve);
        assert_eq!(a.server, DEFAULT_SERVER);
        assert!(a.username.is_none() && a.password.is_none() && !a.register);
    }

    #[test]
    fn server_priority_flag_over_env_over_default() {
        assert_eq!(
            p(&[], Some("https://e.example/")).unwrap().server,
            "https://e.example"
        );
        assert_eq!(
            p(
                &["--server", "http://localhost:2"],
                Some("https://e.example")
            )
            .unwrap()
            .server,
            "http://localhost:2"
        );
        assert_eq!(p(&[], Some("  ")).unwrap().server, DEFAULT_SERVER);
    }

    #[test]
    fn actions_are_exclusive() {
        assert_eq!(p(&["--logout"], None).unwrap().action, Action::Logout);
        assert_eq!(p(&["--status"], None).unwrap().action, Action::Status);
        assert!(p(&["--logout", "--relogin"], None).is_err());
    }

    #[test]
    fn rejects_bad_input() {
        assert!(p(&["--server"], None).is_err());
        assert!(p(&["--server", "ftp://x"], None).is_err());
        assert!(p(&["--server", "not a url"], None).is_err());
        assert!(p(&["--user"], None).is_err());
        assert!(p(&["--password"], None).is_err());
        assert!(p(&["--nope"], None).is_err());
    }

    #[test]
    fn account_args_and_env() {
        let a = p(
            &[
                "--user",
                "alice",
                "--password",
                "pw",
                "--register",
                "--cwd",
                "C:/w",
            ],
            None,
        )
        .unwrap();
        assert_eq!(a.username.as_deref(), Some("alice"));
        assert_eq!(a.password.as_deref(), Some("pw"));
        assert!(a.register);
        assert_eq!(a.cwd, Some(PathBuf::from("C:/w")));
        let args: Vec<String> = vec![];
        let b = parse_with_env(&args, None, Some("bob".into()), Some("secret".into())).unwrap();
        assert_eq!(
            (b.username.as_deref(), b.password.as_deref()),
            (Some("bob"), Some("secret"))
        );
        let c = parse_with_env(
            &["--user".to_string(), "carol".to_string()],
            None,
            Some("bob".into()),
            None,
        )
        .unwrap();
        assert_eq!(c.username.as_deref(), Some("carol"), "命令行优先于环境变量");
    }

    #[test]
    fn debug_output_redacts_password_and_server_url() {
        let args = parse_with_env(
            &[
                "--server".into(),
                "https://example.com/?token=url-secret".into(),
            ],
            None,
            None,
            Some("password-secret".into()),
        )
        .unwrap();
        let debug = format!("{args:?}");
        assert!(!debug.contains("password-secret"));
        assert!(!debug.contains("url-secret"));
        assert!(debug.contains("[redacted]"));
    }

    #[test]
    fn plaintext_http_is_limited_to_loopback_and_url_userinfo_is_rejected() {
        for server in ["http://relay.example.com", "http://192.0.2.1:27197"] {
            assert!(p(&["--server", server], None).is_err(), "accepted {server}");
        }
        assert!(p(&["--server", "http://localhost:8080"], None).is_ok());
        assert!(p(&["--server", "http://[::1]:8080"], None).is_ok());
        assert!(p(&["--server", "https://user:password@example.com"], None).is_err());
    }
}
