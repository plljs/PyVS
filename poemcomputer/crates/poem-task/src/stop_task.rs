//! 任务停止功能。
//!
//! 本模块复刻 TS `stopTask.ts`，提供安全停止正在运行的任务的功能。

use crate::{TaskId, TaskKind};
use poem_i18n::t_with_params;

/// 停止任务错误类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopTaskError {
    /// 未找到指定任务。
    NotFound { task_id: String },
    /// 任务未在运行。
    NotRunning { task_id: String, status: String },
    /// 不支持的任务类型。
    UnsupportedType { task_type: String },
}

impl std::fmt::Display for StopTaskError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            StopTaskError::NotFound { task_id } => {
                write!(
                    f,
                    "{}",
                    t_with_params(
                        "task.stopTask.notFound",
                        &[("code", code), ("taskId", task_id)],
                    )
                )
            }
            StopTaskError::NotRunning { task_id, status } => {
                write!(
                    f,
                    "{}",
                    t_with_params(
                        "task.stopTask.notRunning",
                        &[("code", code), ("taskId", task_id), ("status", status),],
                    )
                )
            }
            StopTaskError::UnsupportedType { task_type } => {
                write!(
                    f,
                    "{}",
                    t_with_params(
                        "task.stopTask.unsupportedType",
                        &[("code", code), ("taskType", task_type)],
                    )
                )
            }
        }
    }
}

impl StopTaskError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-task stop_task 子范围 0xP000G011–0xP000G013。
    /// 这些值是保留历史前缀的稳定命名空间标识符，不是十六进制整数。
    /// （主 `TaskError` 占用 0xP000G001–G006）。
    pub fn error_code(&self) -> &'static str {
        match self {
            StopTaskError::NotFound { .. } => "0xP000G011",
            StopTaskError::NotRunning { .. } => "0xP000G012",
            StopTaskError::UnsupportedType { .. } => "0xP000G013",
        }
    }
}

impl std::error::Error for StopTaskError {}

/// 停止任务结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopTaskResult {
    /// 被停止的任务 ID。
    pub task_id: TaskId,
    /// 任务类型。
    pub task_type: String,
    /// 命令字符串（Shell 任务）。
    pub command: Option<String>,
}

/// 判断任务是否支持停止操作。
///
/// Shell 和 Agent 类型的后台任务支持安全停止：Shell 通过
/// SIGTERM/SIGKILL 终止进程，Agent 通过 CancellationToken 取消。
/// `InProcessTeammate` 为本地进程内协作 worker，支持 agent 通道停止。
/// `RemoteAgent` / `Workflow` / `MonitorMcp` / `Dream` 由远端或系统
/// 调度，本地无终止句柄，故返回 None。
pub fn is_stoppable(kind: &TaskKind) -> Option<&str> {
    match kind {
        TaskKind::Shell => Some("shell"),
        TaskKind::Agent => Some("agent"),
        TaskKind::InProcessTeammate => Some("agent"),
        TaskKind::RemoteAgent | TaskKind::Workflow | TaskKind::MonitorMcp | TaskKind::Dream => None,
    }
}

/// 获取任务的命令描述。
///
/// 对于 Shell 任务，返回完整的命令行；对于其他类型，返回描述。
pub fn get_command_description(kind: &TaskKind, description: &str) -> Option<String> {
    if kind == &TaskKind::Shell {
        Some(description.to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_task_errors_not_found() {
        let err = StopTaskError::NotFound {
            task_id: "b12345678".to_string(),
        };
        assert_eq!(err.error_code(), "0xP000G011");
        assert!(err.to_string().contains("b12345678"));
    }

    #[test]
    fn stop_task_errors_not_running() {
        let err = StopTaskError::NotRunning {
            task_id: "a98765432".to_string(),
            status: "finished".to_string(),
        };
        assert_eq!(err.error_code(), "0xP000G012");
        assert!(err.to_string().contains("a98765432"));
        assert!(err.to_string().contains("finished"));
    }

    #[test]
    fn stop_task_errors_unsupported_type() {
        let err = StopTaskError::UnsupportedType {
            task_type: "dream".to_string(),
        };
        assert_eq!(err.error_code(), "0xP000G013");
        assert!(err.to_string().contains("dream"));
    }

    #[test]
    fn stop_task_result_shell() {
        let result = StopTaskResult {
            task_id: TaskId::new("b12345678").unwrap(),
            task_type: "local_bash".to_string(),
            command: Some("npm install".to_string()),
        };
        assert_eq!(result.task_id.as_str(), "b12345678");
        assert_eq!(result.task_type, "local_bash");
        assert_eq!(result.command, Some("npm install".to_string()));
    }

    #[test]
    fn stop_task_result_agent() {
        let result = StopTaskResult {
            task_id: TaskId::new("a98765432").unwrap(),
            task_type: "local_agent".to_string(),
            command: None,
        };
        assert_eq!(result.task_type, "local_agent");
        assert!(result.command.is_none());
    }

    #[test]
    fn is_stoppable_shell() {
        assert_eq!(is_stoppable(&TaskKind::Shell), Some("shell"));
    }

    #[test]
    fn is_stoppable_agent() {
        assert_eq!(is_stoppable(&TaskKind::Agent), Some("agent"));
    }

    #[test]
    fn is_stoppable_remote_agent() {
        assert_eq!(is_stoppable(&TaskKind::RemoteAgent), None);
    }

    #[test]
    fn get_command_description_shell() {
        assert_eq!(
            get_command_description(&TaskKind::Shell, "npm run build"),
            Some("npm run build".to_string())
        );
    }

    #[test]
    fn get_command_description_agent() {
        assert_eq!(
            get_command_description(&TaskKind::Agent, "review code"),
            None
        );
    }
}
