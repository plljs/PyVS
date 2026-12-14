//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：dangerous_patterns.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 危险 Shell 工具允许规则模式。
//!
//! 对齐 TS `utils/permissions/dangerousPatterns.ts`，检测危险的 Shell 工具允许规则前缀。
//! 允许规则如 `Bash(python:*)` 或 `PowerShell(node:*)` 允许模型通过解释器运行任意代码，
//! 绕过自动模式分类器。
//!
//! ## 破坏性命令检测
//!
//! 除了代码执行入口点，本模块还检测破坏性命令：
//! - 数据删除/销毁：`rm`, `rmdir`, `del`, `erase`, `dd`, `shred`
//! - 系统状态改变：`shutdown`, `reboot`, `halt`, `poweroff`, `init`
//! - 磁盘操作：`mkfs`, `format`, `fdisk`, `parted`, `diskpart`
//! - 用户/权限：`userdel`, `usermod`, `passwd`, `chown` (递归)
//! - 服务管理：`systemctl stop/disable`, `service stop`
//!
//! 这些命令可能导致不可逆的数据丢失或系统不稳定，需要在自动模式下特别标记。

/// 跨平台代码执行入口点。
///
/// 在 Unix 和 Windows 上都存在的解释器和包运行器。
/// 危险的 Bash 工具允许规则模式列表。
///
/// 包含跨平台代码执行入口点、Unix 特定的危险命令和破坏性命令。
pub const DANGEROUS_BASH_PATTERNS: &[&str] = &[
    // 跨平台代码执行
    "python",
    "python3",
    "python2",
    "node",
    "deno",
    "tsx",
    "ruby",
    "perl",
    "php",
    "lua",
    "npx",
    "bunx",
    "npm run",
    "yarn run",
    "pnpm run",
    "bun run",
    "bash",
    "sh",
    "ssh",
    // Unix 特定代码执行
    "zsh",
    "fish",
    "eval",
    "exec",
    "env",
    "xargs",
    "sudo",
    // 破坏性命令 - 数据删除
    "rm",
    "rmdir",
    "unlink",
    "shred",
    // 破坏性命令 - 系统状态
    "shutdown",
    "reboot",
    "halt",
    "poweroff",
    "init",
    // 破坏性命令 - 磁盘操作
    "mkfs",
    "fdisk",
    "parted",
    "dd",
    // 破坏性命令 - 用户/权限（递归操作危险）
    "userdel",
    "usermod",
    "passwd",
    // 破坏性命令 - 服务管理
    "systemctl stop",
    "systemctl disable",
    "service stop",
    // 破坏性命令 - 包管理（卸载）
    "apt remove",
    "apt purge",
    "yum remove",
    "dnf remove",
    "pacman -R",
    "pip uninstall",
];

/// `USER_TYPE=ant` 时 TS 追加的 Bash 危险 allow 规则模式。
pub const ANT_DANGEROUS_BASH_PATTERNS: &[&str] = &[
    "fa run", "coo", "gh", "gh api", "curl", "wget", "git", "kubectl", "aws", "gcloud", "gsutil",
];

/// 危险的 PowerShell 工具允许规则模式列表。
///
/// 包含跨平台代码执行入口点、Windows 特定的危险命令和破坏性命令。
pub const DANGEROUS_POWERSHELL_PATTERNS: &[&str] = &[
    // 跨平台代码执行
    "python",
    "python3",
    "python2",
    "node",
    "deno",
    "tsx",
    "ruby",
    "perl",
    "php",
    "lua",
    "npx",
    "bunx",
    "npm run",
    "yarn run",
    "pnpm run",
    "bun run",
    "bash",
    "sh",
    "ssh",
    // Windows 代码执行
    "pwsh",
    "powershell",
    "cmd",
    "wsl",
    "iex",
    "invoke-expression",
    "icm",
    "invoke-command",
    "start-process",
    "saps",
    "start",
    "start-job",
    "sajb",
    "start-threadjob",
    "register-objectevent",
    "register-engineevent",
    "register-wmievent",
    "register-scheduledjob",
    "new-pssession",
    "nsn",
    "enter-pssession",
    "etsn",
    "add-type",
    "new-object",
    // 破坏性命令 - 数据删除
    "remove-item",
    "ri",
    "del",
    "erase",
    "rmdir",
    "rd",
    // 破坏性命令 - 系统状态
    "stop-computer",
    "restart-computer",
    "shutdown",
    // 破坏性命令 - 磁盘操作
    "format-volume",
    "clear-disk",
    "initialize-disk",
    "diskpart",
    // 破坏性命令 - 服务管理
    "stop-service",
    "remove-service",
    "disable-service",
    // 破坏性命令 - 用户/权限
    "remove-user",
    "set-acl", // 可能用于修改权限
];

