//! 系统浏览器/路径打开辅助工具。
//!
//! 对应旧版 TS 的 `src/utils/browser.ts`：验证浏览器 URL，遵循 `BROWSER` 环境变量，
//! 并根据子进程退出码报告成功，而不是把进程创建视为成功。

use poem_i18n::t_with_params;
use std::ffi::OsString;
use std::process::Command;
use url::Url;

/// 尝试调用外部打开器的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalOpenResult {
    /// 为当前平台选择的程序。
    pub program: String,
    /// 传递给程序的参数。
    pub args: Vec<String>,
    /// 进程启动后的退出码。
    pub exit_code: Option<i32>,
}

impl ExternalOpenResult {
    /// 打开器是否成功完成。
    pub fn success(&self) -> bool {
        self.exit_code == Some(0)
    }
}

/// 测试所用抽象，用于避免启动图形界面应用。
pub trait ExternalCommandRunner {
    /// 运行外部程序并返回退出码。
    fn run(&self, program: &str, args: &[String]) -> Result<Option<i32>, String>;
}

/// 真实的外部命令运行器。
#[derive(Debug, Default)]
pub struct ProcessExternalCommandRunner;

impl ExternalCommandRunner for ProcessExternalCommandRunner {
    fn run(&self, program: &str, args: &[String]) -> Result<Option<i32>, String> {
        let status = Command::new(program).args(args).status().map_err(|error| {
            let err_str = error.to_string();
            t_with_params(
                "browser.cannotExecuteExternalCommand",
                &[("program", program), ("error", &err_str)],
            )
        })?;
        Ok(status.code())
    }
}

/// 在系统浏览器中打开 HTTP(S) URL。
pub fn open_browser(url: &str) -> Result<ExternalOpenResult, String> {
    let runner = ProcessExternalCommandRunner;
    open_browser_with_runner(url, std::env::var_os("BROWSER"), &runner)
}

/// 使用系统默认处理程序打开路径。
pub fn open_path(path: &str) -> Result<ExternalOpenResult, String> {
    let runner = ProcessExternalCommandRunner;
    open_path_with_runner(path, &runner)
}

/// Testable `openBrowser` implementation.
pub fn open_browser_with_runner(
    raw_url: &str,
    browser_env: Option<OsString>,
    runner: &dyn ExternalCommandRunner,
) -> Result<ExternalOpenResult, String> {
    validate_browser_url(raw_url)?;
    let browser_env = browser_env.and_then(|value| value.into_string().ok());
    let (program, args) = if cfg!(target_os = "windows") {
        if let Some(browser) = browser_env.filter(|value| !value.trim().is_empty()) {
            (browser, vec![format!("\"{raw_url}\"")])
        } else {
            (
                "rundll32".to_string(),
                vec!["url,OpenURL".to_string(), raw_url.to_string()],
            )
        }
    } else {
        let program = browser_env
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| {
                if cfg!(target_os = "macos") {
                    "open".to_string()
                } else {
                    "xdg-open".to_string()
                }
            });
        (program, vec![raw_url.to_string()])
    };
    run_external_open(program, args, runner)
}

/// Testable `openPath` implementation.
pub fn open_path_with_runner(
    path: &str,
    runner: &dyn ExternalCommandRunner,
) -> Result<ExternalOpenResult, String> {
    let (program, args) = if cfg!(target_os = "windows") {
        ("explorer".to_string(), vec![path.to_string()])
    } else if cfg!(target_os = "macos") {
        ("open".to_string(), vec![path.to_string()])
    } else {
        ("xdg-open".to_string(), vec![path.to_string()])
    };
    run_external_open(program, args, runner)
}

fn run_external_open(
    program: String,
    args: Vec<String>,
    runner: &dyn ExternalCommandRunner,
) -> Result<ExternalOpenResult, String> {
    let exit_code = runner.run(&program, &args)?;
    Ok(ExternalOpenResult {
        program,
        args,
        exit_code,
    })
}

fn validate_browser_url(raw_url: &str) -> Result<(), String> {
    let parsed = Url::parse(raw_url)
        .map_err(|_| t_with_params("cli.browser.invalidUrlFormat", &[("url", raw_url)]))?;
    match parsed.scheme() {
        "http" | "https" => Ok(()),
        protocol => Err(t_with_params(
            "cli.browser.invalidUrlProtocol",
            &[("protocol", protocol)],
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct RecordingRunner {
        calls: Mutex<Vec<(String, Vec<String>)>>,
        result: Result<Option<i32>, String>,
    }

    impl Default for RecordingRunner {
        fn default() -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                result: Ok(Some(0)),
            }
        }
    }

    impl ExternalCommandRunner for RecordingRunner {
        fn run(&self, program: &str, args: &[String]) -> Result<Option<i32>, String> {
            self.calls
                .lock()
                .unwrap()
                .push((program.to_string(), args.to_vec()));
            self.result.clone()
        }
    }

    #[test]
    fn open_browser_rejects_non_http_protocol_without_running_command() {
        let runner = RecordingRunner::default();

        let error = open_browser_with_runner("file:///tmp/report.html", None, &runner).unwrap_err();

        assert!(error.contains("Invalid URL protocol"));
        assert!(runner.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn open_browser_uses_browser_env_on_non_windows() {
        if cfg!(target_os = "windows") {
            return;
        }
        let runner = RecordingRunner::default();

        let result = open_browser_with_runner(
            "https://poem.ai",
            Some(OsString::from("custom-browser")),
            &runner,
        )
        .unwrap();

        assert_eq!(result.program, "custom-browser");
        assert_eq!(result.args, vec!["https://poem.ai"]);
        assert!(result.success());
    }

    #[test]
    fn open_browser_success_requires_zero_exit_code() {
        let runner = RecordingRunner {
            calls: Mutex::new(Vec::new()),
            result: Ok(Some(3)),
        };

        let result = open_browser_with_runner("https://poem.ai", None, &runner).unwrap();

        assert!(!result.success());
        assert_eq!(result.exit_code, Some(3));
    }
}
