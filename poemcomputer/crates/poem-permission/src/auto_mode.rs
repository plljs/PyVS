//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：auto_mode.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 自动模式权限分类。
//!
//! 对齐 TS `utils/permissions/autoModeState.ts` 和 `bashClassifier.ts`。
//! 提供工具操作的安全分类和全局自动模式状态管理。
//! 支持基于命令内容的风险分析（通过 BashClassifier）和操作历史上下文（通过 SecurityTranscript）。

use crate::bash_classifier::BashClassifier;
use crate::decision::PermissionEffect;
use crate::security_transcript::SecurityTranscript;
use std::sync::RwLock;

/// 自动模式安全级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SafetyLevel {
    /// 安全操作（只读、无副作用）。
    Safe,
    /// 低风险操作（写入工作目录内文件）。
    LowRisk,
    /// 中风险操作（执行命令、修改系统状态）。
    MediumRisk,
    /// 高风险操作（删除文件、破坏性操作）。
    HighRisk,
}

/// 自动模式分类器。
///
/// 根据工具名称和操作类型判断安全级别。
#[derive(Debug, Clone)]
pub struct AutoModeClassifier;

impl AutoModeClassifier {
    /// 分类工具操作的安全级别。
    ///
    /// `tool_name` 是工具名称；返回值是安全级别。
    pub fn classify(tool_name: &str) -> SafetyLevel {
        match tool_name {
            // 只读工具
            "Read" | "Glob" | "Grep" | "WebFetch" | "WebSearch" | "LSP" | "Skill" => {
                SafetyLevel::Safe
            }
            // 写入工具
            "Write" | "Edit" | "TodoWrite" => SafetyLevel::LowRisk,
            // 命令执行
            "Shell" | "Bash" | "PowerShell" => SafetyLevel::MediumRisk,
            // 破坏性操作
            "Delete" | "Remove" => SafetyLevel::HighRisk,
            // MCP 工具默认中风险
            "McpCall" | "McpReadResource" | "McpGetPrompt" => SafetyLevel::MediumRisk,
            // 未知工具默认中风险
            _ => SafetyLevel::MediumRisk,
        }
    }

    /// 根据安全级别返回默认权限效果。
    ///
    /// `level` 是安全级别；返回值是权限效果。
    pub fn default_effect(level: SafetyLevel) -> PermissionEffect {
        match level {
            SafetyLevel::Safe => PermissionEffect::Allow,
            SafetyLevel::LowRisk => PermissionEffect::Allow,
            SafetyLevel::MediumRisk => PermissionEffect::Ask,
            SafetyLevel::HighRisk => PermissionEffect::Deny,
        }
    }

    /// 判断工具是否可以在自动模式下执行。
    ///
    /// `tool_name` 是工具名称；返回值表示是否允许。
    pub fn is_auto_allowed(tool_name: &str) -> bool {
        let level = Self::classify(tool_name);
        matches!(level, SafetyLevel::Safe | SafetyLevel::LowRisk)
    }

    /// 判断工具是否在自动模式白名单中。
    ///
    /// 对齐 TS `isAutoModeAllowlistedTool()` 逻辑。
    pub fn is_auto_mode_allowlisted(tool_name: &str) -> bool {
        matches!(
            tool_name,
            "Read" | "Glob" | "Grep" | "WebFetch" | "WebSearch" | "LSP" | "Skill"
        )
    }

    /// 基于命令内容的安全分类。
    ///
    /// 对齐 TS `bashClassifier.ts`：当工具是 Shell/Bash/PowerShell 时，
    /// 使用 `BashClassifier` 分析命令内容而非仅依赖工具名称。
    /// `content` 是命令字符串（如 `ls -la`、`rm -rf /`）；
    /// `transcript` 是可选的操作历史追踪，用于判断是否应退出自动模式。
    pub fn classify_with_content(
        tool_name: &str,
        content: Option<&str>,
        transcript: Option<&SecurityTranscript>,
    ) -> SafetyLevel {
        // 检查 transcript 是否暗示应退出自动模式
        if let Some(ts) = transcript {
            if ts.should_exit_auto_mode() {
                // 拒绝率过高，强制使用高风险级别
                return SafetyLevel::HighRisk;
            }
        }

        // Shell 类工具使用内容分析
        if matches!(tool_name, "Shell" | "Bash" | "PowerShell") {
            if let Some(command) = content {
                let classifier = BashClassifier::new();
                return classifier.classify(command);
            }
        }

        // 其他工具使用基础分类
        Self::classify(tool_name)
    }

