//! Ultrareview 远程审查命令。
//!
//! 旧版的 `/ultrareview` 命令不是本地的 `/review` 提示。它
//! 控制计费/超额使用，然后启动一个带有合成代码审查环境的远程 CCR 审查会话。
//! 此模块迁移确定性命令规划边界，并保持实际远程启动为故障关闭，
//! 除非在此 CLI 层之上显式连接了产品运行时。

use crate::teleport::TeleportRuntimeRunSummary;
use crate::{CliContext, CliError};
use poem_i18n::{t, t_with_params};
use poem_remote::{RemoteSessionRuntimeStopReason, SessionEvent};
use poem_task::{
    RemoteAgentMetadata, RemoteAgentMetadataStore, TaskId, TaskKind, TaskManager,
    TaskOutputDiskStore, generate_task_id_like_ts,
};
use poem_utils::git::parse_git_remote;
use std::path::{Path, PathBuf};
use std::process::Command;

const CODE_REVIEW_ENV_ID: &str = "env_011111111111111111111113";
const CCR_TERMS_URL: &str = "https://code.poem.com/docs/en/poem-code-on-the-web";
const ULTRAREVIEW_OVERAGE_DIALOG_TITLE: &str = "Ultrareview billing";
const ULTRAREVIEW_OVERAGE_DIALOG_BODY: &str = "Your free ultrareviews for this organization are used. Further reviews bill as Extra Usage (pay-per-use).";
const ULTRAREVIEW_OVERAGE_PROCEED_LABEL: &str = "Proceed with Extra Usage billing";
const ULTRAREVIEW_OVERAGE_CANCEL_LABEL: &str = "Cancel";
const ULTRAREVIEW_OVERAGE_LAUNCHING_LABEL: &str = "Launching…";
const ULTRAREVIEW_CANCELLED_MESSAGE: &str = "Ultrareview cancelled.";
const POEM_AI_BASE_URL: &str = "https://poem.ai";
const POEM_AI_STAGING_BASE_URL: &str = "https://poem-ai.staging.ant.dev";
const POEM_AI_LOCAL_BASE_URL: &str = "http://localhost:4000";

/// 旧版远程 agent session 前置条件失败类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UltrareviewRemotePreconditionLikeTs {
    /// 用户未登录 Poem.ai 账号。
    NotLoggedIn,
    /// 没有可用远程环境；ultrareview 的合成 code_review 环境会忽略该项。
    NoRemoteEnvironment,
    /// 当前目录不是 git 仓库。
    NotInGitRepo,
    /// 缺少 GitHub remote。
    NoGitRemote,
    /// 仓库未安装 Poem GitHub App。
    GithubAppNotInstalled,
    /// 组织策略禁止远程 session。
    PolicyBlocked,
}

/// `/ultrareview` 远程启动前置条件决策。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UltrareviewRemotePreconditionDecisionLikeTs {
    /// 允许继续启动。
    Continue,
    /// 以用户可见文本块结束，不进入本地 review fallback。
    UserVisibleFailure {
        /// 旧版 analytics 中记录的阻塞类型，按逗号拼接。
        analytics_precondition_errors: String,
        /// 旧版 ContentBlockParam text 文本。
        message: String,
    },
}

/// `/ultrareview` 远程启动后的结果类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UltrareviewLaunchOutcomeLikeTs {
    /// 返回 ContentBlockParam[] 文本，调用方随后 `shouldQuery: true`。
    ContentBlocks {
        /// 注入本地对话的文本。
        text: String,
        /// 是否让模型继续响应该文本块。
        should_query: bool,
    },
    /// 返回 null，调用方写入通用 system fallback 文案。
    NullFallback {
        /// `ultrareviewCommand.tsx` 中 fallback 的 system 文案。
        system_message: String,
    },
}

/// `/ultrareview` 成功启动远程 session 后的上层副作用计划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UltrareviewRemoteLaunchSuccessPlanLikeTs {
    /// registerRemoteAgentTask 的 remoteTaskType。
    pub remote_task_type: &'static str,
    /// registerRemoteAgentTask 的 command。
    pub command: String,
    /// registerRemoteAgentTask 的 isRemoteReview。
    pub is_remote_review: bool,
    /// getRemoteTaskSessionUrl(session.id) 产生的 URL。
    pub session_url: String,
    /// launchRemoteReview 返回给本地对话的文本。
    pub content_text: String,
}

/// `teleportToRemote` 的 `/ultrareview` 请求形状。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UltrareviewTeleportRequestPlanLikeTs {
    /// TS 传入 `initialMessage: null`。
    pub initial_message: Option<String>,
    /// TS `description`。
    pub description: String,
    /// TS `branchName`；branch bundle 模式不传。
    pub branch_name: Option<String>,
    /// TS `useBundle`；PR 模式不传，等价 false。
    pub use_bundle: bool,
    /// TS `environmentId`。
    pub environment_id: String,
    /// TS `environmentVariables`。
    pub environment_variables: Vec<(String, String)>,
}

/// `registerRemoteAgentTask` 的 `/ultrareview` 注册形状。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UltrareviewRemoteTaskRegistrationPlanLikeTs {
    /// TS `remoteTaskType`。
    pub remote_task_type: &'static str,
    /// TS `session.id`。
    pub session_id: String,
    /// TS `session.title`。
    pub session_title: String,
    /// TS `command`。
    pub command: String,
    /// TS `isRemoteReview`。
    pub is_remote_review: bool,
}

/// `/ultrareview` 远程启动 runtime provider 的纯请求/注册计划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UltrareviewRemoteRuntimePlanLikeTs {
    /// 传给 `teleportToRemote` 的请求。
    pub teleport_request: UltrareviewTeleportRequestPlanLikeTs,
    /// 成功拿到 session 后传给 `registerRemoteAgentTask` 的注册参数。
    pub registration: UltrareviewRemoteTaskRegistrationPlanLikeTs,
}

/// TS `teleportToRemote(...)` 成功返回的 session 摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UltrareviewRemoteSessionLikeTs {
    /// TS `session.id`。
    pub id: String,
    /// TS `session.title`。
    pub title: String,
}

/// `/ultrareview` 远程 runtime 执行后的副作用/输出计划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UltrareviewRemoteRuntimeExecutionLikeTs {
    /// runtime 收到的 teleport request。
    pub teleport_request: UltrareviewTeleportRequestPlanLikeTs,
    /// 成功时传给 `registerRemoteAgentTask(...)` 的注册参数。
    pub registration: Option<UltrareviewRemoteTaskRegistrationPlanLikeTs>,
    /// 成功时的 session 摘要。
    pub session: Option<UltrareviewRemoteSessionLikeTs>,
    /// 成功或失败后注入本地对话的 launch outcome。
    pub outcome: UltrareviewLaunchOutcomeLikeTs,
}

/// `/ultrareview` 成功远程启动后写入 Rust `TaskManager` 的注册结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UltrareviewRemoteTaskManagerRegistrationLikeTs {
    /// TS `generateTaskId('remote_agent')` 形状的 task id。
    pub task_id: TaskId,
    /// TS `registerRemoteAgentTask(...)` 返回的 session id。
    pub session_id: String,
    /// TS `initTaskOutput(taskId)` 创建的 output 文件。
    pub output_file: Option<PathBuf>,
    /// TS `persistRemoteAgentMetadata(...)` 写入的 sidecar 文件。
    pub metadata_file: Option<PathBuf>,
}

/// `/ultrareview` remote session runtime 轮询结果同步到 task lifecycle 的摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UltrareviewRemoteSessionTaskSyncLikeTs {
    /// 已同步的 task id。
    pub task_id: TaskId,
    /// 追加到 task output 的 stdout 字节数。
    pub stdout_bytes: usize,
    /// 追加到 task output 的 stderr 字节数。
    pub stderr_bytes: usize,
    /// runtime loop 步数。
    pub runtime_steps: usize,
    /// runtime loop 重连次数。
    pub runtime_reconnects: u32,
    /// runtime loop 停止原因。
    pub stop_reason: RemoteSessionRuntimeStopReason,
    /// 是否因为 runtime failure event 标记任务失败。
    pub marked_failed: bool,
    /// 是否因为明确 terminal payload 标记任务完成。
    pub marked_completed: bool,
    /// 是否生成并记录了 remote-review 终态通知。
    pub terminal_notification_bytes: usize,
    /// 是否删除了 remote-agent sidecar metadata。
    pub removed_remote_metadata: bool,
    /// output 文件路径。
    pub output_file: Option<PathBuf>,
}

/// 可注入的 `/ultrareview` product teleport runtime。
///
/// 真实实现应在上层调用产品 `teleportToRemote(...)`。该 trait 只表达 TS
/// 可观察边界：传入请求，返回 session 或 `None`（bundle 失败/远程启动失败）。
pub trait UltrareviewTeleportRuntimeLikeTs {
    fn teleport(
        &self,
        request: &UltrareviewTeleportRequestPlanLikeTs,
    ) -> Result<Option<UltrareviewRemoteSessionLikeTs>, CliError>;
}

/// 将旧版前置条件格式化为用户可见原因。
pub fn format_ultrareview_precondition_error_like_ts(
    error: UltrareviewRemotePreconditionLikeTs,
) -> &'static str {
    match error {
        UltrareviewRemotePreconditionLikeTs::NotLoggedIn => {
            "Please run /login and sign in with your Poem.ai account (not Console)."
        }
        UltrareviewRemotePreconditionLikeTs::NoRemoteEnvironment => {
            "No cloud environment available. Set one up at https://poem.ai/code/onboarding?magic=env-setup"
        }
        UltrareviewRemotePreconditionLikeTs::NotInGitRepo => {
            "Background tasks require a git repository. Initialize git or run from a git repository."
        }
        UltrareviewRemotePreconditionLikeTs::NoGitRemote => {
            "Background tasks require a GitHub remote. Add one with `git remote add origin REPO_URL`."
        }
        UltrareviewRemotePreconditionLikeTs::GithubAppNotInstalled => {
            "The Poem GitHub app must be installed on this repository first.\nhttps://github.com/apps/poem/installations/new"
        }
        UltrareviewRemotePreconditionLikeTs::PolicyBlocked => {
            "Remote sessions are disabled by your organization's policy. Contact your organization admin to enable them."
        }
    }
}

fn ultrareview_precondition_type_like_ts(
    error: UltrareviewRemotePreconditionLikeTs,
) -> &'static str {
    match error {
        UltrareviewRemotePreconditionLikeTs::NotLoggedIn => "not_logged_in",
        UltrareviewRemotePreconditionLikeTs::NoRemoteEnvironment => "no_remote_environment",
        UltrareviewRemotePreconditionLikeTs::NotInGitRepo => "not_in_git_repo",
        UltrareviewRemotePreconditionLikeTs::NoGitRemote => "no_git_remote",
        UltrareviewRemotePreconditionLikeTs::GithubAppNotInstalled => "github_app_not_installed",
        UltrareviewRemotePreconditionLikeTs::PolicyBlocked => "policy_blocked",
    }
}

/// 复刻 TS `launchRemoteReview` 对 eligibility.errors 的处理。
pub fn decide_ultrareview_preconditions_like_ts(
    errors: &[UltrareviewRemotePreconditionLikeTs],
) -> UltrareviewRemotePreconditionDecisionLikeTs {
    let blockers: Vec<UltrareviewRemotePreconditionLikeTs> = errors
        .iter()
        .copied()
        .filter(|error| *error != UltrareviewRemotePreconditionLikeTs::NoRemoteEnvironment)
        .collect();
    if blockers.is_empty() {
        return UltrareviewRemotePreconditionDecisionLikeTs::Continue;
    }
    let analytics_precondition_errors = blockers
        .iter()
        .map(|error| ultrareview_precondition_type_like_ts(*error))
        .collect::<Vec<_>>()
        .join(",");
    let reasons = blockers
        .iter()
        .map(|error| format_ultrareview_precondition_error_like_ts(*error))
        .collect::<Vec<_>>()
        .join("\n");
    UltrareviewRemotePreconditionDecisionLikeTs::UserVisibleFailure {
        analytics_precondition_errors,
        message: format!(
            "Ultrareview cannot launch because the remote review prerequisites failed:\n{reasons}"
        ),
    }
}

