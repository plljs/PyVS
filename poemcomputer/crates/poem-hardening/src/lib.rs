//! 通过 #[ctor] 在 main 之前执行的进程加固。
//!
//! 提供纵深防御，对抗：
//! - ptrace attachment (Linux/macOS)
//! - 核心转储生成
//! - 环境变量注入（LD_PRELOAD、DYLD_INSERT_LIBRARIES）
//!
//! 链接到最终二进制文件时，本模块会在 main() 前自动执行。它应是最先加载的 crate 之一。
//!
//! # Example
//!
//! ```rust,ignore
//! // In your Cargo.toml:
//! [dependencies]
//! poem-hardening = { path = "../poem-hardening" }
//!
//! // The hardening runs automatically via #[ctor], no explicit call needed.
//! fn main() {
//!     // Hardening already applied
//! }
//! ```
//!
//! # Platform Support
//!
//! - **Linux**: `PR_SET_DUMPABLE`, `PR_SET_NO_NEW_PRIVS`, `RLIMIT_CORE`
//! - **macOS**: `PT_DENY_ATTACH`
//! - **Windows**: DEP policy (32-bit processes) and ASLR mitigation policy

use std::sync::OnceLock;

/// 加固状态追踪。
///
/// `OnceLock` 取代旧的 `static mut HARDENING_APPLIED`。
/// 只初始化一次，跨线程安全，且不使用 `unsafe`。
static HARDENING_APPLIED: OnceLock<bool> = OnceLock::new();

/// 通过 `#[ctor]` 属性在 `main()` 之前运行的加固钩子。
///
/// `ctor` 仅在 Unix（Linux/macOS）上构建；Windows 没有等效的主函数前构造机制，
/// 因此 Windows 上不提供钩子，而是在首次调用 `is_hardened()` 时延迟触发强化。
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[ctor::ctor]
fn _hardening_before_main() {
    let _ = is_hardened();
}

/// 检查是否已应用加固。
///
/// 首次调用会在 `OnceLock` 内执行完整强化流程，并为后续调用缓存布尔结果。
/// 幂等、线程安全且不会引发恐慌。
pub fn is_hardened() -> bool {
    *HARDENING_APPLIED.get_or_init(apply_hardening)
}

/// Whether a product process may continue startup.
///
/// Debug builds remain usable without process mitigations. Release builds must
/// have completed hardening successfully, regardless of whether the platform
/// applies it in a constructor or through an explicit call.
pub fn may_start_process() -> bool {
    let is_debug_build = cfg!(debug_assertions);
    let hardening_succeeded = !is_debug_build && is_hardened();
    startup_allowed(is_debug_build, hardening_succeeded)
}

fn startup_allowed(is_debug_build: bool, hardening_succeeded: bool) -> bool {
    is_debug_build || hardening_succeeded
}

/// 实际执行硬化的闭包主体。
///
/// 先做前置门控（debug 构建 / 环境变量禁用），再做平台硬化 + 环境变量
/// 清理。使用运行时 `cfg!()` 而不是 `#[cfg()]` 分支来避免调试版
/// + Windows 组合下编译器误报死代码。
fn apply_hardening() -> bool {
    let is_debug = cfg!(debug_assertions);
    let is_disabled = std::env::var("POEM_DISABLE_HARDENING").is_ok();

    if is_debug {
        eprintln!("[hardening] Debug build, skipping hardening");
        return false;
    }

    if is_disabled {
        eprintln!("[hardening] Disabled via environment variable");
        return false;
    }

    // ── 以下代码仅在 release 构建且未被禁用时执行 ──

    #[cfg(target_os = "linux")]
    harden_linux();

    #[cfg(target_os = "macos")]
    harden_macos();

    #[cfg(target_os = "windows")]
    let platform_hardening_succeeded = harden_windows();

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let platform_hardening_succeeded = true;

    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    let platform_hardening_succeeded = false;

    sanitize_environment();

    if !platform_hardening_succeeded {
        eprintln!("[hardening] Process hardening incomplete; continuing with reduced protection");
        return false;
    }

    eprintln!("[hardening] Process hardened successfully");
    true
}

#[cfg(target_os = "linux")]
fn harden_linux() {
    use libc::{
        c_int, prctl, rlimit, setrlimit, PR_SET_DUMPABLE, PR_SET_NO_NEW_PRIVS, RLIMIT_CORE,
    };

    // Disable ptrace attachment
    // PR_SET_DUMPABLE=0 prevents ptrace attach by non-root users
    // 这是防止调试和内存检查的关键安全措施
    let result: c_int = unsafe { prctl(PR_SET_DUMPABLE, 0, 0, 0, 0) };
    if result != 0 {
        log_hardening_failure("PR_SET_DUMPABLE", result);
        std::process::exit(5);
    }

    // 设置 NO_NEW_PRIVS 以防止 setuid 提权
    // 防止进程通过 execve 获得新权限
    let result: c_int = unsafe { prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };
    if result != 0 {
        log_hardening_failure("PR_SET_NO_NEW_PRIVS", result);
        std::process::exit(5);
    }

    // Disable core dumps (RLIMIT_CORE = 0)
    // 防止通过核心转储文件泄露敏感数据
    let rlim = rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    let result: c_int = unsafe { setrlimit(RLIMIT_CORE, &rlim) };
    if result != 0 {
        log_hardening_failure("RLIMIT_CORE", result);
        std::process::exit(7);
    }
}