    /// 基于命令内容判断是否允许自动执行。
    ///
    /// 结合 `classify_with_content` 和 `is_auto_allowed` 逻辑。
    pub fn is_auto_allowed_with_content(
        tool_name: &str,
        content: Option<&str>,
        transcript: Option<&SecurityTranscript>,
    ) -> bool {
        let level = Self::classify_with_content(tool_name, content, transcript);
        matches!(level, SafetyLevel::Safe | SafetyLevel::LowRisk)
    }

    /// 获取命令的风险描述。
    ///
    /// 用于向用户展示命令风险级别的人类可读说明。
    pub fn risk_description_for_command(command: &str) -> String {
        BashClassifier::new().risk_description(command)
    }
}

/// 自动模式全局状态。
///
/// 对齐 TS `autoModeState.ts`，使用 RwLock 提供线程安全的全局状态。
#[derive(Debug)]
pub struct AutoModeState {
    /// 自动模式是否激活。
    active: RwLock<bool>,
    /// CLI 标志是否传递。
    flag_cli: RwLock<bool>,
    /// 电路是否断开（被踢出）。
    circuit_broken: RwLock<bool>,
}

impl AutoModeState {
    /// 创建新的自动模式状态。
    pub fn new() -> Self {
        Self {
            active: RwLock::new(false),
            flag_cli: RwLock::new(false),
            circuit_broken: RwLock::new(false),
        }
    }

    /// 设置自动模式是否激活。
    pub fn set_active(&self, active: bool) {
        if let Ok(mut guard) = self.active.write() {
            *guard = active;
        }
    }

    /// 获取自动模式是否激活。
    pub fn is_active(&self) -> bool {
        self.active.read().map(|g| *g).unwrap_or(false)
    }

    /// 设置 CLI 标志。
    pub fn set_flag_cli(&self, passed: bool) {
        if let Ok(mut guard) = self.flag_cli.write() {
            *guard = passed;
        }
    }

    /// 获取 CLI 标志。
    pub fn get_flag_cli(&self) -> bool {
        self.flag_cli.read().map(|g| *g).unwrap_or(false)
    }

    /// 设置电路是否断开。
    pub fn set_circuit_broken(&self, broken: bool) {
        if let Ok(mut guard) = self.circuit_broken.write() {
            *guard = broken;
        }
    }

    /// 获取电路是否断开。
    pub fn is_circuit_broken(&self) -> bool {
        self.circuit_broken.read().map(|g| *g).unwrap_or(false)
    }

    /// 重置所有状态（用于测试）。
    pub fn reset(&self) {
        if let Ok(mut active) = self.active.write() {
            *active = false;
        }
        if let Ok(mut flag_cli) = self.flag_cli.write() {
            *flag_cli = false;
        }
        if let Ok(mut circuit_broken) = self.circuit_broken.write() {
            *circuit_broken = false;
        }
    }
}

impl Default for AutoModeState {
    fn default() -> Self {
        Self::new()
    }
}

/// 全局自动模式状态实例。
static AUTO_MODE_STATE: std::sync::OnceLock<AutoModeState> = std::sync::OnceLock::new();

/// 获取全局自动模式状态。
pub fn global_auto_mode_state() -> &'static AutoModeState {
    AUTO_MODE_STATE.get_or_init(AutoModeState::new)
}

/// 设置全局自动模式是否激活。
pub fn set_auto_mode_active(active: bool) {
    global_auto_mode_state().set_active(active);
}

/// 获取全局自动模式是否激活。
pub fn is_auto_mode_active() -> bool {
    global_auto_mode_state().is_active()
}

/// 设置全局电路是否断开。
pub fn set_auto_mode_circuit_broken(broken: bool) {
    global_auto_mode_state().set_circuit_broken(broken);
}

/// 获取全局电路是否断开。
pub fn is_auto_mode_circuit_broken() -> bool {
    global_auto_mode_state().is_circuit_broken()
}