/// 复刻 TS `launchAndDone` 对 `launchRemoteReview` 返回值的处理。
pub fn plan_ultrareview_launch_done_like_ts(
    result_text: Option<&str>,
    signal_aborted: bool,
) -> Option<UltrareviewLaunchOutcomeLikeTs> {
    if signal_aborted {
        return None;
    }
    match result_text {
        Some(text) => Some(UltrareviewLaunchOutcomeLikeTs::ContentBlocks {
            text: text.to_string(),
            should_query: true,
        }),
        None => Some(UltrareviewLaunchOutcomeLikeTs::NullFallback {
            system_message: t("cli.ultrareview.fallbackFailure"),
        }),
    }
}

/// 复刻 TS branch 模式 bundle 过大时的可见失败。
pub fn plan_ultrareview_branch_teleport_failure_like_ts() -> UltrareviewLaunchOutcomeLikeTs {
    UltrareviewLaunchOutcomeLikeTs::ContentBlocks {
        text: t("cli.ultrareview.repoTooLarge"),
        should_query: true,
    }
}

/// 复刻 TS branch 模式找不到 merge-base 时的可见失败。
pub fn plan_ultrareview_missing_merge_base_like_ts(
    base_branch: &str,
) -> UltrareviewLaunchOutcomeLikeTs {
    UltrareviewLaunchOutcomeLikeTs::ContentBlocks {
        text: t_with_params(
            "cli.ultrareview.mergeBaseNotFound",
            &[("base", base_branch)],
        ),
        should_query: true,
    }
}

/// 复刻 TS branch 模式工作树相对 fork point 无 diff 时的可见失败。
pub fn plan_ultrareview_empty_diff_like_ts(base_branch: &str) -> UltrareviewLaunchOutcomeLikeTs {
    UltrareviewLaunchOutcomeLikeTs::ContentBlocks {
        text: t_with_params(
            "cli.ultrareview.noChangesAgainstForkPoint",
            &[("base", base_branch)],
        ),
        should_query: true,
    }
}

/// 复刻 TS PR 模式非 GitHub/无 repo 时返回 null 的 fallback 语义。
pub fn plan_ultrareview_pr_repository_failure_like_ts() -> UltrareviewLaunchOutcomeLikeTs {
    UltrareviewLaunchOutcomeLikeTs::NullFallback {
        system_message: t("cli.ultrareview.fallbackFailure"),
    }
}

/// 复刻 TS 成功启动后注册远程任务和返回本地对话文本的计划。
pub fn plan_ultrareview_remote_success_like_ts(
    session_id: &str,
    command: &str,
    target: &str,
    billing_note: &str,
    ingress_url: Option<&str>,
) -> UltrareviewRemoteLaunchSuccessPlanLikeTs {
    let session_url = get_ultrareview_remote_task_session_url_like_ts(session_id, ingress_url);
    let suffix = if billing_note.is_empty() {
        String::new()
    } else if billing_note.starts_with(char::is_whitespace) {
        billing_note.to_string()
    } else {
        format!(" {billing_note}")
    };
    UltrareviewRemoteLaunchSuccessPlanLikeTs {
        remote_task_type: "ultrareview",
        command: command.to_string(),
        is_remote_review: true,
        session_url: session_url.clone(),
        content_text: format!(
            "Ultrareview launched for {target}. Open the remote session: {session_url}{suffix}"
        ),
    }
}

/// 从静态 `/ultrareview` 计划生成 TS runtime 边界的请求/注册形状。
pub fn plan_ultrareview_remote_runtime_like_ts(
    plan: &UltrareviewPlan,
    session_id: &str,
    session_title: &str,
) -> Option<UltrareviewRemoteRuntimePlanLikeTs> {
    let command = plan.command.as_ref()?;
    let description = plan.remote_description.as_ref()?;
    let use_bundle = matches!(plan.mode, Some(UltrareviewMode::Branch { .. }));
    Some(UltrareviewRemoteRuntimePlanLikeTs {
        teleport_request: UltrareviewTeleportRequestPlanLikeTs {
            initial_message: None,
            description: description.clone(),
            branch_name: plan.branch_name.clone(),
            use_bundle,
            environment_id: plan.environment_id.clone(),
            environment_variables: plan.environment_variables.clone(),
        },
        registration: UltrareviewRemoteTaskRegistrationPlanLikeTs {
            remote_task_type: "ultrareview",
            session_id: session_id.to_string(),
            session_title: session_title.to_string(),
            command: command.clone(),
            is_remote_review: true,
        },
    })
}

/// 使用可注入 runtime 执行 `/ultrareview` 远程启动边界。
///
/// 对齐 TS `launchRemoteReview(...)` 的可观察顺序：
/// 1. 构造 `teleportToRemote` request；
/// 2. runtime 返回 session 时注册 `RemoteAgentTask`；
/// 3. 返回 `messages.ultrareviewLaunched` 文本；
/// 4. runtime 返回 `null` 时，branch bundle 模式给用户可见 repo-too-large
///    文本，PR 模式走 null fallback。
pub fn execute_ultrareview_remote_runtime_like_ts(
    plan: &UltrareviewPlan,
    runtime: &dyn UltrareviewTeleportRuntimeLikeTs,
    ingress_url: Option<&str>,
) -> Result<Option<UltrareviewRemoteRuntimeExecutionLikeTs>, CliError> {
    let command = match plan.command.as_ref() {
        Some(command) => command,
        None => return Ok(None),
    };
    let target = match plan.target.as_ref() {
        Some(target) => target,
        None => return Ok(None),
    };
    let description = match plan.remote_description.as_ref() {
        Some(description) => description,
        None => return Ok(None),
    };
    let use_bundle = matches!(plan.mode, Some(UltrareviewMode::Branch { .. }));
    let teleport_request = UltrareviewTeleportRequestPlanLikeTs {
        initial_message: None,
        description: description.clone(),
        branch_name: plan.branch_name.clone(),
        use_bundle,
        environment_id: plan.environment_id.clone(),
        environment_variables: plan.environment_variables.clone(),
    };

    let Some(session) = runtime.teleport(&teleport_request)? else {
        let outcome = if use_bundle {
            plan_ultrareview_branch_teleport_failure_like_ts()
        } else {
            plan_ultrareview_pr_repository_failure_like_ts()
        };
        return Ok(Some(UltrareviewRemoteRuntimeExecutionLikeTs {
            teleport_request,
            registration: None,
            session: None,
            outcome,
        }));
    };

    let runtime_plan = plan_ultrareview_remote_runtime_like_ts(plan, &session.id, &session.title)
        .ok_or_else(|| CliError::InvalidInput {
        reason: t("cli.ultrareview.runtimePlanIncomplete"),
    })?;
    let billing_note = match &plan.gate {
        UltrareviewGate::Proceed { billing_note } => billing_note.as_str(),
        _ => "",
    };
    let success = plan_ultrareview_remote_success_like_ts(
        &session.id,
        command,
        target,
        billing_note,
        ingress_url,
    );
    Ok(Some(UltrareviewRemoteRuntimeExecutionLikeTs {
        teleport_request: runtime_plan.teleport_request,
        registration: Some(runtime_plan.registration),
        session: Some(session),
        outcome: UltrareviewLaunchOutcomeLikeTs::ContentBlocks {
            text: success.content_text,
            should_query: true,
        },
    }))
}

/// 将 `/ultrareview` runtime execution 中的 registration 落入 Rust `TaskManager`。
///
/// TS `launchRemoteReview(...)` 在 `teleportToRemote(...)` 返回 session 后立即调用
/// `registerRemoteAgentTask({ remoteTaskType: 'ultrareview', session, command, ... })`。
/// 本函数复刻 TS 的前 3 个本地副作用：
/// `initTaskOutput` -> `registerTask` -> `persistRemoteAgentMetadata`。
/// 网络 polling 仍由上层产品 runtime 接入。
pub fn register_ultrareview_remote_execution_task_like_ts(
    manager: &mut TaskManager,
    execution: &UltrareviewRemoteRuntimeExecutionLikeTs,
    output_store: Option<&TaskOutputDiskStore>,
    metadata_store: Option<&RemoteAgentMetadataStore>,
    spawned_at_ms: u64,
) -> Result<Option<UltrareviewRemoteTaskManagerRegistrationLikeTs>, CliError> {
    let Some(registration) = &execution.registration else {
        return Ok(None);
    };
    let task_id =
        generate_task_id_like_ts(TaskKind::RemoteAgent).map_err(|error| CliError::Config {
            reason: t_with_params(
                "ultrareview.operationFailed",
                &[
                    ("operation", "generate ultrareview remote agent task id"),
                    ("error", &error.to_string()),
                ],
            ),
        })?;
    let output_file = output_store
        .map(|store| {
            store
                .init_task_output(&task_id)
                .map_err(|error| CliError::Config {
                    reason: t_with_params(
                        "ultrareview.operationFailed",
                        &[
                            ("operation", "initialize ultrareview remote agent output"),
                            ("error", &error.to_string()),
                        ],
                    ),
                })
        })
        .transpose()?;
    let output_file_for_metadata = output_file
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| format!("{}.output", task_id.as_str()));
    manager
        .create_remote_agent_for_lifecycle(
            task_id.clone(),
            registration.remote_task_type,
            registration.session_id.clone(),
            registration.session_title.clone(),
            registration.command.clone(),
            None,
            Some(registration.is_remote_review),
            None,
            None,
            None,
            true,
        )
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "ultrareview.operationFailed",
                &[
                    ("operation", "register ultrareview remote agent task"),
                    ("error", &error.to_string()),
                ],
            ),
        })?;
    let mut task_state_metadata = serde_json::Map::new();
    task_state_metadata.insert(
        "startTime".to_string(),
        serde_json::Value::from(spawned_at_ms),
    );
    task_state_metadata.insert(
        "outputFile".to_string(),
        serde_json::Value::from(output_file_for_metadata),
    );
    task_state_metadata.insert("outputOffset".to_string(), serde_json::Value::from(0_u64));
    task_state_metadata.insert(
        "pollStartedAt".to_string(),
        serde_json::Value::from(spawned_at_ms),
    );
    manager
        .merge_metadata(&task_id, task_state_metadata)
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "ultrareview.operationFailed",
                &[
                    ("operation", "write ultrareview remote agent task metadata"),
                    ("error", &error.to_string()),
                ],
            ),
        })?;
    let metadata_file = metadata_store
        .map(|store| {
            let metadata = RemoteAgentMetadata {
                task_id: task_id.clone(),
                remote_task_type: registration.remote_task_type.to_string(),
                session_id: registration.session_id.clone(),
                title: registration.session_title.clone(),
                command: registration.command.clone(),
                spawned_at_ms,
                tool_use_id: None,
                is_long_running: None,
                is_ultraplan: None,
                is_remote_review: Some(registration.is_remote_review),
                remote_task_metadata: None,
            };
            store.write(&metadata).map_err(|error| CliError::Config {
                reason: t_with_params(
                    "ultrareview.operationFailed",
                    &[
                        ("operation", "persist ultrareview remote agent metadata"),
                        ("error", &error.to_string()),
                    ],
                ),
            })?;
            Ok::<PathBuf, CliError>(store.metadata_path(&task_id))
        })
        .transpose()?;
    Ok(Some(UltrareviewRemoteTaskManagerRegistrationLikeTs {
        task_id,
        session_id: registration.session_id.clone(),
        output_file,
        metadata_file,
    }))
}

