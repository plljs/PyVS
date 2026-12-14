//! PoemAI Shell执行工具模块。
//!
//! 提供Shell命令执行和脚本运行功能。
//!
//! 文件名称：shell.rs
//! 作者：JensenLi
//! 时间：2026/6

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Shell 类型。
///
/// 该枚举覆盖旧 BashTool 和 PowerShellTool 的核心入口。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellKind {
    /// Bash 或 sh。
    Bash,
    /// Windows PowerShell。
    PowerShell,
    /// Windows CMD。
    Cmd,
    /// 当前平台默认 shell。
    System,
}

impl ShellKind {
    /// 返回进程程序和参数前缀。
    ///
    /// 返回值用于 `std::process::Command`。Windows 上会先做一次无副作用的
    /// 启动探测，以避免把失效的应用商店 shim 当成可执行文件。
    /// Windows 会按 PowerShell、`pwsh`、CMD、Git Bash 的顺序选择一个可启动的
    /// shell；Unix-like 平台使用 `sh`。这个无错误兼容方法保留给旧调用方，
    /// 新的执行路径应优先使用 [`Self::try_program_and_args`]，以便在所有候选
    /// shell 都不可用时返回明确错误，而不是把失效的 shim 交给 `Command`。
    pub fn program_and_args(self) -> (PathBuf, Vec<&'static str>) {
        self.try_program_and_args().unwrap_or_else(|| {
            // 保持旧 API 的返回类型不变。真正的执行入口会调用
            // `try_program_and_args` 并在这里失败时返回可诊断的错误。
            if cfg!(windows) {
                (PathBuf::from("powershell.exe"), windows_powershell_args())
            } else {
                (PathBuf::from("sh"), vec!["-lc"])
            }
        })
    }

    /// 解析一个当前确实可以启动的 shell。
    ///
    /// Windows 的历史 `Bash` 请求也走同一条兼容优先级：
    /// `powershell.exe` → `pwsh.exe`/`pwsh` → `cmd.exe` → Git Bash。
    /// Git Bash 只接受真实安装目录中的可启动文件，WindowsApps、System32
    /// 中的 WSL/商店别名不会被当作 Git Bash。所有候选均不可用时返回 `None`。
    pub fn try_program_and_args(self) -> Option<(PathBuf, Vec<&'static str>)> {
        if cfg!(windows) {
            return resolve_windows_shell(self);
        }

        match self {
            ShellKind::System | ShellKind::Bash => Some((PathBuf::from("sh"), vec!["-lc"])),
            ShellKind::PowerShell => Some((PathBuf::from("pwsh"), windows_powershell_args())),
            ShellKind::Cmd => Some((PathBuf::from("sh"), vec!["-lc"])),
        }
    }

    /// Resolve an explicitly selected shell without crossing language families.
    pub fn try_explicit_program_and_args(self) -> Option<(PathBuf, Vec<&'static str>)> {
        #[cfg(windows)]
        {
            return match self {
                Self::Bash => resolve_windows_candidate(WindowsShellCandidate::GitBash),
                Self::PowerShell => resolve_windows_candidate(WindowsShellCandidate::PowerShell)
                    .or_else(|| resolve_windows_candidate(WindowsShellCandidate::Pwsh)),
                Self::Cmd => resolve_windows_candidate(WindowsShellCandidate::Cmd),
                Self::System => self.try_program_and_args(),
            };
        }
        #[cfg(not(windows))]
        self.try_program_and_args()
    }

    /// 根据命令内容解析 shell。
    ///
    /// Windows 上历史 Bash 工具默认仍遵循 PowerShell → pwsh → CMD → Git Bash
    /// 的优先级。若命令明确使用 Bash 专用语法（例如 `cat < /dev/null`、
    /// `printf` 或 `2>/dev/null`），并且真实 Git Bash 可启动，则保留 Bash
    /// 语义；没有 Git Bash 时继续按默认优先级回退。
    pub fn try_program_and_args_for_command(
        self,
        command: &str,
    ) -> Option<(PathBuf, Vec<&'static str>)> {
        if let Some(result) = bash_specific_windows_shell(command, self) {
            return Some(result);
        }
        self.try_program_and_args()
    }