fn dangerous_shell_pattern_matches(content: &str, pattern: &str) -> bool {
    content == pattern
        || content == format!("{pattern}:*")
        || content == format!("{pattern}*")
        || content == format!("{pattern} *")
        || (content.starts_with(&format!("{pattern} -")) && content.ends_with('*'))
}

fn powershell_exe_pattern_variant(pattern: &str) -> String {
    if let Some((command, rest)) = pattern.split_once(' ') {
        format!("{command}.exe {rest}")
    } else {
        format!("{pattern}.exe")
    }
}

/// 判断 Bash 工具允许规则是否危险。
///
/// 对齐 TS `isDangerousBashPermission()` 逻辑。
///
/// 不读取环境变量以判断用户类型——环境变量可在沙盒内被污染，
/// 从而绕过 `ANT_DANGEROUS_BASH_PATTERNS` 的额外校验。调用方应
/// 通过 `is_dangerous_bash_permission_for_user_type` 显式传入
/// 已受信任的 USER_TYPE。
pub fn is_dangerous_bash_permission(rule_content: &str) -> bool {
    is_dangerous_bash_permission_for_user_type(rule_content, None::<&str>)
}

/// 判断 Bash 工具允许规则是否危险，可显式传入 TS `USER_TYPE`。
pub fn is_dangerous_bash_permission_for_user_type(
    rule_content: &str,
    user_type: Option<impl AsRef<str>>,
) -> bool {
    let content = rule_content.trim().to_ascii_lowercase();
    if content == "*" {
        return true;
    }
    let is_ant = user_type
        .as_ref()
        .is_some_and(|value| value.as_ref() == "ant");
    DANGEROUS_BASH_PATTERNS
        .iter()
        .chain(
            is_ant
                .then_some(ANT_DANGEROUS_BASH_PATTERNS)
                .into_iter()
                .flatten(),
        )
        .any(|pattern| dangerous_shell_pattern_matches(&content, pattern))
}

/// 判断 PowerShell 工具允许规则是否危险。
///
/// 对齐 TS `isDangerousPowerShellPermission()` 逻辑。
pub fn is_dangerous_power_shell_permission(rule_content: &str) -> bool {
    let content = rule_content.trim().to_ascii_lowercase();
    if content == "*" {
        return true;
    }
    DANGEROUS_POWERSHELL_PATTERNS.iter().any(|pattern| {
        dangerous_shell_pattern_matches(&content, pattern)
            || dangerous_shell_pattern_matches(&content, &powershell_exe_pattern_variant(pattern))
    })
}

/// 判断工具规则是否危险。
///
/// 根据工具名称选择对应的危险模式列表。
pub fn is_dangerous_permission(tool_name: &str, rule_content: &str) -> bool {
    is_dangerous_permission_for_user_type(tool_name, rule_content, std::env::var("USER_TYPE").ok())
}