/// 将真实 remote session runtime 轮询结果同步到 `/ultrareview` remote-agent task。
///
/// 该函数只消费已发生的 session events，不推断远端 review 已完成。没有失败事件时，
/// 即使 runtime loop 因 idle/max/time 停止，也只记录 metadata 并保持任务运行中，避免
/// 把“当前轮询结束”伪造成“远端 review 完成”。
pub fn sync_ultrareview_remote_session_runtime_to_task_like_ts(
    manager: &mut TaskManager,
    registration: &UltrareviewRemoteTaskManagerRegistrationLikeTs,
    runtime_result: &TeleportRuntimeRunSummary,
    output_store: Option<&TaskOutputDiskStore>,
    metadata_store: Option<&RemoteAgentMetadataStore>,
) -> Result<UltrareviewRemoteSessionTaskSyncLikeTs, CliError> {
    let mut stdout = String::new();
    let mut stderr = String::new();
    let mut failure_reason = None::<String>;
    let mut completion_result = None::<String>;
    for event in &runtime_result.events {
        match event {
            SessionEvent::AssistantMessage(message)
            | SessionEvent::SystemMessage(message)
            | SessionEvent::StreamEvent(message) => {
                push_output_line(&mut stdout, &message.payload);
                match remote_session_terminal_from_payload(&message.payload) {
                    Some(RemoteSessionTerminal::Completed(result)) => {
                        completion_result = Some(result);
                    }
                    Some(RemoteSessionTerminal::Failed(reason)) => {
                        failure_reason = Some(reason);
                    }
                    None => {}
                }
            }
            SessionEvent::UserMessage(_) => {}
            SessionEvent::PermissionRequest(detail) => {
                push_output_line(
                    &mut stdout,
                    &format!("remote_permission_request:{}", detail.request_id),
                );
            }
            SessionEvent::PermissionCancelled { request_id, .. } => {
                push_output_line(
                    &mut stdout,
                    &format!("remote_permission_cancelled:{request_id}"),
                );
            }
            SessionEvent::Connected | SessionEvent::Reconnecting => {}
            SessionEvent::Disconnected => {
                push_output_line(&mut stderr, "remote_session_disconnected");
            }
            SessionEvent::Failed(reason) => {
                push_output_line(&mut stderr, reason);
                failure_reason = Some(reason.clone());
            }
        }
    }

    if !stdout.is_empty() || !stderr.is_empty() {
        manager
            .append_output(&registration.task_id, &stdout, &stderr)
            .map_err(|error| CliError::Config {
                reason: t_with_params(
                    "ultrareview.operationFailed",
                    &[
                        ("operation", "synchronize ultrareview remote session output"),
                        ("error", &error.to_string()),
                    ],
                ),
            })?;
    }
    let output_file = if !stdout.is_empty() || !stderr.is_empty() {
        output_store
            .map(|store| {
                store
                    .append_task_output(&registration.task_id, &(stdout.clone() + &stderr))
                    .map_err(|error| CliError::Config {
                        reason: t_with_params(
                            "ultrareview.operationFailed",
                            &[
                                ("operation", "append ultrareview remote agent output"),
                                ("error", &error.to_string()),
                            ],
                        ),
                    })
            })
            .transpose()?
    } else {
        registration.output_file.clone()
    };
    let mut metadata = serde_json::Map::new();
    metadata.insert(
        "runtimeSteps".to_string(),
        serde_json::Value::from(runtime_result.steps as u64),
    );
    metadata.insert(
        "runtimeReconnects".to_string(),
        serde_json::Value::from(runtime_result.reconnects as u64),
    );
    metadata.insert(
        "runtimeStopReason".to_string(),
        serde_json::Value::from(render_remote_session_stop_reason(
            runtime_result.stop_reason,
        )),
    );
    metadata.insert(
        "flushedControlResponses".to_string(),
        serde_json::Value::from(runtime_result.flushed_responses as u64),
    );
    manager
        .merge_metadata(&registration.task_id, metadata)
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "ultrareview.operationFailed",
                &[
                    ("operation", "write ultrareview remote session metadata"),
                    ("error", &error.to_string()),
                ],
            ),
        })?;

    let mut marked_failed = false;
    let mut marked_completed = false;
    let mut terminal_notification = None::<String>;
    let mut removed_remote_metadata = false;
    if let Some(reason) = failure_reason {
        let reason = normalize_terminal_failure_reason(&reason);
        marked_failed = manager
            .mark_remote_agent_failed_for_lifecycle(&registration.task_id, reason.clone())
            .map_err(|error| CliError::Config {
                reason: t_with_params(
                    "ultrareview.operationFailed",
                    &[
                        ("operation", "mark ultrareview remote agent failed"),
                        ("error", &error.to_string()),
                    ],
                ),
            })?;
        terminal_notification = Some(
            render_ultrareview_remote_review_failure_notification_like_ts(
                registration.task_id.as_str(),
                &reason,
            ),
        );
    } else if completion_result.is_some() {
        let result = completion_result
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if let Some(result) = result {
            marked_completed = manager
                .mark_remote_agent_completed_for_lifecycle(
                    &registration.task_id,
                    Some(result.to_string()),
                )
                .map_err(|error| CliError::Config {
                    reason: t_with_params(
                        "ultrareview.operationFailed",
                        &[
                            ("operation", "mark ultrareview remote agent completed"),
                            ("error", &error.to_string()),
                        ],
                    ),
                })?;
            terminal_notification = Some(render_ultrareview_remote_review_notification_like_ts(
                registration.task_id.as_str(),
                result,
            ));
        } else {
            let reason = t("cli.ultrareview.noReviewOutput");
            marked_failed = manager
                .mark_remote_agent_failed_for_lifecycle(&registration.task_id, reason.clone())
                .map_err(|error| CliError::Config {
                    reason: t_with_params(
                        "ultrareview.operationFailed",
                        &[
                            ("operation", "mark ultrareview remote agent failed"),
                            ("error", &error.to_string()),
                        ],
                    ),
                })?;
            terminal_notification = Some(
                render_ultrareview_remote_review_failure_notification_like_ts(
                    registration.task_id.as_str(),
                    &reason,
                ),
            );
        }
    }

    let terminal_notification_bytes = terminal_notification
        .as_ref()
        .map(|value| value.len())
        .unwrap_or(0);
    if let Some(notification) = terminal_notification {
        let mut terminal_metadata = serde_json::Map::new();
        terminal_metadata.insert(
            "terminalNotification".to_string(),
            serde_json::Value::from(notification),
        );
        manager
            .merge_metadata(&registration.task_id, terminal_metadata)
            .map_err(|error| CliError::Config {
                reason: t_with_params(
                    "ultrareview.operationFailed",
                    &[
                        (
                            "operation",
                            "write ultrareview terminal notification metadata",
                        ),
                        ("error", &error.to_string()),
                    ],
                ),
            })?;
        manager
            .mark_notified_for_lifecycle(&registration.task_id)
            .map_err(|error| CliError::Config {
                reason: t_with_params(
                    "ultrareview.operationFailed",
                    &[
                        ("operation", "mark ultrareview remote agent notified"),
                        ("error", &error.to_string()),
                    ],
                ),
            })?;
        if let Some(store) = metadata_store {
            store
                .delete(&registration.task_id)
                .map_err(|error| CliError::Config {
                    reason: t_with_params(
                        "ultrareview.operationFailed",
                        &[
                            ("operation", "delete ultrareview remote agent metadata"),
                            ("error", &error.to_string()),
                        ],
                    ),
                })?;
            removed_remote_metadata = true;
        }
    }

    Ok(UltrareviewRemoteSessionTaskSyncLikeTs {
        task_id: registration.task_id.clone(),
        stdout_bytes: stdout.len(),
        stderr_bytes: stderr.len(),
        runtime_steps: runtime_result.steps,
        runtime_reconnects: runtime_result.reconnects,
        stop_reason: runtime_result.stop_reason,
        marked_failed,
        marked_completed,
        terminal_notification_bytes,
        removed_remote_metadata,
        output_file,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RemoteSessionTerminal {
    Completed(String),
    Failed(String),
}

fn remote_session_terminal_from_payload(payload: &str) -> Option<RemoteSessionTerminal> {
    let value: serde_json::Value = serde_json::from_str(payload).ok()?;
    let type_text = json_string_any(&value, &["type", "message.type"])?;
    let is_result = type_text == "result";
    let explicitly_terminal = json_bool_any(&value, &["terminal", "done", "completed"])
        || json_string_any(&value, &["event", "kind"])
            .is_some_and(|value| matches_terminal_token(&value));
    if !is_result && !explicitly_terminal {
        return None;
    }

    if json_bool_any(&value, &["is_error", "error", "failed"])
        || json_i64_any(&value, &["exitCode", "exit_code"]).is_some_and(|code| code != 0)
    {
        return Some(RemoteSessionTerminal::Failed(extract_terminal_text(
            &value,
            "remote session result failed",
        )));
    }

    if let Some(status) = json_string_any(
        &value,
        &[
            "subtype",
            "status",
            "result.status",
            "message.status",
            "sessionStatus",
        ],
    ) {
        if matches_failure_token(&status) {
            return Some(RemoteSessionTerminal::Failed(extract_terminal_text(
                &value,
                "remote session result failed",
            )));
        }
        if matches_success_token(&status) {
            return Some(RemoteSessionTerminal::Completed(extract_terminal_text(
                &value, "",
            )));
        }
    }

    if is_result && json_i64_any(&value, &["exitCode", "exit_code"]) == Some(0) {
        return Some(RemoteSessionTerminal::Completed(extract_terminal_text(
            &value, "",
        )));
    }
    None
}

fn matches_success_token(value: &str) -> bool {
    matches!(
        value,
        "success" | "succeeded" | "complete" | "completed" | "done" | "finished"
    )
}

fn matches_failure_token(value: &str) -> bool {
    matches!(
        value,
        "error" | "failed" | "failure" | "cancelled" | "canceled"
    )
}

fn normalize_terminal_failure_reason(reason: &str) -> String {
    let trimmed = reason.trim();
    if trimmed.is_empty() {
        t("cli.ultrareview.remoteSessionError")
    } else {
        trimmed.to_string()
    }
}

fn render_ultrareview_remote_review_notification_like_ts(
    task_id: &str,
    review_content: &str,
) -> String {
    format!(
        "<task-notification>\n<task-id>{}</task-id>\n<task-type>remote_agent</task-type>\n<status>completed</status>\n<summary>Remote review completed</summary>\n</task-notification>\nThe remote review produced the following findings:\n\n{}",
        escape_task_notification_xml(task_id),
        review_content
    )
}

fn render_ultrareview_remote_review_failure_notification_like_ts(
    task_id: &str,
    reason: &str,
) -> String {
    format!(
        "<task-notification>\n<task-id>{}</task-id>\n<task-type>remote_agent</task-type>\n<status>failed</status>\n<summary>Remote review failed: {}</summary>\n</task-notification>\nRemote review did not produce output ({}). Tell the user to retry /ultrareview, or use /review for a local review instead.",
        escape_task_notification_xml(task_id),
        escape_task_notification_xml(reason),
        reason
    )
}

fn escape_task_notification_xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn matches_terminal_token(value: &str) -> bool {
    matches_success_token(value) || matches_failure_token(value)
}

fn extract_terminal_text(value: &serde_json::Value, fallback: &str) -> String {
    json_string_any(
        value,
        &[
            "result",
            "summary",
            "message",
            "content",
            "text",
            "error",
            "reason",
            "result.summary",
            "result.content",
            "message.content",
            "message.text",
        ],
    )
    .filter(|value| !value.trim().is_empty())
    .unwrap_or_else(|| fallback.to_string())
}

fn json_bool_any(value: &serde_json::Value, paths: &[&str]) -> bool {
    paths
        .iter()
        .any(|path| json_path(value, path).and_then(serde_json::Value::as_bool) == Some(true))
}

fn json_i64_any(value: &serde_json::Value, paths: &[&str]) -> Option<i64> {
    paths
        .iter()
        .find_map(|path| json_path(value, path).and_then(serde_json::Value::as_i64))
}

fn json_string_any(value: &serde_json::Value, paths: &[&str]) -> Option<String> {
    paths.iter().find_map(|path| {
        json_path(value, path).and_then(|value| match value {
            serde_json::Value::String(text) => Some(text.clone()),
            serde_json::Value::Number(number) => Some(number.to_string()),
            _ => None,
        })
    })
}

fn json_path<'a>(value: &'a serde_json::Value, path: &str) -> Option<&'a serde_json::Value> {
    let mut current = value;
    for segment in path.split('.') {
        current = current.get(segment)?;
    }
    Some(current)
}

fn push_output_line(buffer: &mut String, text: &str) {
    if text.is_empty() {
        return;
    }
    buffer.push_str(text);
    if !text.ends_with('\n') {
        buffer.push('\n');
    }
}

fn render_remote_session_stop_reason(reason: RemoteSessionRuntimeStopReason) -> &'static str {
    match reason {
        RemoteSessionRuntimeStopReason::Idle => "idle",
        RemoteSessionRuntimeStopReason::MaxSteps => "max_steps",
        RemoteSessionRuntimeStopReason::TimeLimit => "time_limit",
    }
}