    /// Resolve an interpreter that starts inside the enforcing sandbox. Only
    /// harmless startup probes are tried; user scripts are never retried.
    /// Explicit PowerShell requests stay within the PowerShell family.
    pub fn try_sandbox_program_and_args(
        self,
        command: &str,
    ) -> Option<(PathBuf, Vec<&'static str>)> {
        self.sandbox_program_and_args(command, true)
    }

    pub(crate) fn sandbox_program_and_args(
        self,
        command: &str,
        probe_runtime: bool,
    ) -> Option<(PathBuf, Vec<&'static str>)> {
        #[cfg(windows)]
        {
            if self == Self::Bash && looks_like_bash_command(command) {
                if let Some(program) = git_bash_candidates().into_iter().find(|path| {
                    path.is_absolute() && path.is_file() && !is_windows_bash_alias(path)
                }) {
                    let args = vec!["-lc"];
                    return (!probe_runtime
                        || crate::windows_runtime_probe::interpreter_available(&program, &args))
                    .then_some((program, args));
                }
            }
            return select_sandbox_windows_shell(self, |program, args| {
                !probe_runtime || crate::windows_runtime_probe::interpreter_available(program, args)
            });
        }
        #[cfg(not(windows))]
        {
            let _ = probe_runtime;
            self.try_program_and_args_for_command(command)
        }
    }

    /// 返回 shell 解析失败时可展示给用户的诊断原因。
    pub fn unavailable_reason(self) -> String {
        if cfg!(windows) {
            format!(
                "no usable Windows shell found for {} (tried powershell.exe, pwsh.exe/pwsh, cmd.exe, Git Bash)",
                self.name()
            )
        } else {
            format!("no usable shell found for {}", self.name())
        }
    }

    /// 返回当前平台的默认 shell。
    ///
    /// Windows 未配置时按可用性优先选择 PowerShell、`pwsh`、CMD、Git Bash；
    /// Unix-like 平台使用 Bash。
    pub fn default_shell() -> Self {
        platform_default_shell()
    }

    /// 根据设置解析默认 shell。
    ///
    /// `configured_shell` 是配置层传入的 `defaultShell`。显式值保持兼容，
    /// 缺省值按当前操作系统选择安全且可用的系统 shell。
    pub fn resolve_default(configured_shell: Option<&str>) -> Self {
        default_shell_for_setting(configured_shell)
    }

    /// shell 名称。
    pub fn name(self) -> &'static str {
        match self {
            ShellKind::Bash => "bash",
            ShellKind::PowerShell => "powershell",
            ShellKind::Cmd => "cmd",
            ShellKind::System => "system",
        }
    }

    /// 是否是 Windows shell。
    pub fn is_windows(self) -> bool {
        matches!(self, ShellKind::PowerShell | ShellKind::Cmd)
    }

    /// 检测当前平台可用的 shell 列表。
    pub fn detect_available() -> Vec<ShellKind> {
        if cfg!(windows) {
            return windows_available_shells();
        }
        vec![ShellKind::Bash]
    }
}

#[cfg(windows)]
fn select_sandbox_windows_shell(
    requested: ShellKind,
    available: impl FnMut(&Path, &[&str]) -> bool,
) -> Option<(PathBuf, Vec<&'static str>)> {
    select_sandbox_windows_shell_with_candidates(
        requested,
        resolve_sandbox_windows_candidates,
        available,
    )
}

