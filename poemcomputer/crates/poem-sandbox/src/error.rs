//! 沙箱系统的错误类型。
//!
//! 每个错误都有唯一的错误代码以便识别。
//! 错误代码格式：[0xP000XXXX]

use thiserror::Error;

/// 带唯一错误代码的沙箱错误。
///
/// 代码占用 poem-sandbox 范围 0xP0000001–0xP0000018。每个变体在
/// `#[error(...)]` 显示字符串中内联携带代码，`error_code()` 返回相同的
/// 稳定字符串供机器检索——与每个兄弟 crate 的错误类型使用的约定一致。
#[derive(Debug, Error)]
pub enum SandboxError {
    /// [0xP0000001] 沙箱后端不可用
    #[error("[0xP0000001] 沙箱后端不可用: {0}")]
    BackendNotAvailable(String),

    /// [0xP0000002] 沙箱策略错误
    #[error("[0xP0000002] 沙箱策略错误: {0}")]
    PolicyError(String),

    /// [0xP0000003] 沙箱执行失败
    #[error("[0xP0000003] 沙箱执行失败: {0}")]
    ExecutionFailed(String),

    /// [0xP0000004] 沙箱超时
    #[error("[0xP0000004] 沙箱超时")]
    Timeout,

    /// [0xP0000018] 沙箱超时，保留部分输出
    #[error("[0xP0000018] 沙箱超时；已捕获部分输出")]
    TimeoutWithOutput {
        /// 超时前捕获的部分 stdout。
        stdout: String,
        /// 超时前捕获的部分 stderr。
        stderr: String,
    },

    /// [0xP0000005] 沙箱内存不足 (OOM)
    #[error("[0xP0000005] 沙箱内存不足 (OOM)")]
    OutOfMemory,

    /// [0xP0000017] 沙箱执行已取消
    #[error("[0xP0000017] 沙箱执行已取消")]
    Cancelled,

    /// [0xP0000006] 权限被拒绝
    #[error("[0xP0000006] 权限被拒绝: {0}")]
    PermissionDenied(String),

    /// [0xP0000007] 无效配置
    #[error("[0xP0000007] 无效配置: {0}")]
    InvalidConfig(String),

    /// [0xP0000008] 网络访问被拒绝
    #[error("[0xP0000008] 网络访问被拒绝: {0}")]
    NetworkDenied(String),

    /// [0xP0000009] 文件系统访问被拒绝
    #[error("[0xP0000009] 文件系统访问被拒绝: {0}")]
    FsDenied(String),

    /// [0xP0000010] 域名被阻止
    #[error("[0xP0000010] 域名被阻止: {0}")]
    DomainBlocked(String),

    /// [0xP0000011] Landlock 限制失败
    #[error("[0xP0000011] Landlock 限制失败: {0}")]
    LandlockFailed(String),

    /// [0xP0000012] Job 对象创建失败
    #[error("[0xP0000012] Job 对象创建失败: {0}")]
    JobObjectFailed(String),

    /// [0xP0000013] 进程创建失败
    #[error("[0xP0000013] 进程创建失败: {0}")]
    ProcessCreationFailed(String),

    /// [0xP0000014] 进程分配失败
    #[error("[0xP0000014] 进程分配到 job 对象失败: {0}")]
    ProcessAssignmentFailed(String),

    /// [0xP0000015] 资源限制超出
    #[error("[0xP0000015] 资源限制超出: {0}")]
    ResourceExceeded(String),

    /// [0xP0000016] 路径逃逸尝试
    #[error("[0xP0000016] 路径逃逸尝试: {0}")]
    PathEscape(String),
}

impl SandboxError {
    /// 返回稳定错误代码；调用方应依赖此值，
    /// 而非解析显示文本。与每个兄弟 crate 的错误类型
    /// 暴露的 `error_code()` 访问器一致。
    pub fn error_code(&self) -> &'static str {
        match self {
            SandboxError::BackendNotAvailable(_) => "0xP0000001",
            SandboxError::PolicyError(_) => "0xP0000002",
            SandboxError::ExecutionFailed(_) => "0xP0000003",
            SandboxError::Timeout => "0xP0000004",
            SandboxError::TimeoutWithOutput { .. } => "0xP0000018",
            SandboxError::OutOfMemory => "0xP0000005",
            SandboxError::PermissionDenied(_) => "0xP0000006",
            SandboxError::InvalidConfig(_) => "0xP0000007",
            SandboxError::NetworkDenied(_) => "0xP0000008",
            SandboxError::FsDenied(_) => "0xP0000009",
            SandboxError::DomainBlocked(_) => "0xP0000010",
            SandboxError::LandlockFailed(_) => "0xP0000011",
            SandboxError::JobObjectFailed(_) => "0xP0000012",
            SandboxError::ProcessCreationFailed(_) => "0xP0000013",
            SandboxError::ProcessAssignmentFailed(_) => "0xP0000014",
            SandboxError::ResourceExceeded(_) => "0xP0000015",
            SandboxError::PathEscape(_) => "0xP0000016",
            SandboxError::Cancelled => "0xP0000017",
        }
    }
}

#[cfg(test)]
mod error_code_tests {
    use super::*;

    #[test]
    fn error_codes_are_stable_unique_and_match_display() {
        let cases = [
            (SandboxError::BackendNotAvailable("x".into()), "0xP0000001"),
            (SandboxError::PolicyError("x".into()), "0xP0000002"),
            (SandboxError::ExecutionFailed("x".into()), "0xP0000003"),
            (SandboxError::Timeout, "0xP0000004"),
            (
                SandboxError::TimeoutWithOutput {
                    stdout: "x".into(),
                    stderr: "y".into(),
                },
                "0xP0000018",
            ),
            (SandboxError::OutOfMemory, "0xP0000005"),
            (SandboxError::PermissionDenied("x".into()), "0xP0000006"),
            (SandboxError::InvalidConfig("x".into()), "0xP0000007"),
            (SandboxError::NetworkDenied("x".into()), "0xP0000008"),
            (SandboxError::FsDenied("x".into()), "0xP0000009"),
            (SandboxError::DomainBlocked("x".into()), "0xP0000010"),
            (SandboxError::LandlockFailed("x".into()), "0xP0000011"),
            (SandboxError::JobObjectFailed("x".into()), "0xP0000012"),
            (
                SandboxError::ProcessCreationFailed("x".into()),
                "0xP0000013",
            ),
            (
                SandboxError::ProcessAssignmentFailed("x".into()),
                "0xP0000014",
            ),
            (SandboxError::ResourceExceeded("x".into()), "0xP0000015"),
            (SandboxError::PathEscape("x".into()), "0xP0000016"),
            (SandboxError::Cancelled, "0xP0000017"),
        ];
        let mut seen = std::collections::HashSet::new();
        for (err, expected) in cases {
            assert_eq!(err.error_code(), expected);
            assert!(
                err.to_string().contains(expected),
                "display for {expected} must embed its code: {err}"
            );
            assert!(seen.insert(expected), "duplicate error code: {expected}");
        }
    }
}

pub type SandboxOpResult<T> = std::result::Result<T, SandboxError>;