/// 复刻 TS `toCompatSessionId` 默认启用 shim 时的会话 ID 重打标。
pub fn to_ultrareview_compat_session_id_like_ts(session_id: &str) -> String {
    session_id
        .strip_prefix("cse_")
        .map(|rest| format!("session_{rest}"))
        .unwrap_or_else(|| session_id.to_string())
}

/// 复刻 TS 远程 session base URL 选择。
pub fn ultrareview_remote_session_base_url_like_ts(
    compat_session_id: &str,
    ingress_url: Option<&str>,
) -> &'static str {
    if compat_session_id.contains("_local_")
        || ingress_url.is_some_and(|value| value.contains("localhost"))
    {
        POEM_AI_LOCAL_BASE_URL
    } else if compat_session_id.contains("_staging_")
        || ingress_url.is_some_and(|value| value.contains("staging"))
    {
        POEM_AI_STAGING_BASE_URL
    } else {
        POEM_AI_BASE_URL
    }
}

/// 复刻 TS `getRemoteTaskSessionUrl(sessionId)` 的 URL 生成逻辑。
pub fn get_ultrareview_remote_task_session_url_like_ts(
    session_id: &str,
    ingress_url: Option<&str>,
) -> String {
    let compat_session_id = to_ultrareview_compat_session_id_like_ts(session_id);
    let base_url = ultrareview_remote_session_base_url_like_ts(&compat_session_id, ingress_url);
    format!("{base_url}/code/{compat_session_id}")
}

/// `/ultrareview` 超额计费对话框中的可选动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UltrareviewOverageChoice {
    /// 用户选择继续，旧版会传入 AbortSignal 并开始远程启动。
    Proceed,
    /// 用户选择取消，旧版直接调用 onCancel。
    Cancel,
}

/// `/ultrareview` 超额计费对话框的可见选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UltrareviewOverageOption {
    /// 旧版 Select 组件显示的标签。
    pub label: &'static str,
    /// 选择该项后触发的动作。
    pub choice: UltrareviewOverageChoice,
}

/// `/ultrareview` 超额计费对话框的纯 UI 计划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UltrareviewOverageDialogPlan {
    /// 旧版 Dialog 的标题。
    pub title: &'static str,
    /// 旧版 Dialog 主体说明文案。
    pub body: &'static str,
    /// 是否处于远程启动中；启动中时 Select 被 Launching 文案替代。
    pub is_launching: bool,
    /// 启动中显示的文案。
    pub launching_label: &'static str,
    /// 未启动时显示的 Select 选项。
    pub options: Vec<UltrareviewOverageOption>,
}

/// `/ultrareview` 超额计费对话框事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UltrareviewOverageDialogEvent {
    /// Select 组件选择了继续。
    SelectProceed,
    /// Select 组件选择了取消。
    SelectCancel,
    /// Dialog 收到取消事件；旧版会先 abort 再 onCancel。
    DialogCancel,
    /// onProceed promise reject，旧版恢复 Select 以便重试或取消。
    LaunchRejected,
}

/// `/ultrareview` 超额计费对话框事件后的副作用计划。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UltrareviewOverageDialogEffect {
    /// 是否需要 abort 正在启动的远程请求。
    pub abort_launch: bool,
    /// 是否需要调用 onProceed。
    pub call_proceed: bool,
    /// 是否需要调用 onCancel。
    pub call_cancel: bool,
    /// 是否需要写入取消消息。
    pub cancelled_message: Option<&'static str>,
}

impl UltrareviewOverageDialogPlan {
    /// 创建与旧版 TS 初始状态一致的对话框计划。
    pub fn initial_like_ts() -> Self {
        Self {
            title: ULTRAREVIEW_OVERAGE_DIALOG_TITLE,
            body: ULTRAREVIEW_OVERAGE_DIALOG_BODY,
            is_launching: false,
            launching_label: ULTRAREVIEW_OVERAGE_LAUNCHING_LABEL,
            options: vec![
                UltrareviewOverageOption {
                    label: ULTRAREVIEW_OVERAGE_PROCEED_LABEL,
                    choice: UltrareviewOverageChoice::Proceed,
                },
                UltrareviewOverageOption {
                    label: ULTRAREVIEW_OVERAGE_CANCEL_LABEL,
                    choice: UltrareviewOverageChoice::Cancel,
                },
            ],
        }
    }

    /// 按旧版 TS 事件处理更新对话框状态并返回副作用计划。
    pub fn apply_event_like_ts(
        &mut self,
        event: UltrareviewOverageDialogEvent,
    ) -> UltrareviewOverageDialogEffect {
        match event {
            UltrareviewOverageDialogEvent::SelectProceed => {
                self.is_launching = true;
                UltrareviewOverageDialogEffect {
                    abort_launch: false,
                    call_proceed: true,
                    call_cancel: false,
                    cancelled_message: None,
                }
            }
            UltrareviewOverageDialogEvent::SelectCancel => UltrareviewOverageDialogEffect {
                abort_launch: false,
                call_proceed: false,
                call_cancel: true,
                cancelled_message: Some(ULTRAREVIEW_CANCELLED_MESSAGE),
            },
            UltrareviewOverageDialogEvent::DialogCancel => UltrareviewOverageDialogEffect {
                abort_launch: true,
                call_proceed: false,
                call_cancel: true,
                cancelled_message: Some(ULTRAREVIEW_CANCELLED_MESSAGE),
            },
            UltrareviewOverageDialogEvent::LaunchRejected => {
                self.is_launching = false;
                UltrareviewOverageDialogEffect {
                    abort_launch: false,
                    call_proceed: false,
                    call_cancel: false,
                    cancelled_message: None,
                }
            }
        }
    }
}

/// Overage gate state mirrored from the TS command.
#[derive(Debug, Clone, PartialEq)]
pub enum UltrareviewGate {
    /// Team/enterprise, available free quota, or quota endpoint unavailable.
    Proceed { billing_note: String },
    /// Free quota exhausted and Extra Usage is not enabled.
    NotEnabled,
    /// Extra Usage balance below the $10 minimum.
    LowBalance { available: f64 },
    /// User must confirm Extra Usage for this session.
    NeedsConfirm,
}

/// Planned remote review mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UltrareviewMode {
    /// Review a GitHub pull request.
    PullRequest {
        pr_number: String,
        repository: String,
    },
    /// Review current branch against merge base.
    Branch {
        base_branch: String,
        merge_base_sha: String,
    },
}

/// Deterministic plan for `/ultrareview`.
#[derive(Debug, Clone, PartialEq)]
pub struct UltrareviewPlan {
    /// Billing/overage gate state.
    pub gate: UltrareviewGate,
    /// Planned review mode when the gate can continue.
    pub mode: Option<UltrareviewMode>,
    /// Synthetic code-review environment id.
    pub environment_id: String,
    /// Initial command registered for the RemoteAgentTask.
    pub command: Option<String>,
    /// Human-readable target shown by the remote task.
    pub target: Option<String>,
    /// `teleportToRemote` 的远程 session 描述。
    pub remote_description: Option<String>,
    /// `teleportToRemote` 的显式 branchName；branch bundle 模式不传。
    pub branch_name: Option<String>,
    /// Environment variables passed to the remote bughunter runner.
    pub environment_variables: Vec<(String, String)>,
    /// Whether this local command executed a real remote launch.
    pub executes_remote_launch: bool,
    /// Fail-closed blocker when a real launch cannot be proven.
    pub blocker: Option<String>,
}

impl UltrareviewPlan {
    /// Builds a deterministic plan from CLI context and args.
    pub fn from_context(context: &CliContext, args: Option<&str>) -> Result<Self, CliError> {
        let gate = gate_from_context(context)?;
        let mut plan = Self {
            gate,
            mode: None,
            environment_id: CODE_REVIEW_ENV_ID.to_string(),
            command: None,
            target: None,
            remote_description: None,
            branch_name: None,
            environment_variables: Vec::new(),
            executes_remote_launch: false,
            blocker: None,
        };

        match &plan.gate {
            UltrareviewGate::NotEnabled => {
                plan.blocker = Some(t("cli.ultrareview.freeUsedBlocker"));
                return Ok(plan);
            }
            UltrareviewGate::LowBalance { available } => {
                let available = format!("{available:.2}");
                plan.blocker = Some(t_with_params(
                    "cli.ultrareview.lowBalanceBlocker",
                    &[("available", available.as_str())],
                ));
                return Ok(plan);
            }
            UltrareviewGate::NeedsConfirm => {
                let dialog = UltrareviewOverageDialogPlan::initial_like_ts();
                plan.blocker = Some(format!(
                    "Extra Usage confirmation is required before remote launch. dialog_title={}; dialog_body={}",
                    dialog.title, dialog.body
                ));
                return Ok(plan);
            }
            UltrareviewGate::Proceed { .. } => {}
        }

        match decide_ultrareview_preconditions_like_ts(
            &configured_ultrareview_preconditions_like_ts(context)?,
        ) {
            UltrareviewRemotePreconditionDecisionLikeTs::Continue => {}
            UltrareviewRemotePreconditionDecisionLikeTs::UserVisibleFailure {
                analytics_precondition_errors,
                message,
            } => {
                plan.blocker = Some(format!(
                    "{message}\nanalytics_precondition_errors={analytics_precondition_errors}"
                ));
                return Ok(plan);
            }
        }

        let trimmed = args.unwrap_or_default().trim();
        let common_env = common_bughunter_env(context);
        if !trimmed.is_empty() && trimmed.chars().all(|ch| ch.is_ascii_digit()) {
            let Some(repository) = detect_ultrareview_pr_repository_like_ts(context)? else {
                plan.blocker = Some(t("cli.ultrareview.fallbackFailure"));
                return Ok(plan);
            };
            let pr_number = trimmed.to_string();
            plan.command = Some(format!("/ultrareview {pr_number}"));
            plan.target = Some(format!("{repository}#{pr_number}"));
            plan.remote_description = plan
                .target
                .as_ref()
                .map(|target| format!("ultrareview: {target}"));
            plan.branch_name = Some(format!("refs/pull/{pr_number}/head"));
            plan.environment_variables = vec![
                ("BUGHUNTER_PR_NUMBER".to_string(), pr_number.clone()),
                ("BUGHUNTER_REPOSITORY".to_string(), repository.clone()),
            ];
            plan.environment_variables.extend(common_env);
            plan.mode = Some(UltrareviewMode::PullRequest {
                pr_number,
                repository,
            });
        } else {
            let base_branch = resolve_ultrareview_base_branch_like_ts(context);
            let merge_base_sha = resolve_ultrareview_merge_base_like_ts(context, &base_branch)?;
            if !looks_like_sha(&merge_base_sha) {
                return Err(CliError::Config {
                    reason: t("cli.ultrareview.mergeBaseShaInvalid"),
                });
            }
            if ultrareview_diff_is_empty_like_ts(context, &merge_base_sha)? {
                let UltrareviewLaunchOutcomeLikeTs::ContentBlocks { text, .. } =
                    plan_ultrareview_empty_diff_like_ts(&base_branch)
                else {
                    tracing::warn!("{}", t("cli.log.ultrareviewEmptyDiffOutcome"));
                    return Err(CliError::Config {
                        reason: t("cli.ultrareview.emptyDiffNoContent"),
                    });
                };
                return Err(CliError::Config { reason: text });
            }
            plan.command = Some("/ultrareview".to_string());
            plan.target = Some(base_branch.clone());
            plan.remote_description = Some(format!("ultrareview: {base_branch}"));
            plan.environment_variables =
                vec![("BUGHUNTER_BASE_BRANCH".to_string(), merge_base_sha.clone())];
            plan.environment_variables.extend(common_env);
            plan.mode = Some(UltrareviewMode::Branch {
                base_branch,
                merge_base_sha,
            });
        }

        plan.blocker = Some(
            "remote ultrareview launch requires product teleport runtime; this CLI plan does not fake session creation"
                .to_string(),
        );
        Ok(plan)
    }