#[cfg(windows)]
fn select_sandbox_windows_shell_with_candidates(
    requested: ShellKind,
    candidates: impl FnMut(WindowsShellCandidate) -> Vec<(PathBuf, Vec<&'static str>)>,
    mut available: impl FnMut(&Path, &[&str]) -> bool,
) -> Option<(PathBuf, Vec<&'static str>)> {
    windows_priority(requested)
        .into_iter()
        .filter(|candidate| match requested {
            ShellKind::PowerShell => matches!(
                candidate,
                WindowsShellCandidate::PowerShell | WindowsShellCandidate::Pwsh
            ),
            ShellKind::Cmd => matches!(candidate, WindowsShellCandidate::Cmd),
            _ => true,
        })
        .flat_map(candidates)
        .find(|(program, args)| available(program, args))
}

fn platform_default_shell() -> ShellKind {
    if cfg!(windows) {
        windows_available_shells()
            .into_iter()
            .next()
            .unwrap_or(ShellKind::PowerShell)
    } else {
        ShellKind::Bash
    }
}

fn default_shell_for_setting(configured_shell: Option<&str>) -> ShellKind {
    match configured_shell
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("powershell") | Some("pwsh") => ShellKind::PowerShell,
        Some("cmd") => ShellKind::Cmd,
        Some("bash") => ShellKind::Bash,
        None => platform_default_shell(),
        // 未知配置值保持旧的 Bash 兼容语义；在 Windows 上执行时仍会走
        // PowerShell → pwsh → CMD → Git Bash 的实际可用性优先级。
        Some(_) => ShellKind::Bash,
    }
}

#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowsShellCandidate {
    PowerShell,
    Pwsh,
    Cmd,
    GitBash,
}

#[cfg(windows)]
fn windows_priority(requested: ShellKind) -> [WindowsShellCandidate; 4] {
    // An explicit CMD request keeps CMD as its first choice. The historical
    // Bash/System/PowerShell paths use the documented native-first order.
    if requested == ShellKind::Cmd {
        [
            WindowsShellCandidate::Cmd,
            WindowsShellCandidate::PowerShell,
            WindowsShellCandidate::Pwsh,
            WindowsShellCandidate::GitBash,
        ]
    } else {
        [
            WindowsShellCandidate::PowerShell,
            WindowsShellCandidate::Pwsh,
            WindowsShellCandidate::Cmd,
            WindowsShellCandidate::GitBash,
        ]
    }
}

#[cfg(windows)]
fn resolve_windows_shell(requested: ShellKind) -> Option<(PathBuf, Vec<&'static str>)> {
    windows_priority(requested)
        .into_iter()
        .find_map(resolve_windows_candidate)
}

#[cfg(not(windows))]
fn resolve_windows_shell(_requested: ShellKind) -> Option<(PathBuf, Vec<&'static str>)> {
    None
}

#[cfg(windows)]
fn resolve_windows_candidate(
    candidate: WindowsShellCandidate,
) -> Option<(PathBuf, Vec<&'static str>)> {
    match candidate {
        WindowsShellCandidate::PowerShell => {
            let program = PathBuf::from("powershell.exe");
            executable_works(&program, WindowsProbe::PowerShell)
                .then_some((program, windows_powershell_args()))
        }
        WindowsShellCandidate::Pwsh => ["pwsh.exe", "pwsh"].into_iter().find_map(|name| {
            let program = PathBuf::from(name);
            executable_works(&program, WindowsProbe::PowerShell)
                .then_some((program, windows_powershell_args()))
        }),
        WindowsShellCandidate::Cmd => {
            let mut programs = vec![PathBuf::from("cmd.exe")];
            if let Some(comspec) = std::env::var_os("ComSpec") {
                let comspec = PathBuf::from(comspec);
                if !programs.contains(&comspec) {
                    programs.push(comspec);
                }
            }
            programs.into_iter().find_map(|program| {
                executable_works(&program, WindowsProbe::Cmd).then_some((program, vec!["/C"]))
            })
        }
        WindowsShellCandidate::GitBash => {
            find_git_bash_path().map(|program| (program, vec!["-lc"]))
        }
    }
}