#[cfg(target_os = "macos")]
fn harden_macos() {
    // PT_DENY_ATTACH = 31
    // libc 未公开此常量，在此处本地定义
    const PT_DENY_ATTACH: libc::c_int = 31;

    // Deny ptrace attachment
    // 注意：如果进程已被跟踪，此操作会失败
    let result: libc::c_int = unsafe { libc::ptrace(PT_DENY_ATTACH, 0, 0, 0) };
    if result != 0 {
        log_hardening_failure("PT_DENY_ATTACH", result);
        std::process::exit(6);
    }

    // Disable core dumps
    let rlim = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    let result: libc::c_int = unsafe { libc::setrlimit(libc::RLIMIT_CORE as libc::c_int, &rlim) };
    if result != 0 {
        log_hardening_failure("RLIMIT_CORE", result);
        std::process::exit(7);
    }
}

#[cfg(target_os = "windows")]
fn harden_windows() -> bool {
    // Windows 进程加固：DEP + ASLR
    //
    // PROCESS_MITIGATION_ASLR_POLICY 是一个 union，Fields 定义为 bitfields：
    // - bit 0: EnableBottomUpRandomization
    // - bit 1: EnableForceRelocateImages
    // - bit 2: EnableHighEntropy
    // - bit 3: DisallowStrippedImages
    //
    // 通过设置 Flags 字段来配置所有 bitfields。
    use windows::Win32::System::Threading::{ProcessASLRPolicy, SetProcessMitigationPolicy};
    #[cfg(target_pointer_width = "32")]
    use windows::Win32::System::Threading::{SetProcessDEPPolicy, PROCESS_DEP_FLAGS};

    let mut succeeded = true;
    // SetProcessDEPPolicy is supported only for 32-bit processes. DEP is
    // enabled by default for 64-bit Windows processes; calling that API there
    // returns ERROR_NOT_SUPPORTED and must not block startup.
    #[cfg(target_pointer_width = "32")]
    unsafe {
        match SetProcessDEPPolicy(PROCESS_DEP_FLAGS(0x00000001)) {
            Ok(()) => eprintln!("[hardening] DEP enabled"),
            Err(e) => {
                // DEP 可能已由系统默认启用
                let code = e.code().0;
                if code != 0 {
                    log_hardening_failure("SetProcessDEPPolicy", code);
                    succeeded = false;
                }
            }
        }
    }
    #[cfg(target_pointer_width = "64")]
    eprintln!("[hardening] DEP is enabled by the 64-bit Windows process policy");

    // 启用 ASLR (Address Space Layout Randomization)
    // 增强 DLL/EXE 加载地址随机化，降低 ROP 攻击成功率
    unsafe {
        // PROCESS_MITIGATION_ASLR_POLICY union 的 Flags 字段
        // bit 0: EnableBottomUpRandomization = 1
        // bit 1: EnableForceRelocateImages = 1
        // bit 2: EnableHighEntropy = 1
        // bit 3: DisallowStrippedImages = 1
        let aslr_flags: u32 = 0b1111; // bits 0-3 全部启用
        let size = std::mem::size_of::<u32>();

        match SetProcessMitigationPolicy(
            ProcessASLRPolicy,
            &aslr_flags as *const _ as *const _,
            size,
        ) {
            Ok(()) => {
                eprintln!(
                    "[hardening] ASLR enabled (bottom-up, force-relocate, high-entropy, disallow-stripped)"
                )
            }
            Err(e) => {
                log_hardening_failure("SetProcessMitigationPolicy(ASLR)", e.code().0);
                succeeded = false;
            }
        }
    }

    eprintln!("[hardening] Windows process mitigation attempt finished");
    succeeded
}