    /// Renders a stable audit output.
    pub fn render(&self) -> String {
        let mut lines = vec![
            "ultrareview: remote launch plan".to_string(),
            format!(
                "description=~10–20 min · Finds and verifies bugs in your branch. Runs in Poem Code on the web. See {CCR_TERMS_URL}"
            ),
            format!("environment_id={}", self.environment_id),
            format!("gate={}", render_gate(&self.gate)),
            format!("executes_remote_launch={}", self.executes_remote_launch),
        ];
        if let Some(command) = &self.command {
            lines.push(format!("command={command}"));
        }
        if let Some(target) = &self.target {
            lines.push(format!("target={target}"));
        }
        if let Some(description) = &self.remote_description {
            lines.push(format!("remote_description={description}"));
        }
        if let Some(branch_name) = &self.branch_name {
            lines.push(format!("branch_name={branch_name}"));
        }
        match &self.mode {
            Some(UltrareviewMode::PullRequest {
                pr_number,
                repository,
            }) => {
                lines.push("mode=pr".to_string());
                lines.push(format!("pr_number={pr_number}"));
                lines.push(format!("repository={repository}"));
                lines.push("use_bundle=false".to_string());
            }
            Some(UltrareviewMode::Branch {
                base_branch,
                merge_base_sha,
            }) => {
                lines.push("mode=branch".to_string());
                lines.push(format!("base_branch={base_branch}"));
                lines.push(format!("merge_base_sha={merge_base_sha}"));
                lines.push("use_bundle=true".to_string());
            }
            None => lines.push("mode=<blocked>".to_string()),
        }
        for (key, value) in &self.environment_variables {
            lines.push(format!("env.{key}={value}"));
        }
        if let Some(runtime) = plan_ultrareview_remote_runtime_like_ts(
            self,
            "<teleportToRemote session.id>",
            "<teleportToRemote session.title>",
        ) {
            lines.push("runtime.teleport.initial_message=null".to_string());
            lines.push(format!(
                "runtime.teleport.description={}",
                runtime.teleport_request.description
            ));
            if let Some(branch_name) = &runtime.teleport_request.branch_name {
                lines.push(format!("runtime.teleport.branch_name={branch_name}"));
            }
            lines.push(format!(
                "runtime.teleport.use_bundle={}",
                runtime.teleport_request.use_bundle
            ));
            lines.push(format!(
                "runtime.teleport.environment_id={}",
                runtime.teleport_request.environment_id
            ));
            for (key, value) in &runtime.teleport_request.environment_variables {
                lines.push(format!("runtime.teleport.env.{key}={value}"));
            }
            lines.push(format!(
                "runtime.registration.remote_task_type={}",
                runtime.registration.remote_task_type
            ));
            lines.push(format!(
                "runtime.registration.session_id={}",
                runtime.registration.session_id
            ));
            lines.push(format!(
                "runtime.registration.session_title={}",
                runtime.registration.session_title
            ));
            lines.push(format!(
                "runtime.registration.command={}",
                runtime.registration.command
            ));
            lines.push(format!(
                "runtime.registration.is_remote_review={}",
                runtime.registration.is_remote_review
            ));
        }
        if let Some(blocker) = &self.blocker {
            lines.push(format!("blocked={blocker}"));
        }
        lines.join("\n")
    }
}

/// Renders the `/ultrareview` command.
pub fn render_ultrareview(context: &CliContext, args: Option<&str>) -> Result<String, CliError> {
    if matches!(args.map(str::trim), Some("--help" | "-h" | "help")) {
        return Ok(render_ultrareview_help());
    }
    let plan = UltrareviewPlan::from_context(context, args).map_err(prefix_ultrareview_error)?;
    render_ultrareview_plan_without_runtime(&plan).map_err(prefix_ultrareview_error)
}

pub fn render_ultrareview_help() -> String {
    let source = poem_agent::builtin_prompt_catalog::find(
        "claude/system-prompts/system-prompt-explain-code-review-ultra.md",
    )
    .expect("bundled remote review help");
    format!(
        "Usage: poem ultrareview [PR-number]\n       /ultrareview [PR-number]\n\n{}\n\nUse poem review or /review for local code review. Displaying this help does not start a review.",
        source.text
    )
}

fn prefix_ultrareview_error(error: CliError) -> CliError {
    fn prefixed(reason: String) -> String {
        if reason.contains("ultrareview") {
            reason
        } else {
            format!("ultrareview: {reason}")
        }
    }

    match error {
        CliError::InvalidArgs { reason } => CliError::InvalidArgs {
            reason: prefixed(reason),
        },
        CliError::Config { reason } => CliError::Config {
            reason: prefixed(reason),
        },
        other => other,
    }
}

/// Renders a plan when no product teleport runtime is injected.
///
/// User-visible gates/precondition failures mirror the legacy TS command and may be returned as
/// local output. A fully shaped PR/branch launch plan must fail closed because TS would call
/// `teleportToRemote(...)` and `registerRemoteAgentTask(...)` at that point.
pub fn render_ultrareview_plan_without_runtime(plan: &UltrareviewPlan) -> Result<String, CliError> {
    let rendered = plan.render();
    if plan.mode.is_some() && !plan.executes_remote_launch {
        Err(CliError::Config { reason: rendered })
    } else {
        Ok(rendered)
    }
}

fn gate_from_context(context: &CliContext) -> Result<UltrareviewGate, CliError> {
    if config_bool(context, "ultrareview.teamSubscriber")
        || config_bool(context, "ultrareview.enterpriseSubscriber")
    {
        return Ok(UltrareviewGate::Proceed {
            billing_note: String::new(),
        });
    }

    let quota_known = config_bool(context, "ultrareview.quotaKnown");
    if !quota_known {
        return Ok(UltrareviewGate::Proceed {
            billing_note: String::new(),
        });
    }
    let remaining = config_usize(context, "ultrareview.reviewsRemaining")?;
    if remaining > 0 {
        let used = config_usize(context, "ultrareview.reviewsUsed").unwrap_or(0);
        let limit = config_usize(context, "ultrareview.reviewsLimit").unwrap_or(remaining + used);
        return Ok(UltrareviewGate::Proceed {
            billing_note: format!(
                "This is free ultrareview {} of {}.",
                used.saturating_add(1),
                limit
            ),
        });
    }

    if !config_bool(context, "ultrareview.extraUsageEnabled") {
        return Ok(UltrareviewGate::NotEnabled);
    }
    let available = match context.config.get("ultrareview.availableBalance") {
        Some(value) if value == "unlimited" => f64::INFINITY,
        Some(value) => value.parse::<f64>().map_err(|_| CliError::Config {
            reason: t("cli.ultrareview.availableBalanceInvalid"),
        })?,
        None => 0.0,
    };
    if available < 10.0 {
        return Ok(UltrareviewGate::LowBalance { available });
    }
    if !config_bool(context, "ultrareview.overageConfirmed") {
        return Ok(UltrareviewGate::NeedsConfirm);
    }
    Ok(UltrareviewGate::Proceed {
        billing_note: t("cli.ultrareview.billsAsExtraUsage"),
    })
}

fn configured_ultrareview_preconditions_like_ts(
    context: &CliContext,
) -> Result<Vec<UltrareviewRemotePreconditionLikeTs>, CliError> {
    let Some(raw) = context.config.get("ultrareview.preconditionErrors") else {
        return Ok(Vec::new());
    };
    raw.split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(parse_ultrareview_precondition_like_ts)
        .collect()
}

fn parse_ultrareview_precondition_like_ts(
    value: &str,
) -> Result<UltrareviewRemotePreconditionLikeTs, CliError> {
    match value {
        "not_logged_in" => Ok(UltrareviewRemotePreconditionLikeTs::NotLoggedIn),
        "no_remote_environment" => Ok(UltrareviewRemotePreconditionLikeTs::NoRemoteEnvironment),
        "not_in_git_repo" => Ok(UltrareviewRemotePreconditionLikeTs::NotInGitRepo),
        "no_git_remote" => Ok(UltrareviewRemotePreconditionLikeTs::NoGitRemote),
        "github_app_not_installed" => {
            Ok(UltrareviewRemotePreconditionLikeTs::GithubAppNotInstalled)
        }
        "policy_blocked" => Ok(UltrareviewRemotePreconditionLikeTs::PolicyBlocked),
        _ => Err(CliError::Config {
            reason: t_with_params(
                "cli.ultrareview.unknownPreconditionError",
                &[("value", value)],
            ),
        }),
    }
}

fn common_bughunter_env(context: &CliContext) -> Vec<(String, String)> {
    let mut env_vars = vec![
        ("BUGHUNTER_DRY_RUN".to_string(), "1".to_string()),
        (
            "BUGHUNTER_FLEET_SIZE".to_string(),
            bounded_positive_int(context, "ultrareview.fleetSize", 5, 20).to_string(),
        ),
        (
            "BUGHUNTER_MAX_DURATION".to_string(),
            bounded_positive_int(context, "ultrareview.maxDurationMinutes", 10, 25).to_string(),
        ),
        (
            "BUGHUNTER_AGENT_TIMEOUT".to_string(),
            bounded_positive_int(context, "ultrareview.agentTimeoutSeconds", 600, 1800).to_string(),
        ),
        (
            "BUGHUNTER_TOTAL_WALLCLOCK".to_string(),
            bounded_positive_int(context, "ultrareview.totalWallclockMinutes", 22, 27).to_string(),
        ),
    ];
    if let Ok(value) = std::env::var("BUGHUNTER_DEV_BUNDLE_B64")
        && !value.is_empty()
    {
        env_vars.push(("BUGHUNTER_DEV_BUNDLE_B64".to_string(), value));
    }
    env_vars
}

fn detect_ultrareview_pr_repository_like_ts(
    context: &CliContext,
) -> Result<Option<String>, CliError> {
    if let Some(repository) = context.config.get("ultrareview.repository") {
        let repository = repository.trim();
        if repository.is_empty() || !repository.contains('/') {
            return Err(CliError::Config {
                reason: t("cli.ultrareview.repositoryInvalid"),
            });
        }
        return Ok(Some(repository.to_string()));
    }

    let remote_url = match run_ultrareview_git_like_ts(
        &context.workspace_root,
        &["config", "--get", "remote.origin.url"],
        "remote.origin.url",
    ) {
        Ok(output) => output,
        Err(_) => return Ok(None),
    };
    let Some(parsed) = parse_git_remote(remote_url.trim()) else {
        return Ok(None);
    };
    if parsed.host != "github.com" {
        return Ok(None);
    }
    Ok(Some(format!("{}/{}", parsed.owner, parsed.name)))
}

fn resolve_ultrareview_base_branch_like_ts(context: &CliContext) -> String {
    if let Some(value) = context.config.get("ultrareview.baseBranch") {
        return value.clone();
    }

    if let Some(branch) = read_ultrareview_origin_head_branch_like_ts(&context.workspace_root) {
        return branch;
    }

    for candidate in ["main", "master"] {
        if ultrareview_remote_ref_exists_like_ts(&context.workspace_root, candidate) {
            return candidate.to_string();
        }
    }

    "main".to_string()
}

fn read_ultrareview_origin_head_branch_like_ts(workspace: &Path) -> Option<String> {
    let output = Command::new("git")
        .args(["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"])
        .current_dir(workspace)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let reference = String::from_utf8_lossy(&output.stdout);
    reference
        .trim()
        .strip_prefix("refs/remotes/origin/")
        .filter(|branch| !branch.is_empty())
        .map(ToString::to_string)
}

fn ultrareview_remote_ref_exists_like_ts(workspace: &Path, branch: &str) -> bool {
    Command::new("git")
        .args([
            "rev-parse",
            "--verify",
            &format!("refs/remotes/origin/{branch}"),
        ])
        .current_dir(workspace)
        .output()
        .is_ok_and(|output| output.status.success())
}

fn resolve_ultrareview_merge_base_like_ts(
    context: &CliContext,
    base_branch: &str,
) -> Result<String, CliError> {
    if let Some(value) = context.config.get("ultrareview.mergeBaseSha") {
        return Ok(value.clone());
    }
    let output = run_ultrareview_git_like_ts(
        &context.workspace_root,
        &["merge-base", base_branch, "HEAD"],
        "merge-base",
    )?;
    let merge_base_sha = output.trim().to_string();
    if merge_base_sha.is_empty() {
        let UltrareviewLaunchOutcomeLikeTs::ContentBlocks { text, .. } =
            plan_ultrareview_missing_merge_base_like_ts(base_branch)
        else {
            tracing::warn!("{}", t("cli.log.ultrareviewMissingMergeBaseOutcome"));
            return Err(CliError::Config {
                reason: t("cli.ultrareview.missingMergeBaseNoContent"),
            });
        };
        return Err(CliError::Config { reason: text });
    }
    Ok(merge_base_sha)
}

