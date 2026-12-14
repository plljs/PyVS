//! `poem Androidlogin` 转发。
//!
//! 手机中继需要查询运行时（`poem-gui-core`），而 `poem-gui-core` 依赖本 crate，
//! 所以不能在这里直接链接它。这里只负责找到同目录下的 `poem-android` 可执行文件，
//! 原样转交参数、继承终端（二维码和日志直接显示），并返回它的退出码。

use poem_i18n::{t, t_with_params};
use std::path::{Path, PathBuf};

/// 子命令名（大小写敏感，与文档一致）。
pub const SUBCOMMAND: &str = "Androidlogin";

#[cfg(windows)]
const HELPER: &str = "poem-android.exe";
#[cfg(not(windows))]
const HELPER: &str = "poem-android";

/// 参数是否是 `Androidlogin` 子命令。
pub fn is_android_login(first_arg: Option<&str>) -> bool {
    first_arg == Some(SUBCOMMAND)
}

/// 在 `exe_dir` 里找 helper；找不到返回 `None`。
pub fn find_helper(exe_dir: &Path) -> Option<PathBuf> {
    let p = exe_dir.join(HELPER);
    p.is_file().then_some(p)
}

/// 找不到 helper 时给用户的提示（说明怎么得到它）。
pub fn missing_helper_message(exe_dir: &Path) -> String {
    format!(
        "找不到 {HELPER}（在 {} 中查找）。\n\
         请先构建它：cargo build -p poem-Android --features cli --release\n\
         并把 target\\release\\{HELPER} 放到与 poem-cli 相同的目录。",
        exe_dir.display()
    )
}

/// 执行转发，返回进程退出码。`args` 为 `Androidlogin` 之后的参数。
pub fn run(args: &[String]) -> i32 {
    let exe_dir = match std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        Some(d) => d,
        None => {
            eprintln!("{}", t("cli.androidForward.exeDirUnknown"));
            return 1;
        }
    };
    let Some(helper) = find_helper(&exe_dir) else {
        eprintln!("{}", missing_helper_message(&exe_dir));
        return 127;
    };
    match std::process::Command::new(&helper)
        .arg(SUBCOMMAND)
        .args(args)
        .status()
    {
        Ok(status) => status.code().unwrap_or(1),
        Err(e) => {
            let helper_path = helper.display().to_string();
            let error = e.to_string();
            eprintln!(
                "{}",
                t_with_params(
                    "cli.androidForward.spawnFailed",
                    &[("helper", helper_path.as_str()), ("error", error.as_str())],
                )
            );
            126
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_only_exact_subcommand() {
        assert!(is_android_login(Some("Androidlogin")));
        assert!(!is_android_login(Some("androidlogin")));
        assert!(!is_android_login(Some("login")));
        assert!(!is_android_login(None));
    }

    #[test]
    fn finds_helper_only_when_present() {
        let dir = std::env::temp_dir().join(format!("poem-fwd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(find_helper(&dir), None);
        std::fs::write(dir.join(HELPER), b"x").unwrap();
        assert_eq!(find_helper(&dir), Some(dir.join(HELPER)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_message_names_helper_and_build_command() {
        let m = missing_helper_message(Path::new("C:/x"));
        assert!(m.contains(HELPER) && m.contains("--features cli"));
    }
}