/// 已知危险环境变量白名单——动态加载器注入、内存破坏、沙盒逃逸。
///
/// 模块级常量，生产函数 `sanitize_environment()` 与测试共用同一来源，
/// 避免"测试检查的列表 ≠ 运行时清空的列表"的静默不一致。
const DANGEROUS_VARS: &[&str] = &[
    // Linux 动态链接器注入
    "LD_PRELOAD",
    "LD_LIBRARY_PATH",
    "LD_AUDIT",
    "LD_BIND_NOW",
    "LD_DEBUG",
    "LD_PROFILE",
    // macOS dynamic linker injection
    "DYLD_INSERT_LIBRARIES",
    "DYLD_FORCE_FLAT_NAMESPACE",
    "DYLD_PRINT_LIBRARIES",
    "DYLD_PRINT_LIBRARIES_POST_LAUNCH",
    "DYLD_PRINT_OPTS",
    "DYLD_PRINT_APIS",
    "DYLD_PRINT_APIS_APP",
    "DYLD_PRINT_BINDINGS",
    "DYLD_PRINT_INITIALIZERS",
    "DYLD_PRINT_REBASINGS",
    "DYLD_PRINT_DOFS",
    "DYLD_PRINT_RPATHS",
    "DYLD_SHARED_REGION",
    "DYLD_FRAMEWORK_PATH",
    "DYLD_FALLBACK_FRAMEWORK_PATH",
    "DYLD_LIBRARY_PATH",
    "DYLD_FALLBACK_LIBRARY_PATH",
    "DYLD_IMAGE_SUFFIX",
    "DYLD_ROOT_PATH",
    // Other injection vectors
    "__PFZ_STRICT_MODE",
    "MALLOC_CHECK_",
    "MALLOC_PERTURB_",
    "LD_PROFILE_OUTPUT",
];

/// 清理环境变量，移除危险的注入向量。
fn sanitize_environment() {
    let dangerous = std::env::vars_os()
        .map(|(name, _)| name)
        .filter(|name| is_dangerous_environment_name(name))
        .collect::<Vec<_>>();
    let removed_count = dangerous.len();
    for name in dangerous {
        eprintln!(
            "[hardening] Removing dangerous env var: {}",
            name.to_string_lossy()
        );
        std::env::remove_var(name);
    }

    if removed_count > 0 {
        eprintln!(
            "[hardening] Removed {} dangerous environment variables",
            removed_count
        );
    }
}

/// Match dynamic-loader injection variables by prefix, not only by a finite list.
/// New loader variables should be filtered automatically without requiring a code update.
fn is_dangerous_environment_name(name: &std::ffi::OsStr) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let bytes = name.as_bytes();
        if bytes.starts_with(b"LD_") || bytes.starts_with(b"DYLD_") {
            return true;
        }
        name.to_str()
            .is_some_and(|text| DANGEROUS_VARS.contains(&text))
    }
    #[cfg(not(unix))]
    {
        let text = name.to_string_lossy();
        text.starts_with("LD_")
            || text.starts_with("DYLD_")
            || DANGEROUS_VARS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(text.as_ref()))
    }
}

/// 记录加固失败日志。
///
/// 使用 eprintln! 而非 tracing，因为 #[ctor] 在任何日志基础设施初始化之前运行。
///
/// 在 Windows 构建上允许 dead_code —— 该函数仅被 `harden_linux()` 和
/// `harden_macos()` 引用，两者均受 `#[cfg(target_os = "linux|macos")]`
/// 门控，在 Windows 上不会编译。这是跨平台 cfg 的产物，而非未使用的逻辑。
#[allow(dead_code)]
fn log_hardening_failure(operation: &str, error_code: i32) {
    eprintln!(
        "[hardening] Warning: {} failed with code {} (may be expected in container)",
        operation, error_code
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    #[test]
    fn test_environment_sanitized() {
        env::set_var("LD_PRELOAD", "/tmp/malicious.so");
        env::set_var("DYLD_INSERT_LIBRARIES", "/tmp/malicious.dylib");

        sanitize_environment();

        assert!(
            env::var("LD_PRELOAD").is_err(),
            "LD_PRELOAD should be removed"
        );
        assert!(
            env::var("DYLD_INSERT_LIBRARIES").is_err(),
            "DYLD_INSERT_LIBRARIES should be removed"
        );
    }

    #[test]
    fn test_hardening_status() {
        // 在测试构建（调试模式）中跳过加固
        assert!(
            !is_hardened(),
            "Hardening should be skipped in debug builds"
        );
    }

    #[test]
    fn startup_gate_allows_debug_but_fails_closed_for_unhardened_release() {
        assert!(startup_allowed(true, false));
        assert!(startup_allowed(true, true));
        assert!(startup_allowed(false, true));
        assert!(!startup_allowed(false, false));
    }

    #[test]
    fn test_dangerous_vars_coverage() {
        let test_cases = vec!["LD_PRELOAD", "DYLD_INSERT_LIBRARIES", "LD_LIBRARY_PATH"];

        for var in test_cases {
            assert!(
                DANGEROUS_VARS.contains(&var),
                "Missing dangerous var: {}",
                var
            );
        }
    }

    #[test]
    fn loader_injection_variables_are_filtered_by_prefix() {
        use std::ffi::OsStr;

        for name in ["LD_FUTURE_LOADER_OPTION", "DYLD_FUTURE_INSERTION_OPTION"] {
            assert!(
                is_dangerous_environment_name(OsStr::new(name)),
                "unknown loader variable {name} must be filtered by prefix"
            );
        }
        for name in ["PATH", "LD", "DYLD"] {
            assert!(
                !is_dangerous_environment_name(OsStr::new(name)),
                "{name} does not use a loader-variable prefix"
            );
        }
    }
}