#[cfg(windows)]
fn resolve_sandbox_windows_candidates(
    candidate: WindowsShellCandidate,
) -> Vec<(PathBuf, Vec<&'static str>)> {
    let system32 = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|path| path.join("System32"));
    let from_path = |name: &str| {
        std::env::var_os("PATH")
            .into_iter()
            .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
            .filter(|path| path.is_absolute())
            .map(|path| path.join(name))
            .collect::<Vec<_>>()
    };
    let (mut programs, args) = match candidate {
        WindowsShellCandidate::PowerShell => {
            let mut programs: Vec<_> = system32
                .map(|root| root.join("WindowsPowerShell/v1.0/powershell.exe"))
                .into_iter()
                .collect();
            programs.extend(from_path("powershell.exe"));
            (programs, windows_powershell_args())
        }
        WindowsShellCandidate::Pwsh => (from_path("pwsh.exe"), windows_powershell_args()),
        WindowsShellCandidate::Cmd => {
            let mut programs: Vec<_> = system32
                .map(|root| root.join("cmd.exe"))
                .into_iter()
                .collect();
            programs.extend(
                std::env::var_os("ComSpec")
                    .map(PathBuf::from)
                    .filter(|path| path.is_absolute()),
            );
            programs.extend(from_path("cmd.exe"));
            (programs, vec!["/D", "/C"])
        }
        WindowsShellCandidate::GitBash => (
            git_bash_candidates()
                .into_iter()
                .filter(|path| !is_windows_bash_alias(path))
                .collect(),
            vec!["-lc"],
        ),
    };
    programs.retain(|path| path.is_absolute() && path.is_file());
    let mut unique = Vec::new();
    for program in programs {
        if !unique
            .iter()
            .any(|(previous, _): &(PathBuf, Vec<&'static str>)| {
                previous
                    .as_os_str()
                    .eq_ignore_ascii_case(program.as_os_str())
            })
        {
            unique.push((program, args.clone()));
        }
    }
    unique
}

#[cfg(windows)]
fn windows_available_shells() -> Vec<ShellKind> {
    let mut available = Vec::new();
    if resolve_windows_candidate(WindowsShellCandidate::PowerShell).is_some()
        || resolve_windows_candidate(WindowsShellCandidate::Pwsh).is_some()
    {
        available.push(ShellKind::PowerShell);
    }
    if resolve_windows_candidate(WindowsShellCandidate::Cmd).is_some() {
        available.push(ShellKind::Cmd);
    }
    if resolve_windows_candidate(WindowsShellCandidate::GitBash).is_some() {
        available.push(ShellKind::Bash);
    }
    available
}

#[cfg(not(windows))]
fn windows_available_shells() -> Vec<ShellKind> {
    Vec::new()
}

#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowsProbe {
    PowerShell,
    Cmd,
    GitBash,
}

#[cfg(windows)]
fn executable_works(program: &Path, probe: WindowsProbe) -> bool {
    let mut command = std::process::Command::new(program);
    match probe {
        WindowsProbe::PowerShell => {
            command.args(["-NoProfile", "-NonInteractive", "-Command", "exit 0"]);
        }
        WindowsProbe::Cmd => {
            command.args(["/D", "/Q", "/C", "exit 0"]);
        }
        WindowsProbe::GitBash => {
            command.args(["-lc", "exit 0"]);
        }
    }
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(windows)]
fn find_git_bash_path() -> Option<PathBuf> {
    git_bash_candidates().into_iter().find(|candidate| {
        candidate.is_file()
            && !is_windows_bash_alias(candidate)
            && executable_works(candidate, WindowsProbe::GitBash)
    })
}