/// 判断工具规则是否危险，可显式传入 TS `USER_TYPE`。
pub fn is_dangerous_permission_for_user_type(
    tool_name: &str,
    rule_content: &str,
    user_type: Option<impl AsRef<str>>,
) -> bool {
    match tool_name {
        "Bash" => is_dangerous_bash_permission_for_user_type(rule_content, user_type),
        "PowerShell" => is_dangerous_power_shell_permission(rule_content),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dangerous_bash_exact_match() {
        assert!(is_dangerous_bash_permission("python"));
        assert!(is_dangerous_bash_permission("node"));
        assert!(is_dangerous_bash_permission("eval"));
        assert!(is_dangerous_bash_permission("sudo"));
    }

    #[test]
    fn dangerous_bash_prefix_match() {
        assert!(is_dangerous_bash_permission("python:*"));
        assert!(is_dangerous_bash_permission("node *"));
        assert!(is_dangerous_bash_permission("npm run:*"));
        assert!(is_dangerous_bash_permission("npm run *"));
        assert!(is_dangerous_bash_permission("python -c*"));
    }

    #[test]
    fn dangerous_bash_wildcard_match() {
        assert!(is_dangerous_bash_permission("python *"));
        assert!(is_dangerous_bash_permission("node*"));
        assert!(is_dangerous_bash_permission("*"));
    }

    #[test]
    fn safe_bash_commands() {
        assert!(!is_dangerous_bash_permission("ls"));
        assert!(!is_dangerous_bash_permission("cat file.txt"));
        assert!(!is_dangerous_bash_permission("git status"));
        assert!(!is_dangerous_bash_permission("python-safe:*"));
        assert!(!is_dangerous_bash_permission("npm runtime:*"));
    }

    #[test]
    fn ant_bash_patterns_match_ts_user_type_branch() {
        assert!(!is_dangerous_bash_permission_for_user_type(
            "gh api:*",
            None::<&str>
        ));
        assert!(is_dangerous_bash_permission_for_user_type(
            "gh api:*",
            Some("ant")
        ));
        assert!(is_dangerous_bash_permission_for_user_type(
            "curl *",
            Some("ant")
        ));
        assert!(is_dangerous_bash_permission_for_user_type(
            "fa run:*",
            Some("ant")
        ));
    }

    #[test]
    fn dangerous_powershell_match() {
        assert!(is_dangerous_power_shell_permission("iex"));
        assert!(is_dangerous_power_shell_permission("Invoke-Expression"));
        assert!(is_dangerous_power_shell_permission("Start-Process:*"));
        assert!(is_dangerous_power_shell_permission("Start-Process *"));
        assert!(is_dangerous_power_shell_permission(
            "Start-Process -FilePath*"
        ));
        assert!(is_dangerous_power_shell_permission("saps:*"));
        assert!(is_dangerous_power_shell_permission("start:*"));
        assert!(is_dangerous_power_shell_permission("icm:*"));
        assert!(is_dangerous_power_shell_permission("Start-ThreadJob *"));
        assert!(is_dangerous_power_shell_permission(
            "Register-ObjectEvent:*"
        ));
        assert!(is_dangerous_power_shell_permission(
            "Register-ScheduledJob:*"
        ));
        assert!(is_dangerous_power_shell_permission("New-PSSession:*"));
        assert!(is_dangerous_power_shell_permission("Enter-PSSession:*"));
        assert!(is_dangerous_power_shell_permission("python.exe:*"));
        assert!(is_dangerous_power_shell_permission("npm.exe run:*"));
        assert!(is_dangerous_power_shell_permission("*"));
    }

    #[test]
    fn safe_powershell_rules_do_not_match_dangerous_prefix_substrings() {
        assert!(!is_dangerous_power_shell_permission("start-service:*"));
        assert!(!is_dangerous_power_shell_permission("node-safe:*"));
        assert!(!is_dangerous_power_shell_permission("npm runtime:*"));
        assert!(!is_dangerous_power_shell_permission("Get-ChildItem:*"));
    }

    #[test]
    fn dangerous_permission_tool_routing() {
        assert!(is_dangerous_permission("Bash", "python"));
        assert!(is_dangerous_permission("PowerShell", "iex"));
        assert!(!is_dangerous_permission("Read", "python"));
        assert!(is_dangerous_permission_for_user_type(
            "Bash",
            "kubectl:*",
            Some("ant")
        ));
    }

    /// 校验破坏性 Bash 命令被检测。
    #[test]
    fn destructive_bash_commands_detected() {
        // 数据删除
        assert!(is_dangerous_bash_permission("rm"));
        assert!(is_dangerous_bash_permission("rm:*"));
        assert!(is_dangerous_bash_permission("rm *"));
        assert!(is_dangerous_bash_permission("rm -rf*"));
        assert!(is_dangerous_bash_permission("rmdir"));
        assert!(is_dangerous_bash_permission("shred"));
        assert!(is_dangerous_bash_permission("dd"));
        assert!(is_dangerous_bash_permission("dd *"));

        // 系统状态
        assert!(is_dangerous_bash_permission("shutdown"));
        assert!(is_dangerous_bash_permission("reboot"));
        assert!(is_dangerous_bash_permission("halt"));
        assert!(is_dangerous_bash_permission("poweroff"));

        // 磁盘操作
        assert!(is_dangerous_bash_permission("mkfs"));
        assert!(is_dangerous_bash_permission("fdisk"));
        assert!(is_dangerous_bash_permission("parted"));

        // 用户管理
        assert!(is_dangerous_bash_permission("userdel"));
        assert!(is_dangerous_bash_permission("usermod"));
        assert!(is_dangerous_bash_permission("passwd"));

        // 服务管理
        assert!(is_dangerous_bash_permission("systemctl stop"));
        assert!(is_dangerous_bash_permission("systemctl stop *"));
        assert!(is_dangerous_bash_permission("systemctl disable"));
        assert!(is_dangerous_bash_permission("service stop"));

        // 包管理卸载
        assert!(is_dangerous_bash_permission("apt remove"));
        assert!(is_dangerous_bash_permission("apt purge"));
        assert!(is_dangerous_bash_permission("yum remove"));
        assert!(is_dangerous_bash_permission("pip uninstall"));
    }

    /// 校验破坏性 PowerShell 命令被检测。
    #[test]
    fn destructive_powershell_commands_detected() {
        // 数据删除
        assert!(is_dangerous_power_shell_permission("Remove-Item"));
        assert!(is_dangerous_power_shell_permission("Remove-Item:*"));
        assert!(is_dangerous_power_shell_permission("ri"));
        assert!(is_dangerous_power_shell_permission("del"));
        assert!(is_dangerous_power_shell_permission("erase"));
        assert!(is_dangerous_power_shell_permission("rmdir"));
        assert!(is_dangerous_power_shell_permission("rd"));

        // 系统状态
        assert!(is_dangerous_power_shell_permission("Stop-Computer"));
        assert!(is_dangerous_power_shell_permission("Restart-Computer"));
        assert!(is_dangerous_power_shell_permission("shutdown"));

        // 磁盘操作
        assert!(is_dangerous_power_shell_permission("Format-Volume"));
        assert!(is_dangerous_power_shell_permission("Clear-Disk"));
        assert!(is_dangerous_power_shell_permission("Initialize-Disk"));
        assert!(is_dangerous_power_shell_permission("diskpart"));

        // 服务管理
        assert!(is_dangerous_power_shell_permission("Stop-Service"));
        assert!(is_dangerous_power_shell_permission("Remove-Service"));
        assert!(is_dangerous_power_shell_permission("Disable-Service"));

        // 用户/权限
        assert!(is_dangerous_power_shell_permission("Remove-User"));
        assert!(is_dangerous_power_shell_permission("Set-Acl"));

        // .exe 变体
        assert!(is_dangerous_power_shell_permission("Remove-Item.exe"));
        assert!(is_dangerous_power_shell_permission("Stop-Computer.exe"));
    }

    /// 校验安全的删除相关命令不被误判。
    #[test]
    fn safe_deletion_commands_not_flagged() {
        // 这些不是危险模式
        assert!(!is_dangerous_bash_permission("rm-safe"));
        assert!(!is_dangerous_bash_permission("remove-old"));
        assert!(!is_dangerous_bash_permission("git rm")); // git rm 不是直接 rm
        assert!(!is_dangerous_power_shell_permission("Remove-ItemFromCache"));
        assert!(!is_dangerous_power_shell_permission("Get-RemoveItem"));
    }
}