fn ultrareview_diff_is_empty_like_ts(
    context: &CliContext,
    merge_base_sha: &str,
) -> Result<bool, CliError> {
    if context
        .config
        .get("ultrareview.diffEmpty")
        .is_some_and(|value| matches!(value.as_str(), "1" | "true" | "yes" | "on"))
    {
        return Ok(true);
    }
    if context.config.contains_key("ultrareview.mergeBaseSha") {
        return Ok(false);
    }
    let diff_stat = run_ultrareview_git_like_ts(
        &context.workspace_root,
        &["diff", "--shortstat", merge_base_sha],
        "diff --shortstat",
    )?;
    Ok(diff_stat.trim().is_empty())
}

fn run_ultrareview_git_like_ts(
    workspace: &Path,
    args: &[&str],
    operation: &str,
) -> Result<String, CliError> {
    let output = Command::new("git")
        .args(args)
        .current_dir(workspace)
        .output()
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.ultrareview.gitCommandFailed",
                &[("operation", operation), ("error", &error.to_string())],
            ),
        })?;
    if !output.status.success() {
        return Err(CliError::Config {
            reason: if operation == "merge-base" {
                let base = args.get(1).copied().unwrap_or("main");
                t_with_params("cli.ultrareview.mergeBaseNotFound", &[("base", base)])
            } else {
                let stderr = String::from_utf8_lossy(&output.stderr);
                t_with_params(
                    "cli.ultrareview.diffInspectFailed",
                    &[("stderr", stderr.trim())],
                )
            },
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn bounded_positive_int(context: &CliContext, key: &str, fallback: u32, max: u32) -> u32 {
    context
        .config
        .get(key)
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|value| *value > 0 && *value <= max)
        .unwrap_or(fallback)
}

fn config_bool(context: &CliContext, key: &str) -> bool {
    context
        .config
        .get(key)
        .is_some_and(|value| matches!(value.as_str(), "1" | "true" | "yes" | "on"))
}

fn config_usize(context: &CliContext, key: &str) -> Result<usize, CliError> {
    context
        .config
        .get(key)
        .map(|value| {
            value.parse::<usize>().map_err(|_| CliError::Config {
                reason: t_with_params("cli.ultrareview.integerConfigInvalid", &[("key", key)]),
            })
        })
        .transpose()
        .map(|value| value.unwrap_or(0))
}

fn looks_like_sha(value: &str) -> bool {
    (7..=64).contains(&value.len()) && value.chars().all(|ch| ch.is_ascii_hexdigit())
}

fn render_gate(gate: &UltrareviewGate) -> String {
    match gate {
        UltrareviewGate::Proceed { billing_note } if billing_note.is_empty() => {
            "proceed".to_string()
        }
        UltrareviewGate::Proceed { billing_note } => format!("proceed:{billing_note}"),
        UltrareviewGate::NotEnabled => "not-enabled".to_string(),
        UltrareviewGate::LowBalance { available } => format!("low-balance:{available:.2}"),
        UltrareviewGate::NeedsConfirm => "needs-confirm".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn context_ready_for_branch() -> CliContext {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("ultrareview.quotaKnown".to_string(), "false".to_string());
        context.config.insert(
            "ultrareview.mergeBaseSha".to_string(),
            "abcdef1234567890".to_string(),
        );
        context
    }

    fn render_ultrareview_fail_closed_plan_text(
        context: &CliContext,
        args: Option<&str>,
    ) -> String {
        let error = render_ultrareview(context, args).unwrap_err();
        let output = error.to_string();
        assert!(output.contains("ultrareview: remote launch plan"));
        assert!(
            output.contains("blocked=remote ultrareview launch requires product teleport runtime")
        );
        output
    }

    #[test]
    fn ultrareview_blocks_when_extra_usage_not_enabled_like_ts() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("ultrareview.quotaKnown".to_string(), "true".to_string());
        context
            .config
            .insert("ultrareview.reviewsRemaining".to_string(), "0".to_string());

        let output = render_ultrareview(&context, None).unwrap();

        assert!(output.contains("gate=not-enabled"));
        assert!(output.contains("Free ultrareviews used"));
        assert!(output.contains("executes_remote_launch=false"));
        assert!(output.contains("mode=<blocked>"));
    }

    #[test]
    fn ultrareview_blocks_low_balance_like_ts() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("ultrareview.quotaKnown".to_string(), "true".to_string());
        context
            .config
            .insert("ultrareview.reviewsRemaining".to_string(), "0".to_string());
        context.config.insert(
            "ultrareview.extraUsageEnabled".to_string(),
            "true".to_string(),
        );
        context.config.insert(
            "ultrareview.availableBalance".to_string(),
            "9.50".to_string(),
        );

        let output = render_ultrareview(&context, None).unwrap();

        assert!(output.contains("gate=low-balance:9.50"));
        assert!(output.contains("$9.50 available, $10 minimum"));
    }

    #[test]
    fn ultrareview_requires_confirmation_before_extra_usage_launch() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("ultrareview.quotaKnown".to_string(), "true".to_string());
        context
            .config
            .insert("ultrareview.reviewsRemaining".to_string(), "0".to_string());
        context.config.insert(
            "ultrareview.extraUsageEnabled".to_string(),
            "true".to_string(),
        );
        context
            .config
            .insert("ultrareview.availableBalance".to_string(), "12".to_string());

        let output = render_ultrareview(&context, None).unwrap();

        assert!(output.contains("gate=needs-confirm"));
        assert!(output.contains("Extra Usage confirmation is required"));
        assert!(output.contains("dialog_title=Ultrareview billing"));
        assert!(output.contains("Your free ultrareviews for this organization are used"));
    }

    #[test]
    fn ultrareview_plan_ignores_no_remote_environment_precondition_like_ts() {
        let mut context = context_ready_for_branch();
        context.config.insert(
            "ultrareview.preconditionErrors".to_string(),
            "no_remote_environment".to_string(),
        );

        let output = render_ultrareview_fail_closed_plan_text(&context, None);

        assert!(output.contains("mode=branch"));
        assert!(output.contains("command=/ultrareview"));
        assert!(output.contains("runtime.teleport.use_bundle=true"));
        assert!(!output.contains("analytics_precondition_errors="));
    }

    #[test]
    fn ultrareview_plan_blocks_remote_preconditions_before_teleport_shape_like_ts() {
        let mut context = context_ready_for_branch();
        context.config.insert(
            "ultrareview.preconditionErrors".to_string(),
            "no_remote_environment,not_logged_in,github_app_not_installed".to_string(),
        );

        let output = render_ultrareview(&context, Some("42")).unwrap();

        assert!(output.contains("mode=<blocked>"));
        assert!(
            output.contains(
                "Ultrareview cannot launch because the remote review prerequisites failed:"
            )
        );
        assert!(output.contains("Please run /login and sign in with your Poem.ai account"));
        assert!(output.contains("The Poem GitHub app must be installed"));
        assert!(
            output.contains("analytics_precondition_errors=not_logged_in,github_app_not_installed")
        );
        assert!(!output.contains("command=/ultrareview 42"));
        assert!(!output.contains("runtime.teleport."));
        assert!(!output.contains("env.BUGHUNTER_PR_NUMBER"));
    }

    #[test]
    fn ultrareview_branch_plan_matches_remote_review_env_shape() {
        let context = context_ready_for_branch();

        let output = render_ultrareview_fail_closed_plan_text(&context, None);

        assert!(output.contains("environment_id=env_011111111111111111111113"));
        assert!(output.contains("command=/ultrareview"));
        assert!(output.contains("target=main"));
        assert!(output.contains("remote_description=ultrareview: main"));
        assert!(output.contains("mode=branch"));
        assert!(output.contains("use_bundle=true"));
        assert!(!output.contains("branch_name="));
        assert!(output.contains("env.BUGHUNTER_BASE_BRANCH=abcdef1234567890"));
        assert!(output.contains("env.BUGHUNTER_DRY_RUN=1"));
        assert!(output.contains("env.BUGHUNTER_FLEET_SIZE=5"));
        assert!(output.contains("runtime.teleport.initial_message=null"));
        assert!(output.contains("runtime.teleport.description=ultrareview: main"));
        assert!(output.contains("runtime.teleport.use_bundle=true"));
        assert!(output.contains("runtime.teleport.environment_id=env_011111111111111111111113"));
        assert!(output.contains("runtime.teleport.env.BUGHUNTER_BASE_BRANCH=abcdef1234567890"));
        assert!(output.contains("runtime.registration.remote_task_type=ultrareview"));
        assert!(output.contains("runtime.registration.session_id=<teleportToRemote session.id>"));
        assert!(
            output.contains("runtime.registration.session_title=<teleportToRemote session.title>")
        );
        assert!(output.contains("runtime.registration.command=/ultrareview"));
        assert!(output.contains("runtime.registration.is_remote_review=true"));
        assert!(
            output.contains("blocked=remote ultrareview launch requires product teleport runtime")
        );
    }

    #[test]
    fn ultrareview_branch_mode_uses_real_git_merge_base_like_ts() {
        let root = temp_root("poem-cli-ultrareview-branch");
        init_repo_with_main_and_feature(&root);
        fs::write(
            root.join("app.rs"),
            "fn main() { println!(\"changed\"); }\n",
        )
        .unwrap();
        git(root.as_path(), &["add", "app.rs"]);
        git(root.as_path(), &["commit", "-m", "feature change"]);

        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context
            .config
            .insert("ultrareview.quotaKnown".to_string(), "false".to_string());
        context
            .config
            .insert("ultrareview.baseBranch".to_string(), "main".to_string());

        let output = render_ultrareview_fail_closed_plan_text(&context, None);

        assert!(output.contains("mode=branch"));
        assert!(output.contains("env.BUGHUNTER_BASE_BRANCH="));
        assert!(!output.contains("env.BUGHUNTER_BASE_BRANCH=abcdef1234567890"));
        assert!(output.contains("use_bundle=true"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn ultrareview_branch_mode_uses_origin_head_default_branch_like_ts() {
        let root = temp_root("poem-cli-ultrareview-origin-head");
        init_repo_with_base_and_feature(&root, "trunk");
        let trunk_sha = git_stdout(root.as_path(), &["rev-parse", "trunk"]);
        git(
            root.as_path(),
            &["update-ref", "refs/remotes/origin/trunk", &trunk_sha],
        );
        git(
            root.as_path(),
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/trunk",
            ],
        );
        fs::write(
            root.join("app.rs"),
            "fn main() { println!(\"trunk change\"); }\n",
        )
        .unwrap();
        git(root.as_path(), &["add", "app.rs"]);
        git(root.as_path(), &["commit", "-m", "feature change"]);

        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context
            .config
            .insert("ultrareview.quotaKnown".to_string(), "false".to_string());

        let output = render_ultrareview_fail_closed_plan_text(&context, None);

        assert!(output.contains("mode=branch"));
        assert!(output.contains("base_branch=trunk"));
        assert!(output.contains("use_bundle=true"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn ultrareview_branch_mode_falls_back_to_origin_master_like_ts() {
        let root = temp_root("poem-cli-ultrareview-origin-master");
        init_repo_with_base_and_feature(&root, "master");
        let master_sha = git_stdout(root.as_path(), &["rev-parse", "master"]);
        git(
            root.as_path(),
            &["update-ref", "refs/remotes/origin/master", &master_sha],
        );
        fs::write(
            root.join("app.rs"),
            "fn main() { println!(\"master change\"); }\n",
        )
        .unwrap();
        git(root.as_path(), &["add", "app.rs"]);
        git(root.as_path(), &["commit", "-m", "feature change"]);

        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context
            .config
            .insert("ultrareview.quotaKnown".to_string(), "false".to_string());

        let output = render_ultrareview_fail_closed_plan_text(&context, None);

        assert!(output.contains("mode=branch"));
        assert!(output.contains("base_branch=master"));
        assert!(output.contains("use_bundle=true"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn ultrareview_branch_mode_rejects_empty_real_git_diff_like_ts() {
        let root = temp_root("poem-cli-ultrareview-empty");
        init_repo_with_main_and_feature(&root);

        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context
            .config
            .insert("ultrareview.quotaKnown".to_string(), "false".to_string());
        context
            .config
            .insert("ultrareview.baseBranch".to_string(), "main".to_string());

        let error = render_ultrareview(&context, None).unwrap_err();

        assert!(
            error
                .to_string()
                .contains("No changes against fork point main")
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn ultrareview_branch_mode_reports_missing_real_git_merge_base_like_ts() {
        let root = temp_root("poem-cli-ultrareview-missing-base");
        init_repo_with_main_and_feature(&root);

        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context
            .config
            .insert("ultrareview.quotaKnown".to_string(), "false".to_string());
        context.config.insert(
            "ultrareview.baseBranch".to_string(),
            "missing-branch".to_string(),
        );

        let error = render_ultrareview(&context, None).unwrap_err();

        assert!(
            error
                .to_string()
                .contains("Could not find merge base for missing-branch")
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn ultrareview_pr_plan_matches_remote_review_env_shape() {
        let mut context = context_ready_for_branch();
        context.config.insert(
            "ultrareview.repository".to_string(),
            "poem/poem".to_string(),
        );

        let output = render_ultrareview_fail_closed_plan_text(&context, Some("123"));

        assert!(output.contains("command=/ultrareview 123"));
        assert!(output.contains("target=poem/poem#123"));
        assert!(output.contains("remote_description=ultrareview: poem/poem#123"));
        assert!(output.contains("branch_name=refs/pull/123/head"));
        assert!(output.contains("mode=pr"));
        assert!(output.contains("use_bundle=false"));
        assert!(output.contains("env.BUGHUNTER_PR_NUMBER=123"));
        assert!(output.contains("env.BUGHUNTER_REPOSITORY=poem/poem"));
        assert!(output.contains("runtime.teleport.initial_message=null"));
        assert!(output.contains("runtime.teleport.description=ultrareview: poem/poem#123"));
        assert!(output.contains("runtime.teleport.branch_name=refs/pull/123/head"));
        assert!(output.contains("runtime.teleport.use_bundle=false"));
        assert!(output.contains("runtime.teleport.environment_id=env_011111111111111111111113"));
        assert!(output.contains("runtime.teleport.env.BUGHUNTER_PR_NUMBER=123"));
        assert!(output.contains("runtime.teleport.env.BUGHUNTER_REPOSITORY=poem/poem"));
        assert!(output.contains("runtime.registration.remote_task_type=ultrareview"));
        assert!(output.contains("runtime.registration.command=/ultrareview 123"));
        assert!(output.contains("runtime.registration.is_remote_review=true"));
    }

    #[test]
    fn ultrareview_pr_mode_detects_github_https_origin_like_ts() {
        let root = temp_root("poem-cli-ultrareview-pr-https");
        init_repo_with_main_and_feature(&root);
        git(
            root.as_path(),
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/owner/repo.git",
            ],
        );

        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context
            .config
            .insert("ultrareview.quotaKnown".to_string(), "false".to_string());

        let output = render_ultrareview_fail_closed_plan_text(&context, Some("123"));

        assert!(output.contains("command=/ultrareview 123"));
        assert!(output.contains("target=owner/repo#123"));
        assert!(output.contains("remote_description=ultrareview: owner/repo#123"));
        assert!(output.contains("branch_name=refs/pull/123/head"));
        assert!(output.contains("mode=pr"));
        assert!(output.contains("use_bundle=false"));
        assert!(output.contains("env.BUGHUNTER_PR_NUMBER=123"));
        assert!(output.contains("env.BUGHUNTER_REPOSITORY=owner/repo"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn ultrareview_pr_mode_detects_github_ssh_origin_like_ts() {
        let root = temp_root("poem-cli-ultrareview-pr-ssh");
        init_repo_with_main_and_feature(&root);
        git(
            root.as_path(),
            &["remote", "add", "origin", "git@github.com:owner/repo.git"],
        );

        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context
            .config
            .insert("ultrareview.quotaKnown".to_string(), "false".to_string());

        let output = render_ultrareview_fail_closed_plan_text(&context, Some("456"));

        assert!(output.contains("target=owner/repo#456"));
        assert!(output.contains("env.BUGHUNTER_REPOSITORY=owner/repo"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn ultrareview_pr_mode_non_github_origin_uses_null_fallback_like_ts() {
        let root = temp_root("poem-cli-ultrareview-pr-ghe");
        init_repo_with_main_and_feature(&root);
        git(
            root.as_path(),
            &[
                "remote",
                "add",
                "origin",
                "https://ghe.example.com/owner/repo.git",
            ],
        );

        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context
            .config
            .insert("ultrareview.quotaKnown".to_string(), "false".to_string());

        let output = render_ultrareview(&context, Some("123")).unwrap();

        assert!(output.contains("mode=<blocked>"));
        assert!(output.contains("Check that this is a GitHub repo and try again."));
        assert!(!output.contains("env.BUGHUNTER_REPOSITORY"));
        assert!(!output.contains("runtime.teleport."));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn ultrareview_pr_mode_missing_origin_uses_null_fallback_like_ts() {
        let root = temp_root("poem-cli-ultrareview-pr-no-origin");
        init_repo_with_main_and_feature(&root);

        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context
            .config
            .insert("ultrareview.quotaKnown".to_string(), "false".to_string());

        let output = render_ultrareview(&context, Some("123")).unwrap();

        assert!(output.contains("mode=<blocked>"));
        assert!(output.contains("Check that this is a GitHub repo and try again."));
        assert!(!output.contains("command=/ultrareview 123"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn ultrareview_branch_rejects_missing_merge_base_like_ts() {
        // 用一个没有 main 分支的临时仓库：否则结果取决于运行测试的仓库有没有 main。
        let root = temp_root("poem-cli-ultrareview-no-base");
        init_repo_with_base_and_feature(&root, "trunk");
        let context = CliContext::snapshot().with_workspace_root(root.clone());
        let error = render_ultrareview(&context, None).unwrap_err();
        assert!(error.to_string().contains("Could not find merge base"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn ultrareview_common_env_uses_safe_bounds_like_ts() {
        let mut context = context_ready_for_branch();
        context
            .config
            .insert("ultrareview.fleetSize".to_string(), "99".to_string());
        context.config.insert(
            "ultrareview.maxDurationMinutes".to_string(),
            "24".to_string(),
        );
        context.config.insert(
            "ultrareview.totalWallclockMinutes".to_string(),
            "99".to_string(),
        );

        let output = render_ultrareview_fail_closed_plan_text(&context, None);

        assert!(output.contains("env.BUGHUNTER_FLEET_SIZE=5"));
        assert!(output.contains("env.BUGHUNTER_MAX_DURATION=24"));
        assert!(output.contains("env.BUGHUNTER_TOTAL_WALLCLOCK=22"));
    }

    #[test]
    fn ultrareview_common_env_passes_dev_bundle_like_ts() {
        let previous = std::env::var("BUGHUNTER_DEV_BUNDLE_B64").ok();
        unsafe {
            std::env::set_var("BUGHUNTER_DEV_BUNDLE_B64", "bundle");
        }
        let context = context_ready_for_branch();
        let output = render_ultrareview_fail_closed_plan_text(&context, None);
        unsafe {
            if let Some(previous) = previous {
                std::env::set_var("BUGHUNTER_DEV_BUNDLE_B64", previous);
            } else {
                std::env::remove_var("BUGHUNTER_DEV_BUNDLE_B64");
            }
        }
        assert!(output.contains("env.BUGHUNTER_DEV_BUNDLE_B64=bundle"));
    }

    #[test]
    fn ultrareview_overage_dialog_initial_plan_matches_ts_ui() {
        let dialog = UltrareviewOverageDialogPlan::initial_like_ts();

        assert_eq!(dialog.title, "Ultrareview billing");
        assert_eq!(
            dialog.body,
            "Your free ultrareviews for this organization are used. Further reviews bill as Extra Usage (pay-per-use)."
        );
        assert!(!dialog.is_launching);
        assert_eq!(dialog.launching_label, "Launching…");
        assert_eq!(
            dialog.options,
            vec![
                UltrareviewOverageOption {
                    label: "Proceed with Extra Usage billing",
                    choice: UltrareviewOverageChoice::Proceed,
                },
                UltrareviewOverageOption {
                    label: "Cancel",
                    choice: UltrareviewOverageChoice::Cancel,
                },
            ]
        );
    }

    #[test]
    fn ultrareview_overage_dialog_transitions_match_ts_handlers() {
        let mut dialog = UltrareviewOverageDialogPlan::initial_like_ts();

        let proceed = dialog.apply_event_like_ts(UltrareviewOverageDialogEvent::SelectProceed);
        assert!(dialog.is_launching);
        assert_eq!(
            proceed,
            UltrareviewOverageDialogEffect {
                abort_launch: false,
                call_proceed: true,
                call_cancel: false,
                cancelled_message: None,
            }
        );

        let rejected = dialog.apply_event_like_ts(UltrareviewOverageDialogEvent::LaunchRejected);
        assert!(!dialog.is_launching);
        assert_eq!(
            rejected,
            UltrareviewOverageDialogEffect {
                abort_launch: false,
                call_proceed: false,
                call_cancel: false,
                cancelled_message: None,
            }
        );

        let cancelled = dialog.apply_event_like_ts(UltrareviewOverageDialogEvent::DialogCancel);
        assert_eq!(
            cancelled,
            UltrareviewOverageDialogEffect {
                abort_launch: true,
                call_proceed: false,
                call_cancel: true,
                cancelled_message: Some("Ultrareview cancelled."),
            }
        );
    }

    #[test]
    fn ultrareview_preconditions_ignore_no_remote_environment_like_ts() {
        let decision = decide_ultrareview_preconditions_like_ts(&[
            UltrareviewRemotePreconditionLikeTs::NoRemoteEnvironment,
        ]);

        assert_eq!(
            decision,
            UltrareviewRemotePreconditionDecisionLikeTs::Continue
        );
    }

    #[test]
    fn ultrareview_preconditions_return_visible_blockers_like_ts() {
        let decision = decide_ultrareview_preconditions_like_ts(&[
            UltrareviewRemotePreconditionLikeTs::NoRemoteEnvironment,
            UltrareviewRemotePreconditionLikeTs::NotLoggedIn,
            UltrareviewRemotePreconditionLikeTs::GithubAppNotInstalled,
        ]);

        assert_eq!(
            decision,
            UltrareviewRemotePreconditionDecisionLikeTs::UserVisibleFailure {
                analytics_precondition_errors: "not_logged_in,github_app_not_installed".to_string(),
                message: concat!(
                    "Ultrareview cannot launch because the remote review prerequisites failed:\n",
                    "Please run /login and sign in with your Poem.ai account (not Console).\n",
                    "The Poem GitHub app must be installed on this repository first.\n",
                    "https://github.com/apps/poem/installations/new"
                )
                .to_string(),
            }
        );
    }

    #[test]
    fn ultrareview_launch_done_matches_ts_abort_result_and_null_fallback() {
        assert_eq!(
            plan_ultrareview_launch_done_like_ts(Some("launched"), true),
            None
        );
        assert_eq!(
            plan_ultrareview_launch_done_like_ts(Some("launched"), false),
            Some(UltrareviewLaunchOutcomeLikeTs::ContentBlocks {
                text: "launched".to_string(),
                should_query: true,
            })
        );
        assert_eq!(
            plan_ultrareview_launch_done_like_ts(None, false),
            Some(UltrareviewLaunchOutcomeLikeTs::NullFallback {
                system_message: "Ultrareview failed to launch the remote session. Check that this is a GitHub repo and try again.".to_string(),
            })
        );
    }

    #[test]
    fn ultrareview_launch_failures_match_ts_pr_and_branch_paths() {
        assert_eq!(
            plan_ultrareview_pr_repository_failure_like_ts(),
            UltrareviewLaunchOutcomeLikeTs::NullFallback {
                system_message: "Ultrareview failed to launch the remote session. Check that this is a GitHub repo and try again.".to_string(),
            }
        );
        assert_eq!(
            plan_ultrareview_branch_teleport_failure_like_ts(),
            UltrareviewLaunchOutcomeLikeTs::ContentBlocks {
                text: "Repository is too large to bundle for remote review. Try /review for a local review instead.".to_string(),
                should_query: true,
            }
        );
        assert_eq!(
            plan_ultrareview_missing_merge_base_like_ts("main"),
            UltrareviewLaunchOutcomeLikeTs::ContentBlocks {
                text: "Could not find merge base for main".to_string(),
                should_query: true,
            }
        );
        assert_eq!(
            plan_ultrareview_empty_diff_like_ts("main"),
            UltrareviewLaunchOutcomeLikeTs::ContentBlocks {
                text: "No changes against fork point main".to_string(),
                should_query: true,
            }
        );
    }

    #[test]
    fn ultrareview_remote_success_plans_registration_and_message_like_ts() {
        let plan = plan_ultrareview_remote_success_like_ts(
            "sess-123",
            "/ultrareview 42",
            "poem/poem#42",
            " This review bills as Extra Usage.",
            None,
        );

        assert_eq!(plan.remote_task_type, "ultrareview");
        assert_eq!(plan.command, "/ultrareview 42");
        assert!(plan.is_remote_review);
        assert_eq!(plan.session_url, "https://poem.ai/code/sess-123");
        assert_eq!(
            plan.content_text,
            "Ultrareview launched for poem/poem#42. Open the remote session: https://poem.ai/code/sess-123 This review bills as Extra Usage."
        );
    }

    #[derive(Debug)]
    struct RecordingUltrareviewTeleportRuntime {
        session: Option<UltrareviewRemoteSessionLikeTs>,
        requests: std::sync::Mutex<Vec<UltrareviewTeleportRequestPlanLikeTs>>,
    }

    impl RecordingUltrareviewTeleportRuntime {
        fn new(session: Option<UltrareviewRemoteSessionLikeTs>) -> Self {
            Self {
                session,
                requests: std::sync::Mutex::new(Vec::new()),
            }
        }
    }

    impl UltrareviewTeleportRuntimeLikeTs for RecordingUltrareviewTeleportRuntime {
        fn teleport(
            &self,
            request: &UltrareviewTeleportRequestPlanLikeTs,
        ) -> Result<Option<UltrareviewRemoteSessionLikeTs>, CliError> {
            self.requests.lock().unwrap().push(request.clone());
            Ok(self.session.clone())
        }
    }

    #[test]
    fn ultrareview_remote_runtime_executes_teleport_register_and_success_message_like_ts() {
        let mut context = context_ready_for_branch();
        context.config.insert(
            "ultrareview.repository".to_string(),
            "poem/poem".to_string(),
        );
        context
            .config
            .insert("ultrareview.quotaKnown".to_string(), "true".to_string());
        context
            .config
            .insert("ultrareview.reviewsRemaining".to_string(), "0".to_string());
        context.config.insert(
            "ultrareview.extraUsageEnabled".to_string(),
            "true".to_string(),
        );
        context
            .config
            .insert("ultrareview.availableBalance".to_string(), "12".to_string());
        context.config.insert(
            "ultrareview.overageConfirmed".to_string(),
            "true".to_string(),
        );

        let plan = UltrareviewPlan::from_context(&context, Some("42")).unwrap();
        let runtime =
            RecordingUltrareviewTeleportRuntime::new(Some(UltrareviewRemoteSessionLikeTs {
                id: "cse_abc".to_string(),
                title: "Remote review".to_string(),
            }));

        let execution = execute_ultrareview_remote_runtime_like_ts(&plan, &runtime, None)
            .unwrap()
            .unwrap();

        assert_eq!(runtime.requests.lock().unwrap().len(), 1);
        assert_eq!(execution.teleport_request.initial_message, None);
        assert_eq!(
            execution.teleport_request.description,
            "ultrareview: poem/poem#42"
        );
        assert_eq!(
            execution.teleport_request.branch_name.as_deref(),
            Some("refs/pull/42/head")
        );
        assert!(!execution.teleport_request.use_bundle);
        assert!(
            execution
                .teleport_request
                .environment_variables
                .contains(&("BUGHUNTER_PR_NUMBER".to_string(), "42".to_string()))
        );
        assert!(
            execution
                .teleport_request
                .environment_variables
                .contains(&("BUGHUNTER_REPOSITORY".to_string(), "poem/poem".to_string()))
        );

        let registration = execution.registration.unwrap();
        assert_eq!(registration.remote_task_type, "ultrareview");
        assert_eq!(registration.session_id, "cse_abc");
        assert_eq!(registration.session_title, "Remote review");
        assert_eq!(registration.command, "/ultrareview 42");
        assert!(registration.is_remote_review);
        assert_eq!(
            execution.outcome,
            UltrareviewLaunchOutcomeLikeTs::ContentBlocks {
                text: "Ultrareview launched for poem/poem#42. Open the remote session: https://poem.ai/code/session_abc This review bills as Extra Usage.".to_string(),
                should_query: true,
            }
        );
    }

    #[test]
    fn ultrareview_remote_runtime_null_session_matches_ts_branch_and_pr_fallbacks() {
        let branch_plan = UltrareviewPlan::from_context(&context_ready_for_branch(), None).unwrap();
        let branch_runtime = RecordingUltrareviewTeleportRuntime::new(None);
        let branch_execution =
            execute_ultrareview_remote_runtime_like_ts(&branch_plan, &branch_runtime, None)
                .unwrap()
                .unwrap();
        assert!(branch_execution.teleport_request.use_bundle);
        assert_eq!(branch_execution.registration, None);
        assert_eq!(
            branch_execution.outcome,
            UltrareviewLaunchOutcomeLikeTs::ContentBlocks {
                text: "Repository is too large to bundle for remote review. Try /review for a local review instead.".to_string(),
                should_query: true,
            }
        );

        let mut pr_context = context_ready_for_branch();
        pr_context.config.insert(
            "ultrareview.repository".to_string(),
            "poem/poem".to_string(),
        );
        let pr_plan = UltrareviewPlan::from_context(&pr_context, Some("42")).unwrap();
        let pr_runtime = RecordingUltrareviewTeleportRuntime::new(None);
        let pr_execution = execute_ultrareview_remote_runtime_like_ts(&pr_plan, &pr_runtime, None)
            .unwrap()
            .unwrap();
        assert!(!pr_execution.teleport_request.use_bundle);
        assert_eq!(pr_execution.registration, None);
        assert_eq!(
            pr_execution.outcome,
            UltrareviewLaunchOutcomeLikeTs::NullFallback {
                system_message: "Ultrareview failed to launch the remote session. Check that this is a GitHub repo and try again.".to_string(),
            }
        );
    }

    #[test]
    fn ultrareview_remote_runtime_skips_blocked_plan_like_ts() {
        let mut context = context_ready_for_branch();
        context
            .config
            .insert("ultrareview.quotaKnown".to_string(), "true".to_string());
        context
            .config
            .insert("ultrareview.reviewsRemaining".to_string(), "0".to_string());
        let plan = UltrareviewPlan::from_context(&context, None).unwrap();
        let runtime =
            RecordingUltrareviewTeleportRuntime::new(Some(UltrareviewRemoteSessionLikeTs {
                id: "session-blocked".to_string(),
                title: "Blocked".to_string(),
            }));

        let execution = execute_ultrareview_remote_runtime_like_ts(&plan, &runtime, None).unwrap();

        assert_eq!(execution, None);
        assert!(runtime.requests.lock().unwrap().is_empty());
    }

    #[test]
    fn ultrareview_pr_runtime_request_matches_ts_teleport_and_registration_shape() {
        let mut context = context_ready_for_branch();
        context.config.insert(
            "ultrareview.repository".to_string(),
            "poem/poem".to_string(),
        );
        let plan = UltrareviewPlan::from_context(&context, Some("42")).unwrap();

        let runtime =
            plan_ultrareview_remote_runtime_like_ts(&plan, "session-42", "Remote review").unwrap();

        assert_eq!(runtime.teleport_request.initial_message, None);
        assert_eq!(
            runtime.teleport_request.description,
            "ultrareview: poem/poem#42"
        );
        assert_eq!(
            runtime.teleport_request.branch_name.as_deref(),
            Some("refs/pull/42/head")
        );
        assert!(!runtime.teleport_request.use_bundle);
        assert_eq!(
            runtime.teleport_request.environment_id,
            "env_011111111111111111111113"
        );
        assert!(
            runtime
                .teleport_request
                .environment_variables
                .contains(&("BUGHUNTER_PR_NUMBER".to_string(), "42".to_string()))
        );
        assert!(
            runtime
                .teleport_request
                .environment_variables
                .contains(&("BUGHUNTER_REPOSITORY".to_string(), "poem/poem".to_string()))
        );
        assert_eq!(runtime.registration.remote_task_type, "ultrareview");
        assert_eq!(runtime.registration.session_id, "session-42");
        assert_eq!(runtime.registration.session_title, "Remote review");
        assert_eq!(runtime.registration.command, "/ultrareview 42");
        assert!(runtime.registration.is_remote_review);
    }

    #[test]
    fn ultrareview_branch_runtime_request_matches_ts_bundle_shape() {
        let context = context_ready_for_branch();
        let plan = UltrareviewPlan::from_context(&context, None).unwrap();

        let runtime =
            plan_ultrareview_remote_runtime_like_ts(&plan, "session-branch", "Branch review")
                .unwrap();

        assert_eq!(runtime.teleport_request.initial_message, None);
        assert_eq!(runtime.teleport_request.description, "ultrareview: main");
        assert_eq!(runtime.teleport_request.branch_name, None);
        assert!(runtime.teleport_request.use_bundle);
        assert_eq!(
            runtime.teleport_request.environment_id,
            "env_011111111111111111111113"
        );
        assert!(runtime.teleport_request.environment_variables.contains(&(
            "BUGHUNTER_BASE_BRANCH".to_string(),
            "abcdef1234567890".to_string()
        )));
        assert_eq!(runtime.registration.remote_task_type, "ultrareview");
        assert_eq!(runtime.registration.session_id, "session-branch");
        assert_eq!(runtime.registration.session_title, "Branch review");
        assert_eq!(runtime.registration.command, "/ultrareview");
        assert!(runtime.registration.is_remote_review);
    }

    #[test]
    fn ultrareview_remote_session_url_matches_ts_product_helpers() {
        assert_eq!(
            to_ultrareview_compat_session_id_like_ts("cse_abc"),
            "session_abc"
        );
        assert_eq!(
            to_ultrareview_compat_session_id_like_ts("session_abc"),
            "session_abc"
        );
        assert_eq!(
            get_ultrareview_remote_task_session_url_like_ts("cse_abc", None),
            "https://poem.ai/code/session_abc"
        );
        assert_eq!(
            get_ultrareview_remote_task_session_url_like_ts("session_staging_abc", None),
            "https://poem-ai.staging.ant.dev/code/session_staging_abc"
        );
        assert_eq!(
            get_ultrareview_remote_task_session_url_like_ts(
                "session_abc",
                Some("https://ingress.staging.example"),
            ),
            "https://poem-ai.staging.ant.dev/code/session_abc"
        );
        assert_eq!(
            get_ultrareview_remote_task_session_url_like_ts("session_local_abc", None),
            "http://localhost:4000/code/session_local_abc"
        );
        assert_eq!(
            get_ultrareview_remote_task_session_url_like_ts(
                "session_abc",
                Some("http://localhost:8787"),
            ),
            "http://localhost:4000/code/session_abc"
        );
    }

    fn init_repo_with_main_and_feature(root: &Path) {
        init_repo_with_base_and_feature(root, "main");
    }

    fn init_repo_with_base_and_feature(root: &Path, base_branch: &str) {
        fs::create_dir_all(root).unwrap();
        git(root, &["init", "-b", base_branch]);
        git(root, &["config", "user.email", "test@example.invalid"]);
        git(root, &["config", "user.name", "Test User"]);
        fs::write(root.join("app.rs"), "fn main() {}\n").unwrap();
        git(root, &["add", "app.rs"]);
        git(root, &["commit", "-m", "initial"]);
        git(root, &["checkout", "-b", "feature"]);
    }

    fn git(root: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn git_stdout(root: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn temp_root(prefix: &str) -> std::path::PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("{prefix}-{nonce}"))
    }
}