#[cfg(windows)]
fn git_bash_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let mut add_candidate = |candidate: PathBuf| {
        if !candidates.contains(&candidate) {
            candidates.push(candidate);
        }
    };

    for variable in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(root) = std::env::var_os(variable).map(PathBuf::from) {
            add_candidate(root.join("Git\\bin\\bash.exe"));
            add_candidate(root.join("Git\\usr\\bin\\bash.exe"));
        }
    }
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        add_candidate(local_app_data.join("Programs\\Git\\bin\\bash.exe"));
        add_candidate(local_app_data.join("Programs\\Git\\usr\\bin\\bash.exe"));
    }
    if let Some(user_profile) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        add_candidate(user_profile.join("scoop\\apps\\git\\current\\usr\\bin\\bash.exe"));
        add_candidate(user_profile.join("scoop\\apps\\git\\current\\bin\\bash.exe"));
    }
    if let Some(path) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&path) {
            add_candidate(directory.join("bash.exe"));
            // Git's installer commonly exposes only <install>/cmd on PATH,
            // including when the user chose a nonstandard drive or directory.
            if directory.join("git.exe").is_file()
                && let Some(root) = directory.parent()
            {
                add_candidate(root.join("bin\\bash.exe"));
                add_candidate(root.join("usr\\bin\\bash.exe"));
            }
        }
    }

    candidates
}

#[cfg(windows)]
fn is_windows_bash_alias(path: &Path) -> bool {
    let normalized = path
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    normalized.contains("\\windows\\system32\\")
        || normalized.contains("\\windowsapps\\")
        || normalized.contains("\\microsoft\\windowsapps\\")
}

fn windows_powershell_args() -> Vec<&'static str> {
    vec!["-NoProfile", "-NonInteractive", "-Command"]
}

#[cfg(windows)]
fn bash_specific_windows_shell(
    command: &str,
    requested: ShellKind,
) -> Option<(PathBuf, Vec<&'static str>)> {
    if requested != ShellKind::Bash || !looks_like_bash_command(command) {
        return None;
    }
    find_git_bash_path().map(|program| (program, vec!["-lc"]))
}

#[cfg(not(windows))]
fn bash_specific_windows_shell(
    _command: &str,
    _requested: ShellKind,
) -> Option<(PathBuf, Vec<&'static str>)> {
    None
}

#[cfg(windows)]
fn looks_like_bash_command(command: &str) -> bool {
    let lower = command.trim().to_ascii_lowercase();
    let first = lower.split_whitespace().next().unwrap_or_default();
    matches!(
        first,
        "awk"
            | "cat"
            | "chmod"
            | "cp"
            | "cut"
            | "find"
            | "grep"
            | "head"
            | "mv"
            | "printf"
            | "rm"
            | "sed"
            | "sort"
            | "tail"
            | "touch"
            | "tr"
            | "uniq"
            | "wc"
            | "which"
            | "xargs"
    ) || lower.contains("/dev/null")
        || lower.contains("2>/")
        || lower.contains("1>/")
        || lower.contains("<&")
        || lower.contains("<(")
        || lower.contains(" > ") && lower.contains("/tmp/")
}

/// 平台环境信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformInfo {
    /// 操作系统。
    pub os: String,
    /// 架构。
    pub arch: String,
    /// 默认 shell。
    pub default_shell: ShellKind,
    /// 可用 shell 列表。
    pub available_shells: Vec<ShellKind>,
    /// 是否在容器中运行。
    pub in_container: bool,
    /// 是否在 CI 环境中。
    pub in_ci: bool,
}

impl PlatformInfo {
    /// 检测当前平台信息。
    ///
    /// 该函数是 shell crate 内唯一从进程环境和系统文件采集平台探测数据的入口。
    /// 采集后的判断交给 `detect_from_probe`，便于测试和上层配置层替换真实环境。
    pub fn detect() -> Self {
        Self::detect_from_probe(PlatformProbe::current())
    }

    /// 根据平台探测快照构造平台信息。
    ///
    /// `probe` 是已经采集好的平台和环境快照；返回值不再读取进程环境。
    /// 该函数用于测试和未来由 `poem-config` 注入结构化环境。
    pub fn detect_from_probe(probe: PlatformProbe) -> Self {
        let default_shell = ShellKind::default_shell();
        let available_shells = ShellKind::detect_available();
        let in_container = detect_container_from_probe(&probe);
        let in_ci = detect_ci_from_env(&probe.env);
        let os = probe.os;
        let arch = probe.arch;

        Self {
            os,
            arch,
            default_shell,
            available_shells,
            in_container,
            in_ci,
        }
    }
}