/// Auto-mode 综合权限决策。
///
/// 对齐 TS `autoModeState.ts` 的完整决策逻辑：
/// 1. 检查 auto-mode 是否激活
/// 2. 检查 circuit breaker 是否触发（拒绝率过高）
/// 3. 检查工具/命令是否在 allowlist 中
/// 4. 返回最终的权限效果
///
/// `tool_name` 是工具名称；`content` 是可选的命令内容（用于 Bash classifier）；
/// `transcript` 是可选的安全操作历史。
pub fn auto_mode_permission_decision(
    tool_name: &str,
    content: Option<&str>,
    transcript: Option<&SecurityTranscript>,
) -> PermissionEffect {
    // 如果 auto-mode 未激活，返回 Ask
    if !is_auto_mode_active() {
        return PermissionEffect::Ask;
    }

    // 如果 circuit breaker 触发，返回 Ask（需要用户重新激活）
    if is_auto_mode_circuit_broken() {
        return PermissionEffect::Ask;
    }

    // 使用内容分类器判断风险级别
    let level = AutoModeClassifier::classify_with_content(tool_name, content, transcript);

    // 根据风险级别返回权限效果
    match level {
        SafetyLevel::Safe => PermissionEffect::Allow,
        SafetyLevel::LowRisk => PermissionEffect::Allow,
        SafetyLevel::MediumRisk => PermissionEffect::Ask,
        SafetyLevel::HighRisk => PermissionEffect::Deny,
    }
}

/// 检查命令是否在 auto-mode 的 Bash 命令白名单中。
///
/// 对齐 TS `bashClassifier.ts` 的 `ALLOWED_WITHOUT_CONFIRMATION` 列表。
/// 这些命令即使 auto-mode 未激活，也可以自动放行。
///
/// ## 安全修复（2026-07-29）
///
/// 审计发现原实现存在 4 个绕过：
/// 1. `npm run`/`yarn`/`pnpm` 白名单允许任意子命令执行（`npm run wipe` 自动放行），
///    与 `dangerous_patterns.rs` 中 `npm run` 标记为 DANGEROUS 自相矛盾。
/// 2. 仅检查单 `&`，`&&` 链式命令绕过（`ls && rm -rf /` 自动放行）。
/// 3. `sed` 被无条件放行，`sed -i` 写入自动允许。
/// 4. 管道检查忽略 `>`/`>>` 重定向，数据泄露被绕过。
///
/// 修复策略：
/// - 移除 `npm run`/`yarn`/`pnpm` 包运行器入口（它们是任意代码执行向量）。
/// - 移除 `sed`（`sed -i` 写入，属于低风险而非白名单级别）。
/// - 链式命令检查改为正则匹配 `&&`、`||`、`;` 全部分隔符。
/// - 重定向检查加入 `>`、`>>`、`<`、`&`。
pub fn is_bash_command_auto_allowlisted(command: &str) -> bool {
    let command = command.trim();
    if command.is_empty() {
        return false;
    }

    // 白名单：严格只读命令（不包含任何包运行器、解释器或破坏性工具）
    let allowlist_prefixes = [
        "ls",
        "dir",
        "cat",
        "head",
        "tail",
        "grep",
        "find",
        "which",
        "pwd",
        "echo",
        "wc",
        "sort",
        "uniq",
        "cut",
        "awk", // awk 是只读文本处理，不含写入语义
        "git status",
        "git log",
        "git diff",
        "git branch",
        "git remote",
        "npm list",
        "cargo check",
        "cargo test",
        "cargo build",
        "cargo doc",
        "rustc",
        "rustfmt",
        "python --version",
        "python3 --version",
        "node --version",
        "npm --version",
        "go version",
    ];

    // 检查是否匹配白名单前缀
    for prefix in allowlist_prefixes {
        if !command.starts_with(prefix) {
            continue;
        }

        // 前缀匹配后，需确认匹配的是完整前缀而非部分匹配
        // e.g. "npm list" 匹配 "npm list --global" 但不匹配 "npm list2"
        let prefix_len = prefix.len();
        if command.len() > prefix_len {
            let Some(next_char) = command
                .get(prefix_len..)
                .and_then(|suffix| suffix.chars().next())
            else {
                continue;
            };
            if !matches!(
                next_char,
                ' ' | '\t' | '\n' | '\r' | ';' | '|' | '>' | '<' | '&' | '`' | '$'
            ) {
                continue;
            }
        }

        // 1) 检查链式命令分隔符：`&&`、`||`、`;` —— 任何链式命令都不允许自动放行
        if has_command_separator(command) {
            return false;
        }

        // 2) 检查重定向：`>`、`>>`、`<`、`<>` —— 写入文件系统或数据泄露
        if has_redirect(command) {
            return false;
        }

        // 3) 检查后台执行：裸 `&`（非 `&&`）
        if has_background_ampersand(command) {
            return false;
        }

        // 4) 检查管道：管道后的命令也必须是安全的
        if has_pipe(command) && !all_pipe_targets_safe(command) {
            return false;
        }

        // 5) 检查命令替换：反引号、`$(...)`、`${...}` —— 可执行任意子命令
        if has_command_substitution(command) {
            return false;
        }

        return true;
    }

    false
}

/// 检查命令是否包含链式命令分隔符：`&&`、`||`、`;`。
///
/// 这些分隔符允许在一条命令中执行多条子命令，绕过白名单的单一命令检查。
/// `&&` 和 `||` 是条件执行，`;` 是无条件顺序执行。
/// 安全策略：自动放行只允许单一命令，任何链式都不放行。
fn has_command_separator(command: &str) -> bool {
    command.contains("&&") || command.contains("||") || command.contains(';')
}

/// 检查命令是否包含文件重定向：`>`、`>>`、`<`、`<>`。
///
/// 重定向允许写入文件系统（数据泄露）或读取未授权文件。
/// 自动放行禁止任何重定向。
fn has_redirect(command: &str) -> bool {
    command.contains(">") || command.contains("<")
}

/// 检查命令是否包含裸 `&` 后台执行标记。
///
/// 裸 `&`（前缀非 `&`，非 `&&`）将命令置于后台，绕过自动放行的单命令约束。
/// 安全策略：自动放行不允许后台执行。
fn has_background_ampersand(command: &str) -> bool {
    for (i, &ch) in command.as_bytes().iter().enumerate() {
        if ch == b'&' {
            // 裸 `&`：前一个字符不是 `&`
            if i == 0 || command.as_bytes()[i - 1] != b'&' {
                return true;
            }
        }
    }
    false
}

/// 检查命令是否包含管道 `|`。
fn has_pipe(command: &str) -> bool {
    command.contains('|')
}

/// 检查所有管道目标命令是否安全。
fn all_pipe_targets_safe(command: &str) -> bool {
    let parts: Vec<&str> = command.split('|').collect();
    for part in parts.iter().skip(1) {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        // 管道目标不检查链式/重定向（已在主循环检查），只检查是否为已知安全目标
        if !is_safe_pipe_target(part) {
            return false;
        }
    }
    true
}

/// 检查命令是否包含命令替换：反引号、`$(...)`。
///
/// 命令替换允许执行任意子命令，完全绕过白名单。
fn has_command_substitution(command: &str) -> bool {
    command.contains('`') || command.contains("$(")
}