/// 平台探测快照。
///
/// 该结构集中保存从进程环境和系统文件读取到的数据，避免判断函数散落读取环境变量。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformProbe {
    /// 操作系统名称。
    pub os: String,
    /// CPU 架构名称。
    pub arch: String,
    /// 环境变量快照。
    pub env: BTreeMap<String, String>,
    /// 是否存在容器标记文件。
    pub has_container_marker: bool,
    /// `/proc/1/cgroup` 文本；非 Linux 或不可读时为 `None`。
    pub cgroup_text: Option<String>,
}

impl PlatformProbe {
    /// 采集当前进程的平台探测快照。
    ///
    /// 返回值包含 OS、架构、环境变量和容器标记文件状态。
    /// 该函数只采集数据，不做 shell 选择或 CI/container 语义判断。
    pub fn current() -> Self {
        Self {
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            env: std::env::vars().collect(),
            has_container_marker: Path::new("/.dockerenv").exists(),
            cgroup_text: std::fs::read_to_string("/proc/1/cgroup").ok(),
        }
    }
}

/// 根据探测快照判断是否在容器中运行。
///
/// `probe` 是平台快照；返回值对齐旧实现的 docker/kubepods 检测。
fn detect_container_from_probe(probe: &PlatformProbe) -> bool {
    probe.has_container_marker
        || probe
            .cgroup_text
            .as_deref()
            .map(|text| text.contains("docker") || text.contains("kubepods"))
            .unwrap_or(false)
}

/// 根据环境变量快照判断是否在 CI 环境中。
///
/// `env` 是进程环境快照；返回值只检查旧实现和常见 CI 标记。
fn detect_ci_from_env(env: &BTreeMap<String, String>) -> bool {
    ["CI", "GITHUB_ACTIONS", "GITLAB_CI", "JENKINS_URL", "TRAVIS"]
        .iter()
        .any(|key| env.contains_key(*key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn sandbox_runtime_fallback_skips_broken_clr_but_keeps_explicit_language() {
        let mut attempted = Vec::new();
        let (program, args) = select_sandbox_windows_shell(ShellKind::System, |program, _| {
            attempted.push(program.to_path_buf());
            program
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("cmd.exe"))
        })
        .expect("CMD should remain available when managed interpreters fail");
        assert!(program.ends_with("cmd.exe"));
        assert_eq!(args, ["/D", "/C"]);
        assert!(
            attempted
                .iter()
                .any(|program| program.ends_with("powershell.exe"))
        );
        assert!(
            select_sandbox_windows_shell(ShellKind::PowerShell, |program, _| {
                assert!(!program.ends_with("cmd.exe"));
                false
            })
            .is_none()
        );
        assert!(select_sandbox_windows_shell(ShellKind::System, |_, _| false).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn sandbox_probes_later_powershell_candidates_after_first_runtime_failure() {
        let first = PathBuf::from(r"C:\runtime\pwsh.exe");
        let later = PathBuf::from(r"C:\installed\pwsh.exe");
        let mut attempted = Vec::new();
        let (program, _) = select_sandbox_windows_shell_with_candidates(
            ShellKind::PowerShell,
            |candidate| match candidate {
                WindowsShellCandidate::Pwsh => vec![
                    (first.clone(), windows_powershell_args()),
                    (later.clone(), windows_powershell_args()),
                ],
                WindowsShellCandidate::Cmd => panic!("explicit PowerShell cannot select CMD"),
                _ => Vec::new(),
            },
            |program, _| {
                attempted.push(program.to_path_buf());
                program == later
            },
        )
        .unwrap();
        assert_eq!(program, later);
        assert_eq!(attempted, [first, later]);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires an installed PowerShell runtime compatible with AppContainer"]
    fn installed_powershell_starts_in_sandbox() {
        let mut usable = Vec::new();
        for candidate in [
            WindowsShellCandidate::PowerShell,
            WindowsShellCandidate::Pwsh,
        ] {
            for (program, args) in resolve_sandbox_windows_candidates(candidate) {
                let mut args: Vec<String> = args.into_iter().map(str::to_string).collect();
                let index = args.iter().position(|arg| arg == "-Command").unwrap();
                args.insert(index, "-Mta".into());
                args.push("exit 0".into());
                let result = poem_sandbox::windows_backend::WindowsJobObjectBackend::new()
                    .probe_command_runtime(&program.to_string_lossy(), &args);
                eprintln!("sandbox runtime {}: {:?}", program.display(), result);
                if result.is_ok() {
                    usable.push(program);
                }
            }
        }
        assert!(
            !usable.is_empty(),
            "No installed PowerShell passed the real sandbox startup probe"
        );
    }

    #[test]
    fn shell_kind_name() {
        assert_eq!(ShellKind::Bash.name(), "bash");
        assert_eq!(ShellKind::PowerShell.name(), "powershell");
        assert_eq!(ShellKind::Cmd.name(), "cmd");
    }

    #[test]
    fn shell_kind_system_is_valid() {
        let (program, args) = ShellKind::System.program_and_args();
        assert!(!program.as_os_str().is_empty());
        assert!(!args.is_empty());
    }

    #[test]
    fn default_shell_matches_platform_default() {
        let expected = if cfg!(windows) {
            ShellKind::PowerShell
        } else {
            ShellKind::Bash
        };
        assert_eq!(ShellKind::default_shell(), expected);
        assert_eq!(ShellKind::resolve_default(None), expected);
        assert_eq!(ShellKind::resolve_default(Some("bash")), ShellKind::Bash);
        assert_eq!(
            ShellKind::resolve_default(Some("powershell")),
            ShellKind::PowerShell
        );
        assert_eq!(
            ShellKind::resolve_default(Some("pwsh")),
            ShellKind::PowerShell
        );
        assert_eq!(ShellKind::resolve_default(Some("cmd")), ShellKind::Cmd);
        assert_eq!(ShellKind::resolve_default(Some("unknown")), ShellKind::Bash);
    }

    #[test]
    fn windows_legacy_bash_request_uses_native_shell() {
        if !cfg!(windows) {
            return;
        }
        let (program, args) = ShellKind::Bash
            .try_program_and_args()
            .expect("at least one Windows shell should be available in the test environment");
        assert!(!args.is_empty());
        let name = program.to_string_lossy().to_ascii_lowercase();
        assert!(
            name.ends_with("powershell.exe")
                || name.ends_with("pwsh.exe")
                || name.ends_with("cmd.exe")
                || name.ends_with("bash.exe")
        );
    }

    #[test]
    fn platform_detect() {
        let info = PlatformInfo::detect();
        assert!(!info.os.is_empty());
        assert!(!info.arch.is_empty());
        assert!(!info.available_shells.is_empty());
    }

    #[test]
    fn platform_detect_from_probe_uses_snapshot_not_process_env() {
        let mut env = BTreeMap::new();
        env.insert("GITHUB_ACTIONS".to_string(), "true".to_string());
        let info = PlatformInfo::detect_from_probe(PlatformProbe {
            os: "test-os".to_string(),
            arch: "test-arch".to_string(),
            env,
            has_container_marker: false,
            cgroup_text: Some("0::/kubepods.slice".to_string()),
        });
        assert_eq!(info.os, "test-os");
        assert_eq!(info.arch, "test-arch");
        assert!(info.in_ci);
        assert!(info.in_container);
    }

    #[test]
    fn windows_shell_detection() {
        if cfg!(windows) {
            let available = ShellKind::detect_available();
            assert!(available.contains(&ShellKind::PowerShell));
            assert!(available.contains(&ShellKind::Cmd));
        }
    }
}