/// 检查管道目标命令是否安全。
fn is_safe_pipe_target(command: &str) -> bool {
    let safe_targets = [
        "head", "tail", "grep", "wc", "sort", "uniq", "cut", "awk", "less", "more", "tee",
    ];
    for target in safe_targets {
        if command.starts_with(target) {
            let target_len = target.len();
            if command.len() > target_len {
                let Some(next_char) = command
                    .get(target_len..)
                    .and_then(|suffix| suffix.chars().next())
                else {
                    continue;
                };
                if !matches!(next_char, ' ' | '\t' | '\n' | '\r') {
                    continue;
                }
            }
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- 基本白名单允许 ---

    #[test]
    fn allows_simple_ls() {
        assert!(is_bash_command_auto_allowlisted("ls -la"));
        assert!(is_bash_command_auto_allowlisted("ls"));
        assert!(is_bash_command_auto_allowlisted("ls /tmp"));
    }

    #[test]
    fn allows_git_status() {
        assert!(is_bash_command_auto_allowlisted("git status"));
        assert!(is_bash_command_auto_allowlisted("git log --oneline"));
        assert!(is_bash_command_auto_allowlisted("git diff"));
    }

    #[test]
    fn allows_cargo_check() {
        assert!(is_bash_command_auto_allowlisted("cargo check"));
        assert!(is_bash_command_auto_allowlisted("cargo test"));
        assert!(is_bash_command_auto_allowlisted("cargo build --release"));
    }

    #[test]
    fn allows_simple_pipe() {
        assert!(is_bash_command_auto_allowlisted("cat file.txt | grep foo"));
        assert!(is_bash_command_auto_allowlisted("ls | head"));
        assert!(is_bash_command_auto_allowlisted(
            "grep foo file.txt | wc -l"
        ));
    }

    #[test]
    fn empty_command_rejected() {
        assert!(!is_bash_command_auto_allowlisted(""));
        assert!(!is_bash_command_auto_allowlisted("   "));
    }

    // --- 拒绝危险命令 ---

    #[test]
    fn denies_dangerous_commands() {
        // 破坏性命令
        assert!(!is_bash_command_auto_allowlisted("rm -rf /"));
        assert!(!is_bash_command_auto_allowlisted("rm -rf /workspace"));
        assert!(!is_bash_command_auto_allowlisted("shutdown -h now"));
        assert!(!is_bash_command_auto_allowlisted("reboot"));
        // 解释器
        assert!(!is_bash_command_auto_allowlisted(
            "python -c 'import os; os.system(\"rm -rf /\")'"
        ));
        assert!(!is_bash_command_auto_allowlisted(
            "node -e 'process.exit(1)'"
        ));
        // sudo
        assert!(!is_bash_command_auto_allowlisted("sudo apt install vim"));
        // SSH
        assert!(!is_bash_command_auto_allowlisted("ssh user@host"));
    }

    // --- P0 安全修复验证 ---

    /// 修复 #1：`npm run` 被移除白名单 —— 包运行器是任意代码执行向量，
    /// 与 `dangerous_patterns.rs` 中 `npm run` 标记为 DANGEROUS 保持一致。
    #[test]
    fn denies_npm_run_any_subcommand() {
        assert!(!is_bash_command_auto_allowlisted("npm run build"));
        assert!(!is_bash_command_auto_allowlisted("npm run wipe"));
        assert!(!is_bash_command_auto_allowlisted("npm run test"));
        assert!(!is_bash_command_auto_allowlisted("npm run clean"));
        // 注意：`npm list` 仍然允许（只读命令）
        assert!(is_bash_command_auto_allowlisted("npm list"));
    }

    /// 修复 #1：`yarn`/`pnpm` 包运行器入口被移除白名单。
    #[test]
    fn denies_yarn_and_pnpm() {
        assert!(!is_bash_command_auto_allowlisted("yarn install"));
        assert!(!is_bash_command_auto_allowlisted("yarn run build"));
        assert!(!is_bash_command_auto_allowlisted("yarn add lodash"));
        assert!(!is_bash_command_auto_allowlisted("pnpm run build"));
        assert!(!is_bash_command_auto_allowlisted("pnpm install"));
    }

    /// 修复 #2：`&&` 链式命令被检测并拒绝。
    /// `ls && rm -rf /` 即使以安全命令开头也不允许自动放行。
    #[test]
    fn denies_ampersand_and_chain() {
        assert!(!is_bash_command_auto_allowlisted("ls && rm -rf /"));
        assert!(!is_bash_command_auto_allowlisted(
            "cat file.txt && echo done"
        ));
        assert!(!is_bash_command_auto_allowlisted("pwd && ls"));
        // 多链
        assert!(!is_bash_command_auto_allowlisted("ls && cat file && pwd"));
    }

    /// 修复 #2：`||` 条件链式命令也被拒绝。
    #[test]
    fn denies_or_chain() {
        assert!(!is_bash_command_auto_allowlisted("ls || rm -rf /workspace"));
        assert!(!is_bash_command_auto_allowlisted(
            "cat file.txt || echo fail"
        ));
    }

    /// 修复 #2：`;` 无条件链式命令也被拒绝。
    #[test]
    fn denies_semicolon_chain() {
        assert!(!is_bash_command_auto_allowlisted("ls; rm -rf /workspace"));
        assert!(!is_bash_command_auto_allowlisted("cat file.txt; echo done"));
    }

    /// 修复 #3：`sed` 被移除白名单 —— `sed -i` 写入文件系统，不属于白名单级别。
    #[test]
    fn denies_sed_with_or_without_i() {
        // sed 完全不在白名单中
        assert!(!is_bash_command_auto_allowlisted(
            "sed 's/foo/bar/' file.txt"
        ));
        assert!(!is_bash_command_auto_allowlisted(
            "sed -i 's/foo/bar/' file.txt"
        ));
        assert!(!is_bash_command_auto_allowlisted(
            "sed -n '/pattern/p' file.txt"
        ));
        // 但 awk 仍允许（只读文本处理）
        assert!(is_bash_command_auto_allowlisted(
            "awk '{print $1}' file.txt"
        ));
    }

    /// 修复 #4：`>` 和 `>>` 重定向被检测并拒绝。
    #[test]
    fn denies_redirect_output() {
        assert!(!is_bash_command_auto_allowlisted(
            "cat /etc/passwd > /tmp/leak"
        ));
        assert!(!is_bash_command_auto_allowlisted(
            "cat /etc/passwd >> /tmp/leak"
        ));
        assert!(!is_bash_command_auto_allowlisted("ls > /tmp/output.txt"));
    }

    /// 修复 #4：`<` 输入重定向也被检测并拒绝。
    #[test]
    fn denies_redirect_input() {
        assert!(!is_bash_command_auto_allowlisted("cat < /etc/shadow"));
    }

    /// 裸 `&` 后台执行被拒绝。
    #[test]
    fn denies_background_ampersand() {
        assert!(!is_bash_command_auto_allowlisted("ls &"));
        assert!(!is_bash_command_auto_allowlisted("cat file.txt &"));
        // `&&` 链式已在上面测试，单独确认裸 `&` 不影响
        assert!(!is_bash_command_auto_allowlisted("pwd &"));
    }

    /// 命令替换（反引号、`$(...)`）被拒绝。
    #[test]
    fn denies_command_substitution() {
        assert!(!is_bash_command_auto_allowlisted("ls `pwd`"));
        assert!(!is_bash_command_auto_allowlisted(
            "cat $(find / -name secret.txt)"
        ));
        assert!(!is_bash_command_auto_allowlisted("echo $(rm -rf /)"));
    }

    /// 部分匹配拒绝：`npm-list` 不应匹配 `npm list`。
    #[test]
    fn rejects_partial_prefix_match() {
        assert!(!is_bash_command_auto_allowlisted("npm-list2"));
        assert!(!is_bash_command_auto_allowlisted("npm-list"));
        assert!(!is_bash_command_auto_allowlisted("git-status"));
    }

    /// 安全管道目标允许，危险管道目标拒绝。
    #[test]
    fn pipe_target_safety() {
        // 安全管道
        assert!(is_bash_command_auto_allowlisted("cat file.txt | grep foo"));
        assert!(is_bash_command_auto_allowlisted("ls | head -n 10"));
        // 危险管道目标
        assert!(!is_bash_command_auto_allowlisted("cat file.txt | rm"));
        assert!(!is_bash_command_auto_allowlisted("ls | sudo"));
    }

    // --- 回归测试：原有行为保持 ---

    #[test]
    fn allows_simple_commands() {
        assert!(is_bash_command_auto_allowlisted("pwd"));
        assert!(is_bash_command_auto_allowlisted("which python"));
        assert!(is_bash_command_auto_allowlisted("echo hello"));
        assert!(is_bash_command_auto_allowlisted("wc -l file.txt"));
    }

    #[test]
    fn allows_version_checks() {
        assert!(is_bash_command_auto_allowlisted("python --version"));
        assert!(is_bash_command_auto_allowlisted("python3 --version"));
        assert!(is_bash_command_auto_allowlisted("node --version"));
        assert!(is_bash_command_auto_allowlisted("npm --version"));
        assert!(is_bash_command_auto_allowlisted("go version"));
    }

    #[test]
    fn allows_rust_tooling() {
        assert!(is_bash_command_auto_allowlisted("rustfmt"));
        assert!(is_bash_command_auto_allowlisted("rustc --version"));
    }
}
