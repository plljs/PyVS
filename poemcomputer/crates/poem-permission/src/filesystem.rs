//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：filesystem.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 文件系统权限纯判断。
//!
//! 对齐 TS `utils/permissions/filesystem.ts` 中不依赖真实运行时的安全判断：
//! 危险路径、Windows 绕过模式、auto-edit safety check 和工作目录包含关系。

use crate::mode::PermissionMode;
use crate::path_validation::contains_vulnerable_unc_path;
use crate::updates::{
    PermissionUpdate, PermissionUpdateDestination, ToolPermissionContext,
    create_read_rule_suggestion,
};
use std::path::{Component, Path, PathBuf};

/// 需要禁止自动编辑的敏感文件。
pub const DANGEROUS_FILES: &[&str] = &[
    ".gitconfig",
    ".gitmodules",
    ".bashrc",
    ".bash_profile",
    ".zshrc",
    ".zprofile",
    ".profile",
    ".ripgreprc",
    ".mcp.json",
    ".poem.json",
];

/// 需要禁止自动编辑的敏感目录。
pub const DANGEROUS_DIRECTORIES: &[&str] = &[".git", ".vscode", ".idea", ".poem"];

/// 平台类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionPlatform {
    /// Windows。
    Windows,
    /// WSL。
    Wsl,
    /// 其他平台。
    Other,
}

impl PermissionPlatform {
    /// 当前编译目标平台。
    pub fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Other
        }
    }
}

/// auto-edit 路径安全检查结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoEditPathSafety {
    /// 安全。
    Safe,
    /// 不安全。
    Unsafe {
        /// 用户可见消息。
        message: String,
        /// 是否允许 classifier 审批。
        classifier_approvable: bool,
    },
}

/// 纯路径内部写入判断结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InternalPathPermission {
    /// 允许，携带 TS `decisionReason.reason` 等价说明。
    Allow { reason: &'static str },
    /// 继续走普通权限检查。
    Passthrough,
}

/// `check_readable_internal_path` 的纯路径上下文。
///
/// TS 版本从 session/runtime 单例读取这些目录；Rust 权限 crate 保持无副作用，
/// 由调用方在拥有相应上下文时传入。所有目录均按“路径等于目录或位于目录下”
/// 判断，避免 `/tool-results-evil` 这类前缀绕过。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadableInternalPathContext {
    /// 当前 session memory 目录。
    pub session_memory_dir: Option<String>,
    /// 当前项目在 `~/.poem/projects/{sanitized-cwd}` 下的目录。
    pub project_dir: Option<String>,
    /// 当前 session plan 文件或 plan 目录。
    pub session_plan_path: Option<String>,
    /// 持久化 tool results 目录。
    pub tool_results_dir: Option<String>,
    /// 当前 session scratchpad 目录。
    pub scratchpad_dir: Option<String>,
    /// 当前项目 temp 根目录。
    pub project_temp_dir: Option<String>,
    /// agent memory 目录。
    pub agent_memory_dir: Option<String>,
    /// 自动 memory 目录。
    pub auto_memory_dir: Option<String>,
    /// `~/.poem/tasks` 目录。
    pub tasks_dir: Option<String>,
    /// `~/.poem/teams` 目录。
    pub teams_dir: Option<String>,
    /// bundled skill reference root。
    pub bundled_skills_root: Option<String>,
}

/// `check_editable_internal_path_with_context` 的纯路径上下文。
///
/// TS 版本从 session/runtime/env/config 读取这些路径；Rust 权限 crate
/// 保持纯函数，由调用方显式传入。目录字段均按“等于目录或位于目录下”
/// 判断，避免 `/scratchpad-evil`、`/agent-memory-evil` 等前缀绕过。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditableInternalPathContext {
    /// 当前工作区原始 cwd，用于项目级 `.poem/launch.json`。
    pub original_cwd: Option<String>,
    /// 当前 plans 目录。
    pub plans_dir: Option<String>,
    /// 当前 plan slug。允许 `{plans_dir}/{plan_slug}.md` 和
    /// `{plans_dir}/{plan_slug}-agent-{agentId}.md`。
    pub plan_slug: Option<String>,
    /// 当前 session plan 文件。调用方已知精确文件时可直接传入。
    pub session_plan_path: Option<String>,
    /// 当前 session scratchpad 目录。
    pub scratchpad_dir: Option<String>,
    /// 当前 template job 目录。
    pub job_dir: Option<String>,
    /// 可信 jobs 根目录。只有 `job_dir` 位于该根目录下时才启用 job carve-out。
    pub jobs_root: Option<String>,
    /// agent memory 根目录集合，例如 user/project/local/remote-local roots。
    pub agent_memory_dirs: Vec<String>,
    /// auto memory 目录。仅当没有 env override 时应由调用方传入。
    pub auto_memory_dir: Option<String>,
    /// 是否存在 auto memory env override；为 true 时禁用 auto memory 写入 carve-out。
    pub auto_memory_path_override: bool,
}

/// 文件权限建议对应的工具操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilePermissionOperation {
    /// 读取文件或目录。
    Read,
    /// 写入已有文件。
    Write,
    /// 创建新文件。
    Create,
}

impl AutoEditPathSafety {
    /// 是否安全。
    pub fn is_safe(&self) -> bool {
        matches!(self, Self::Safe)
    }
}

/// 转小写用于大小写不敏感安全比较。
pub fn normalize_case_for_comparison(path: &str) -> String {
    path.to_lowercase()
}

/// 判断路径是否指向敏感文件或敏感目录。
pub fn is_dangerous_file_path_to_auto_edit(path: &str) -> bool {
    if path.starts_with("\\\\") || path.starts_with("//") {
        return true;
    }

    let normalized = path.replace('\\', "/");
    let segments: Vec<&str> = normalized
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();

    for index in 0..segments.len() {
        let segment = normalize_case_for_comparison(segments[index]);
        for dangerous_dir in DANGEROUS_DIRECTORIES {
            if segment != normalize_case_for_comparison(dangerous_dir) {
                continue;
            }
            if *dangerous_dir == ".poem"
                && segments
                    .get(index + 1)
                    .map(|next| normalize_case_for_comparison(next) == "worktrees")
                    .unwrap_or(false)
            {
                break;
            }
            return true;
        }
    }

    segments
        .last()
        .map(|file_name| {
            let normalized_file_name = normalize_case_for_comparison(file_name);
            DANGEROUS_FILES
                .iter()
                .any(|dangerous| normalize_case_for_comparison(dangerous) == normalized_file_name)
        })
        .unwrap_or(false)
}

/// 检测可绕过安全检查的 Windows 风格可疑路径。
pub fn has_suspicious_windows_path_pattern(path: &str, platform: PermissionPlatform) -> bool {
    if matches!(
        platform,
        PermissionPlatform::Windows | PermissionPlatform::Wsl
    ) && path.chars().skip(2).any(|ch| ch == ':')
    {
        return true;
    }

    if RegexSet::short_name().is_match(path) {
        return true;
    }
    if path.starts_with("\\\\?\\")
        || path.starts_with("\\\\.\\")
        || path.starts_with("//?/")
        || path.starts_with("//./")
    {
        return true;
    }
    if path
        .chars()
        .last()
        .map(|ch| ch == '.' || ch.is_whitespace())
        .unwrap_or(false)
    {
        return true;
    }
    if RegexSet::dos_device_suffix().is_match(path) {
        return true;
    }
    if RegexSet::three_or_more_dot_component().is_match(path) {
        return true;
    }
    contains_vulnerable_unc_path(path)
}

/// 检查路径是否可以在 acceptEdits 模式下自动编辑。
pub fn check_path_safety_for_auto_edit(
    path: &str,
    paths_to_check: &[String],
    config_paths: &[String],
    platform: PermissionPlatform,
) -> AutoEditPathSafety {
    let candidates: Vec<&str> = if paths_to_check.is_empty() {
        vec![path]
    } else {
        paths_to_check.iter().map(String::as_str).collect()
    };

    for path_to_check in &candidates {
        if has_suspicious_windows_path_pattern(path_to_check, platform) {
            return AutoEditPathSafety::Unsafe {
                message: format!(
                    "Poem requested permissions to write to {path}, which contains a suspicious Windows path pattern that requires manual approval."
                ),
                classifier_approvable: false,
            };
        }
    }

    for path_to_check in &candidates {
        if is_poem_config_file_path(path_to_check, config_paths) {
            return AutoEditPathSafety::Unsafe {
                message: format!(
                    "Poem requested permissions to write to {path}, but you haven't granted it yet."
                ),
                classifier_approvable: true,
            };
        }
    }

    for path_to_check in &candidates {
        if is_dangerous_file_path_to_auto_edit(path_to_check) {
            return AutoEditPathSafety::Unsafe {
                message: format!(
                    "Poem requested permissions to edit {path} which is a sensitive file."
                ),
                classifier_approvable: true,
            };
        }
    }

    AutoEditPathSafety::Safe
}

/// 判断路径是否是 Poem 配置或命令/代理/技能目录。
pub fn is_poem_config_file_path(path: &str, config_paths: &[String]) -> bool {
    let normalized = normalize_path_for_compare(path);
    if normalized.ends_with("/.poem/settings.json")
        || normalized.ends_with("/.poem/settings.local.json")
    {
        return true;
    }

    if normalized.contains("/.poem/commands/")
        || normalized.contains("/.poem/agents/")
        || normalized.contains("/.poem/skills/")
    {
        return true;
    }

    config_paths
        .iter()
        .any(|config_path| normalize_path_for_compare(config_path) == normalized)
}

/// 判断路径是否在允许的工作目录内。
pub fn path_in_allowed_working_path(path: &str, working_paths: &[String]) -> bool {
    working_paths
        .iter()
        .any(|working_path| path_in_working_path(path, working_path))
}

/// 生成文件权限弹窗的建议更新。
///
/// 对齐 TS `generateSuggestions`：
/// - read 且路径位于 allowed working dirs 外时，建议加入 session Read 规则；
/// - write/create 在 default/plan 模式下建议切到 acceptEdits；
/// - write/create 且路径位于 allowed working dirs 外时，建议把目标目录加入 session working dirs。
///
/// `allowed_working_paths` 是调用方已知的基础工作目录；当前会话中的
/// `additional_working_directories` 会在这里合并。`precomputed_paths_to_check`
/// 对应 TS 调用方传入的 `getPathsForPermissionCheck(tool.getPath(input))` 结果。
pub fn generate_file_permission_suggestions(
    file_path: &str,
    operation: FilePermissionOperation,
    context: &ToolPermissionContext,
    allowed_working_paths: &[String],
    precomputed_paths_to_check: Option<&[String]>,
) -> Vec<PermissionUpdate> {
    let mut effective_working_paths = allowed_working_paths.to_vec();
    effective_working_paths.extend(
        context
            .additional_working_directories
            .values()
            .map(|directory| directory.path.clone()),
    );

    let paths_to_check;
    let paths_to_check = match precomputed_paths_to_check {
        Some(paths) => paths,
        None => {
            paths_to_check = get_paths_for_permission_check(file_path);
            &paths_to_check
        }
    };

    let is_outside_working_dir = !paths_to_check
        .iter()
        .any(|path| path_in_allowed_working_path(path, &effective_working_paths));

    if operation == FilePermissionOperation::Read && is_outside_working_dir {
        let dir_path = get_directory_for_path(file_path);
        return get_paths_for_permission_check(&dir_path)
            .into_iter()
            .filter_map(|dir| {
                create_read_rule_suggestion(&dir, PermissionUpdateDestination::Session)
            })
            .collect();
    }

    let should_suggest_accept_edits =
        matches!(context.mode, PermissionMode::Default | PermissionMode::Plan);

    if matches!(
        operation,
        FilePermissionOperation::Write | FilePermissionOperation::Create
    ) {
        let mut updates = Vec::new();
        if should_suggest_accept_edits {
            updates.push(PermissionUpdate::SetMode {
                mode: PermissionMode::AcceptEdits,
                destination: PermissionUpdateDestination::Session,
            });
        }

        if is_outside_working_dir {
            let dir_path = get_directory_for_path(file_path);
            updates.push(PermissionUpdate::AddDirectories {
                directories: get_paths_for_permission_check(&dir_path),
                destination: PermissionUpdateDestination::Session,
            });
        }

        return updates;
    }

    if should_suggest_accept_edits {
        vec![PermissionUpdate::SetMode {
            mode: PermissionMode::AcceptEdits,
            destination: PermissionUpdateDestination::Session,
        }]
    } else {
        Vec::new()
    }
}

/// 获取权限检查应覆盖的路径集合。
///
/// 这是 TS `getPathsForPermissionCheck` 的 Rust 纯权限版本：保留原始路径，
/// UNC 路径不触发文件系统访问；可解析路径加入 canonical 路径；不存在路径
/// 尽量解析最深存在祖先以覆盖目录符号链接逃逸场景。
pub fn get_paths_for_permission_check(input_path: &str) -> Vec<String> {
    let path = expand_tilde_logical(input_path);
    let mut paths = Vec::new();
    push_unique_path(&mut paths, normalize_logical_path(&path));

    if is_unc_path(&path) {
        return paths;
    }

    let path_buf = PathBuf::from(&path);
    if let Ok(canonical) = std::fs::canonicalize(&path_buf) {
        push_unique_path(&mut paths, path_to_logical_string(&canonical));
        return paths;
    }

    if let Some(resolved) = resolve_deepest_existing_ancestor(&path_buf) {
        push_unique_path(&mut paths, path_to_logical_string(&resolved));
    }

    paths
}

/// 获取路径对应的目录。
///
/// 已存在且是目录时返回自身；否则返回父目录。UNC 路径只做词法处理，
/// 避免权限检查阶段访问网络路径。
pub fn get_directory_for_path(path: &str) -> String {
    let expanded = expand_tilde_logical(path);
    if !is_unc_path(&expanded) {
        let path_buf = PathBuf::from(&expanded);
        if std::fs::metadata(&path_buf)
            .map(|metadata| metadata.is_dir())
            .unwrap_or(false)
        {
            return normalize_logical_path(&expanded);
        }
    }

    logical_parent(&expanded)
}

/// 检查可写入的内部路径 carve-out。
///
/// 这是 TS `checkEditableInternalPath` 的纯路径子集。运行时依赖的 plan、
/// scratchpad、job 和 memory 路径由调用方在拥有对应上下文时继续接入；这里
/// 只覆盖项目级 `.poem/launch.json`，用于桌面 preview workflow 写入。
pub fn check_editable_internal_path(path: &str, original_cwd: &str) -> InternalPathPermission {
    check_editable_internal_path_with_context(
        path,
        &EditableInternalPathContext {
            original_cwd: Some(original_cwd.to_string()),
            ..EditableInternalPathContext::default()
        },
    )
}

/// 检查无需普通文件写权限的内部可编辑路径 carve-out。
///
/// 对齐 TS `checkEditableInternalPath` 的纯路径子集。该函数不读取环境变量、
/// 不访问网络；调用方负责传入 session plan、scratchpad、job、memory 等路径。
pub fn check_editable_internal_path_with_context(
    path: &str,
    context: &EditableInternalPathContext,
) -> InternalPathPermission {
    let normalized_path = normalize_path_for_compare(path);

    if is_editable_session_plan_path(&normalized_path, context) {
        return InternalPathPermission::Allow {
            reason: "Plan files for current session are allowed for writing",
        };
    }

    if let Some(scratchpad_dir) = context.scratchpad_dir.as_deref()
        && path_is_equal_or_inside(
            &normalized_path,
            &normalize_path_for_compare(scratchpad_dir),
        )
    {
        return InternalPathPermission::Allow {
            reason: "Scratchpad files for current session are allowed for writing",
        };
    }

    if is_editable_job_path(path, context) {
        return InternalPathPermission::Allow {
            reason: "Job directory files for current job are allowed for writing",
        };
    }

    for agent_memory_dir in &context.agent_memory_dirs {
        if path_is_equal_or_inside(
            &normalized_path,
            &normalize_path_for_compare(agent_memory_dir),
        ) {
            return InternalPathPermission::Allow {
                reason: "Agent memory files are allowed for writing",
            };
        }
    }

    if !context.auto_memory_path_override
        && let Some(auto_memory_dir) = context.auto_memory_dir.as_deref()
        && path_is_equal_or_inside(
            &normalized_path,
            &normalize_path_for_compare(auto_memory_dir),
        )
    {
        return InternalPathPermission::Allow {
            reason: "auto memory files are allowed for writing",
        };
    }

    if let Some(original_cwd) = context.original_cwd.as_deref() {
        let launch_config = normalize_path_for_compare(&format!(
            "{}/.poem/launch.json",
            normalize_logical_path(original_cwd).trim_end_matches('/')
        ));

        if normalized_path == launch_config {
            return InternalPathPermission::Allow {
                reason: "Preview launch config is allowed for writing",
            };
        }
    }

    InternalPathPermission::Passthrough
}

fn is_editable_session_plan_path(
    normalized_path: &str,
    context: &EditableInternalPathContext,
) -> bool {
    if let Some(session_plan_path) = context.session_plan_path.as_deref()
        && normalized_path == normalize_path_for_compare(session_plan_path)
    {
        return true;
    }

    let (Some(plans_dir), Some(plan_slug)) =
        (context.plans_dir.as_deref(), context.plan_slug.as_deref())
    else {
        return false;
    };
    let expected_prefix = normalize_path_for_compare(&format!(
        "{}/{}",
        normalize_logical_path(plans_dir).trim_end_matches('/'),
        plan_slug
    ));
    normalized_path.starts_with(&expected_prefix) && normalized_path.ends_with(".md")
}

fn is_editable_job_path(path: &str, context: &EditableInternalPathContext) -> bool {
    let (Some(job_dir), Some(jobs_root)) =
        (context.job_dir.as_deref(), context.jobs_root.as_deref())
    else {
        return false;
    };

    let job_dir_forms = get_paths_for_permission_check(job_dir);
    let jobs_root_forms = get_paths_for_permission_check(jobs_root);
    let job_dir_is_under_jobs_root = job_dir_forms.iter().all(|job_dir_form| {
        let normalized_job_dir = normalize_path_for_compare(job_dir_form);
        jobs_root_forms.iter().any(|jobs_root_form| {
            path_is_equal_or_inside(
                &normalized_job_dir,
                &normalize_path_for_compare(jobs_root_form),
            )
        })
    });
    if !job_dir_is_under_jobs_root {
        return false;
    }

    let target_forms = get_paths_for_permission_check(path);
    target_forms.iter().all(|target_form| {
        let normalized_target = normalize_path_for_compare(target_form);
        job_dir_forms.iter().any(|job_dir_form| {
            path_is_equal_or_inside(
                &normalized_target,
                &normalize_path_for_compare(job_dir_form),
            )
        })
    })
}

/// 已弃用的兼容包装器，仅用于项目启动配置。
#[allow(dead_code)]
fn check_project_launch_config(path: &str, original_cwd: &str) -> InternalPathPermission {
    let normalized_path = normalize_path_for_compare(path);
    let launch_config = normalize_path_for_compare(&format!(
        "{}/.poem/launch.json",
        normalize_logical_path(original_cwd).trim_end_matches('/')
    ));

    if normalized_path == launch_config {
        return InternalPathPermission::Allow {
            reason: "Preview launch config is allowed for writing",
        };
    }

    InternalPathPermission::Passthrough
}

/// 检查无需普通文件读权限的内部可读路径 carve-out。
///
/// 对齐 TS `checkReadableInternalPath` 的纯路径子集。该函数不读取环境变量、不访问
/// 文件系统；调用方负责传入 session/project/tool-results/scratchpad/memory 等目录。
pub fn check_readable_internal_path(
    path: &str,
    context: &ReadableInternalPathContext,
) -> InternalPathPermission {
    let normalized_path = normalize_path_for_compare(path);

    for rule in readable_internal_rules(context) {
        if let Some(root) = rule.root
            && path_is_equal_or_inside(&normalized_path, &normalize_path_for_compare(root))
        {
            return InternalPathPermission::Allow {
                reason: rule.reason,
            };
        }
    }

    InternalPathPermission::Passthrough
}

/// 判断路径是否位于指定工作目录内。
pub fn path_in_working_path(path: &str, working_path: &str) -> bool {
    let path = normalize_path_for_compare(path);
    let working_path = normalize_path_for_compare(working_path);
    path == working_path
        || path.starts_with(&(working_path.trim_end_matches('/').to_string() + "/"))
}

/// 跨平台相对路径，输出 POSIX 分隔符。
pub fn relative_path(from: &str, to: &str) -> String {
    let from = normalize_logical_path(from);
    let to = normalize_logical_path(to);
    if to == from {
        return String::new();
    }
    let from_parts: Vec<&str> = from.split('/').filter(|part| !part.is_empty()).collect();
    let to_parts: Vec<&str> = to.split('/').filter(|part| !part.is_empty()).collect();
    let common = from_parts
        .iter()
        .zip(to_parts.iter())
        .take_while(|(left, right)| left.eq_ignore_ascii_case(right))
        .count();
    let mut parts = vec![".."; from_parts.len().saturating_sub(common)];
    parts.extend(to_parts[common..].iter().copied());
    parts.join("/")
}

/// 规范化逻辑路径，不访问真实文件系统。
pub fn normalize_logical_path(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    let absolute = replaced.starts_with('/') || has_drive_prefix(&replaced);
    let mut prefix = String::new();
    let mut rest = replaced.as_str();
    if has_drive_prefix(&replaced) {
        prefix = replaced[..2].to_lowercase();
        rest = &replaced[2..];
    }
    let mut parts = Vec::new();
    for component in rest.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                if !parts.is_empty() {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    let body = parts.join("/");
    if !prefix.is_empty() {
        if body.is_empty() {
            format!("{prefix}/")
        } else {
            format!("{prefix}/{body}")
        }
    } else if absolute {
        if body.is_empty() {
            "/".to_string()
        } else {
            format!("/{body}")
        }
    } else {
        body
    }
}

fn normalize_path_for_compare(path: &str) -> String {
    normalize_case_for_comparison(&normalize_logical_path(path))
}

struct ReadableInternalRule<'a> {
    root: Option<&'a String>,
    reason: &'static str,
}

fn readable_internal_rules(
    context: &ReadableInternalPathContext,
) -> [ReadableInternalRule<'_>; 11] {
    [
        ReadableInternalRule {
            root: context.session_memory_dir.as_ref(),
            reason: "Session memory files are allowed for reading",
        },
        ReadableInternalRule {
            root: context.project_dir.as_ref(),
            reason: "Project directory files are allowed for reading",
        },
        ReadableInternalRule {
            root: context.session_plan_path.as_ref(),
            reason: "Plan files for current session are allowed for reading",
        },
        ReadableInternalRule {
            root: context.tool_results_dir.as_ref(),
            reason: "Tool result files are allowed for reading",
        },
        ReadableInternalRule {
            root: context.scratchpad_dir.as_ref(),
            reason: "Scratchpad files for current session are allowed for reading",
        },
        ReadableInternalRule {
            root: context.project_temp_dir.as_ref(),
            reason: "Project temp directory files are allowed for reading",
        },
        ReadableInternalRule {
            root: context.agent_memory_dir.as_ref(),
            reason: "Agent memory files are allowed for reading",
        },
        ReadableInternalRule {
            root: context.auto_memory_dir.as_ref(),
            reason: "auto memory files are allowed for reading",
        },
        ReadableInternalRule {
            root: context.tasks_dir.as_ref(),
            reason: "Task files are allowed for reading",
        },
        ReadableInternalRule {
            root: context.teams_dir.as_ref(),
            reason: "Team files are allowed for reading",
        },
        ReadableInternalRule {
            root: context.bundled_skills_root.as_ref(),
            reason: "Bundled skill reference files are allowed for reading",
        },
    ]
}

fn path_is_equal_or_inside(path: &str, root: &str) -> bool {
    let root = root.trim_end_matches('/');
    path == root || path.starts_with(&(root.to_string() + "/"))
}

fn expand_tilde_logical(path: &str) -> String {
    if path == "~" {
        home_dir_string().unwrap_or_else(|| path.to_string())
    } else if let Some(rest) = path.strip_prefix("~/") {
        home_dir_string()
            .map(|home| format!("{home}/{rest}"))
            .unwrap_or_else(|| path.to_string())
    } else {
        path.to_string()
    }
}

fn home_dir_string() -> Option<String> {
    std::env::var_os("USERPROFILE")
        .or_else(|| {
            let drive = std::env::var_os("HOMEDRIVE")?;
            let path = std::env::var_os("HOMEPATH")?;
            Some(format!("{}{}", drive.to_string_lossy(), path.to_string_lossy()).into())
        })
        .or_else(|| std::env::var_os("HOME"))
        .map(|home| normalize_logical_path(&home.to_string_lossy()))
}

fn is_unc_path(path: &str) -> bool {
    path.starts_with("//") || path.starts_with("\\\\")
}

fn path_to_logical_string(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let path = raw
        .strip_prefix(r"\\?\UNC\")
        .map(|rest| format!(r"\\{rest}"))
        .or_else(|| raw.strip_prefix(r"\\?\").map(str::to_string))
        .unwrap_or_else(|| raw.to_string());
    normalize_logical_path(&path)
}

fn push_unique_path(paths: &mut Vec<String>, path: String) {
    if !paths.iter().any(|existing| existing == &path) {
        paths.push(path);
    }
}

fn resolve_deepest_existing_ancestor(path: &Path) -> Option<PathBuf> {
    let mut missing_components = Vec::new();
    let mut ancestor = path.to_path_buf();
    while !ancestor.exists() {
        let file_name = ancestor.file_name()?.to_os_string();
        missing_components.push(file_name);
        ancestor.pop();
    }

    let mut resolved = std::fs::canonicalize(&ancestor).ok()?;
    for component in missing_components.iter().rev() {
        resolved.push(component);
    }
    Some(resolved)
}

fn logical_parent(path: &str) -> String {
    let normalized = normalize_logical_path(path);
    if normalized == "/" {
        return normalized;
    }
    if normalized.len() == 3 && has_drive_prefix(&normalized) && normalized.ends_with('/') {
        return normalized;
    }

    let trimmed = normalized.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/".to_string();
    }

    let Some(index) = trimmed.rfind('/') else {
        return ".".to_string();
    };
    if index == 0 {
        "/".to_string()
    } else {
        trimmed[..index].to_string()
    }
}

fn has_drive_prefix(path: &str) -> bool {
    let mut chars = path.chars();
    matches!((chars.next(), chars.next()), (Some(first), Some(':')) if first.is_ascii_alphabetic())
}

struct RegexSet;

impl RegexSet {
    fn short_name() -> &'static regex::Regex {
        static REGEX: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        REGEX.get_or_init(|| regex::Regex::new(r"~\d").expect("short-name regex must compile"))
    }

    fn dos_device_suffix() -> &'static regex::Regex {
        static REGEX: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        REGEX.get_or_init(|| {
            regex::Regex::new(r"(?i)\.(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])$")
                .expect("dos-device regex must compile")
        })
    }

    fn three_or_more_dot_component() -> &'static regex::Regex {
        static REGEX: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        REGEX.get_or_init(|| {
            regex::Regex::new(r"(^|/|\\)\.{3,}(/|\\|$)").expect("dot-component regex must compile")
        })
    }
}

#[allow(dead_code)]
fn pathbuf_from_logical(path: &str) -> PathBuf {
    let mut buf = PathBuf::new();
    for component in Path::new(path).components() {
        match component {
            Component::Normal(part) => buf.push(part),
            Component::RootDir => buf.push("/"),
            _ => {}
        }
    }
    buf
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rule_parser::PermissionRuleValue;
    use crate::updates::{
        AdditionalWorkingDirectory, PermissionBehavior, PermissionRuleSource,
        PermissionUpdateDestination,
    };

    #[test]
    fn detects_dangerous_files_and_directories() {
        assert!(is_dangerous_file_path_to_auto_edit("/repo/.git/config"));
        assert!(is_dangerous_file_path_to_auto_edit(
            "/repo/.vscode/settings.json"
        ));
        assert!(is_dangerous_file_path_to_auto_edit("/repo/.bashrc"));
        assert!(is_dangerous_file_path_to_auto_edit("//server/share/file"));
        assert!(!is_dangerous_file_path_to_auto_edit(
            "/repo/.poem/worktrees/main/file.txt"
        ));
        assert!(is_dangerous_file_path_to_auto_edit(
            "/repo/.poem/worktrees/main/.poem/settings.json"
        ));
    }

    #[test]
    fn detects_suspicious_windows_patterns() {
        assert!(has_suspicious_windows_path_pattern(
            "C:/repo/file.txt:stream",
            PermissionPlatform::Windows
        ));
        assert!(!has_suspicious_windows_path_pattern(
            "C:/repo/file.txt:stream",
            PermissionPlatform::Other
        ));
        assert!(has_suspicious_windows_path_pattern(
            "C:/repo/GIT~1/config",
            PermissionPlatform::Other
        ));
        assert!(has_suspicious_windows_path_pattern(
            "\\\\?\\C:\\repo\\file",
            PermissionPlatform::Other
        ));
        assert!(has_suspicious_windows_path_pattern(
            "/repo/.git.",
            PermissionPlatform::Other
        ));
        assert!(has_suspicious_windows_path_pattern(
            "/repo/settings.json.PRN",
            PermissionPlatform::Other
        ));
        assert!(has_suspicious_windows_path_pattern(
            "/repo/.../file",
            PermissionPlatform::Other
        ));
    }

    #[test]
    fn checks_auto_edit_safety_order() {
        let result = check_path_safety_for_auto_edit(
            "/repo/GIT~1/config",
            &[],
            &[],
            PermissionPlatform::Other,
        );
        assert_eq!(
            result,
            AutoEditPathSafety::Unsafe {
                message: "Poem requested permissions to write to /repo/GIT~1/config, which contains a suspicious Windows path pattern that requires manual approval.".to_string(),
                classifier_approvable: false,
            }
        );

        let result = check_path_safety_for_auto_edit(
            "/repo/.poem/settings.json",
            &[],
            &[],
            PermissionPlatform::Other,
        );
        assert!(matches!(
            result,
            AutoEditPathSafety::Unsafe {
                classifier_approvable: true,
                ..
            }
        ));
    }

    #[test]
    fn handles_working_path_checks() {
        assert!(path_in_working_path("/repo/src/lib.rs", "/repo"));
        assert!(path_in_working_path("/repo/./src/../src/lib.rs", "/repo"));
        assert!(path_in_working_path(
            "/Repo/.Poem/Commands/build.md",
            "/repo"
        ));
        assert!(!path_in_working_path("/repo2/src/lib.rs", "/repo"));
        assert_eq!(
            relative_path("/repo/src", "/repo/tests/a.rs"),
            "../tests/a.rs"
        );
    }

    #[test]
    fn permission_suggestions_add_session_read_rule_for_outside_read() {
        let context = ToolPermissionContext::default();
        let updates = generate_file_permission_suggestions(
            "/outside/secrets.txt",
            FilePermissionOperation::Read,
            &context,
            &["/repo".to_string()],
            Some(&["/outside/secrets.txt".to_string()]),
        );

        assert!(!updates.is_empty());
        assert!(updates.iter().all(|update| matches!(
            update,
            PermissionUpdate::AddRules {
                behavior: PermissionBehavior::Allow,
                destination: PermissionUpdateDestination::Session,
                ..
            }
        )));
        assert!(updates.iter().any(|update| matches!(
            update,
            PermissionUpdate::AddRules { rules, .. }
                if rules == &vec![PermissionRuleValue::tool_content("Read", "//outside/**")]
        )));
    }

    #[test]
    fn permission_suggestions_switch_mode_and_add_directory_for_outside_write() {
        let context = ToolPermissionContext::default();
        let updates = generate_file_permission_suggestions(
            "C:\\outside\\notes.txt",
            FilePermissionOperation::Write,
            &context,
            &["C:/repo".to_string()],
            Some(&["C:/outside/notes.txt".to_string()]),
        );

        assert_eq!(
            updates,
            vec![
                PermissionUpdate::SetMode {
                    mode: PermissionMode::AcceptEdits,
                    destination: PermissionUpdateDestination::Session,
                },
                PermissionUpdate::AddDirectories {
                    directories: vec!["c:/outside".to_string()],
                    destination: PermissionUpdateDestination::Session,
                },
            ]
        );
    }

    #[test]
    fn permission_suggestions_do_not_downgrade_accept_edits_or_auto_modes() {
        let mut context = ToolPermissionContext {
            mode: PermissionMode::AcceptEdits,
            ..ToolPermissionContext::default()
        };
        assert_eq!(
            generate_file_permission_suggestions(
                "/repo/src/lib.rs",
                FilePermissionOperation::Create,
                &context,
                &["/repo".to_string()],
                Some(&["/repo/src/lib.rs".to_string()]),
            ),
            Vec::new()
        );

        context.mode = PermissionMode::BypassPermissions;
        assert_eq!(
            generate_file_permission_suggestions(
                "/repo/src/lib.rs",
                FilePermissionOperation::Write,
                &context,
                &["/repo".to_string()],
                Some(&["/repo/src/lib.rs".to_string()]),
            ),
            Vec::new()
        );
    }

    #[test]
    fn permission_suggestions_treat_session_directories_as_allowed() {
        let mut context = ToolPermissionContext::default();
        context.additional_working_directories.insert(
            "/outside".to_string(),
            AdditionalWorkingDirectory {
                path: "/outside".to_string(),
                source: PermissionRuleSource::Session,
            },
        );

        assert_eq!(
            generate_file_permission_suggestions(
                "/outside/secrets.txt",
                FilePermissionOperation::Read,
                &context,
                &["/repo".to_string()],
                Some(&["/outside/secrets.txt".to_string()]),
            ),
            vec![PermissionUpdate::SetMode {
                mode: PermissionMode::AcceptEdits,
                destination: PermissionUpdateDestination::Session,
            }]
        );
    }

    #[test]
    fn editable_internal_path_allows_project_launch_config_like_ts() {
        assert_eq!(
            check_editable_internal_path("/repo/.poem/launch.json", "/repo"),
            InternalPathPermission::Allow {
                reason: "Preview launch config is allowed for writing",
            }
        );
        assert_eq!(
            check_editable_internal_path("/repo/src/../.poem/launch.json", "/repo"),
            InternalPathPermission::Allow {
                reason: "Preview launch config is allowed for writing",
            }
        );
        assert_eq!(
            check_editable_internal_path("C:/Repo/.Poem/launch.json", "c:/repo"),
            InternalPathPermission::Allow {
                reason: "Preview launch config is allowed for writing",
            }
        );
    }

    #[test]
    fn editable_internal_path_does_not_allow_global_or_other_project_launch_config() {
        assert_eq!(
            check_editable_internal_path("/home/me/.poem/launch.json", "/repo"),
            InternalPathPermission::Passthrough
        );
        assert_eq!(
            check_editable_internal_path("/repo2/.poem/launch.json", "/repo"),
            InternalPathPermission::Passthrough
        );
        assert_eq!(
            check_editable_internal_path("/repo/.poem/settings.json", "/repo"),
            InternalPathPermission::Passthrough
        );
    }

    #[test]
    fn editable_internal_path_context_allows_plan_scratchpad_and_memory_like_ts() {
        let context = EditableInternalPathContext {
            original_cwd: Some("/repo".to_string()),
            plans_dir: Some("/home/me/.poem/plans".to_string()),
            plan_slug: Some("project-plan".to_string()),
            session_plan_path: Some("/home/me/.poem/plans/session-specific.md".to_string()),
            scratchpad_dir: Some("/tmp/poem/repo/session-1/scratchpad".to_string()),
            agent_memory_dirs: vec![
                "/home/me/.poem/agent-memory".to_string(),
                "/repo/.poem/agent-memory".to_string(),
                "/repo/.poem/agent-memory-local".to_string(),
                "/mnt/remote/projects/repo/.poem/agent-memory-local".to_string(),
            ],
            auto_memory_dir: Some("/home/me/.poem/cowork-memory".to_string()),
            ..EditableInternalPathContext::default()
        };

        let cases = [
            (
                "/home/me/.poem/plans/session-specific.md",
                "Plan files for current session are allowed for writing",
            ),
            (
                "/home/me/.poem/plans/project-plan-agent-abc123.md",
                "Plan files for current session are allowed for writing",
            ),
            (
                "/tmp/poem/repo/session-1/scratchpad/notes.md",
                "Scratchpad files for current session are allowed for writing",
            ),
            (
                "/home/me/.poem/agent-memory/writer/MEMORY.md",
                "Agent memory files are allowed for writing",
            ),
            (
                "/repo/.poem/agent-memory/reviewer/MEMORY.md",
                "Agent memory files are allowed for writing",
            ),
            (
                "/repo/.poem/agent-memory-local/reviewer/MEMORY.md",
                "Agent memory files are allowed for writing",
            ),
            (
                "/mnt/remote/projects/repo/.poem/agent-memory-local/tester/MEMORY.md",
                "Agent memory files are allowed for writing",
            ),
            (
                "/home/me/.poem/cowork-memory/index.json",
                "auto memory files are allowed for writing",
            ),
            (
                "/repo/.poem/launch.json",
                "Preview launch config is allowed for writing",
            ),
        ];

        for (path, reason) in cases {
            assert_eq!(
                check_editable_internal_path_with_context(path, &context),
                InternalPathPermission::Allow { reason },
                "{path}"
            );
        }
    }

    #[test]
    fn editable_internal_path_context_normalizes_windows_case_and_traversal_like_ts() {
        let context = EditableInternalPathContext {
            plans_dir: Some("C:/Users/Me/.poem/plans".to_string()),
            plan_slug: Some("Plan".to_string()),
            scratchpad_dir: Some("C:/Temp/Poem/Repo/session-1/scratchpad".to_string()),
            agent_memory_dirs: vec!["C:/Repo/.poem/agent-memory".to_string()],
            auto_memory_dir: Some("C:/Users/Me/.poem/cowork-memory".to_string()),
            ..EditableInternalPathContext::default()
        };

        assert_eq!(
            check_editable_internal_path_with_context(
                "c:\\users\\me\\.poem\\plans\\PLAN-agent-A.md",
                &context,
            ),
            InternalPathPermission::Allow {
                reason: "Plan files for current session are allowed for writing",
            }
        );
        assert_eq!(
            check_editable_internal_path_with_context(
                "c:\\temp\\poem\\repo\\session-1\\tmp\\..\\scratchpad\\notes.md",
                &context,
            ),
            InternalPathPermission::Allow {
                reason: "Scratchpad files for current session are allowed for writing",
            }
        );
        assert_eq!(
            check_editable_internal_path_with_context(
                "c:\\repo\\.poem\\agent-memory\\..\\agent-memory\\writer\\MEMORY.md",
                &context,
            ),
            InternalPathPermission::Allow {
                reason: "Agent memory files are allowed for writing",
            }
        );
        assert_eq!(
            check_editable_internal_path_with_context(
                "c:\\users\\me\\.poem\\cowork-memory\\facts.json",
                &context,
            ),
            InternalPathPermission::Allow {
                reason: "auto memory files are allowed for writing",
            }
        );
    }

    #[test]
    fn editable_internal_path_context_rejects_prefix_sibling_bypasses() {
        let context = EditableInternalPathContext {
            original_cwd: Some("/repo".to_string()),
            plans_dir: Some("/home/me/.poem/plans".to_string()),
            plan_slug: Some("project-plan".to_string()),
            scratchpad_dir: Some("/tmp/poem/repo/session-1/scratchpad".to_string()),
            agent_memory_dirs: vec!["/home/me/.poem/agent-memory".to_string()],
            auto_memory_dir: Some("/home/me/.poem/cowork-memory".to_string()),
            ..EditableInternalPathContext::default()
        };

        let denied = [
            "/home/me/.poem/plans/project-plan-evil.txt",
            "/tmp/poem/repo/session-1/scratchpad-evil/notes.md",
            "/home/me/.poem/agent-memory-evil/writer/MEMORY.md",
            "/home/me/.poem/cowork-memory-evil/index.json",
            "/repo2/.poem/launch.json",
        ];

        for path in denied {
            assert_eq!(
                check_editable_internal_path_with_context(path, &context),
                InternalPathPermission::Passthrough,
                "{path}"
            );
        }
    }

    #[test]
    fn editable_internal_path_job_dir_requires_trusted_jobs_root_and_all_target_forms_inside() {
        let context = EditableInternalPathContext {
            job_dir: Some("/home/me/.poem/jobs/job-1".to_string()),
            jobs_root: Some("/home/me/.poem/jobs".to_string()),
            ..EditableInternalPathContext::default()
        };

        assert_eq!(
            check_editable_internal_path_with_context(
                "/home/me/.poem/jobs/job-1/output/result.txt",
                &context,
            ),
            InternalPathPermission::Allow {
                reason: "Job directory files for current job are allowed for writing",
            }
        );
        assert_eq!(
            check_editable_internal_path_with_context(
                "/home/me/.poem/jobs/job-1-evil/output/result.txt",
                &context,
            ),
            InternalPathPermission::Passthrough
        );

        let hijacked_context = EditableInternalPathContext {
            job_dir: Some("/tmp/job-1".to_string()),
            jobs_root: Some("/home/me/.poem/jobs".to_string()),
            ..EditableInternalPathContext::default()
        };
        assert_eq!(
            check_editable_internal_path_with_context(
                "/tmp/job-1/output/result.txt",
                &hijacked_context
            ),
            InternalPathPermission::Passthrough
        );
    }

    #[test]
    fn editable_internal_path_auto_memory_override_disables_write_carveout_like_ts() {
        let context = EditableInternalPathContext {
            auto_memory_dir: Some("/home/me/.poem/cowork-memory".to_string()),
            auto_memory_path_override: true,
            ..EditableInternalPathContext::default()
        };

        assert_eq!(
            check_editable_internal_path_with_context(
                "/home/me/.poem/cowork-memory/index.json",
                &context,
            ),
            InternalPathPermission::Passthrough
        );
    }

    #[test]
    fn readable_internal_path_allows_configured_internal_roots_like_ts() {
        let context = ReadableInternalPathContext {
            session_memory_dir: Some("/home/me/.poem/memory/session-1".to_string()),
            project_dir: Some("/home/me/.poem/projects/repo".to_string()),
            session_plan_path: Some("/repo/.poem/plans/session-1.md".to_string()),
            tool_results_dir: Some("/tmp/poem/repo/tool-results".to_string()),
            scratchpad_dir: Some("/tmp/poem/repo/session-1/scratchpad".to_string()),
            project_temp_dir: Some("/tmp/poem/repo".to_string()),
            agent_memory_dir: Some("/home/me/.poem/agents/writer/memory".to_string()),
            auto_memory_dir: Some("/home/me/.poem/cowork-memory".to_string()),
            tasks_dir: Some("/home/me/.poem/tasks".to_string()),
            teams_dir: Some("/home/me/.poem/teams".to_string()),
            bundled_skills_root: Some("/tmp/poem-skills/nonce".to_string()),
        };

        let cases = [
            (
                "/home/me/.poem/memory/session-1/state.json",
                "Session memory files are allowed for reading",
            ),
            (
                "/home/me/.poem/projects/repo/history.jsonl",
                "Project directory files are allowed for reading",
            ),
            (
                "/repo/.poem/plans/session-1.md",
                "Plan files for current session are allowed for reading",
            ),
            (
                "/tmp/poem/repo/tool-results/result-1.txt",
                "Tool result files are allowed for reading",
            ),
            (
                "/tmp/poem/repo/session-1/scratchpad/notes.txt",
                "Scratchpad files for current session are allowed for reading",
            ),
            (
                "/tmp/poem/repo/other-session/file.txt",
                "Project temp directory files are allowed for reading",
            ),
            (
                "/home/me/.poem/agents/writer/memory/facts.md",
                "Agent memory files are allowed for reading",
            ),
            (
                "/home/me/.poem/cowork-memory/index.json",
                "auto memory files are allowed for reading",
            ),
            (
                "/home/me/.poem/tasks/task.json",
                "Task files are allowed for reading",
            ),
            (
                "/home/me/.poem/teams/team.json",
                "Team files are allowed for reading",
            ),
            (
                "/tmp/poem-skills/nonce/skill/README.md",
                "Bundled skill reference files are allowed for reading",
            ),
        ];

        for (path, reason) in cases {
            assert_eq!(
                check_readable_internal_path(path, &context),
                InternalPathPermission::Allow { reason },
                "{path}"
            );
        }
    }

    #[test]
    fn readable_internal_path_normalizes_traversal_and_case_like_ts() {
        let context = ReadableInternalPathContext {
            tool_results_dir: Some("C:/Temp/Poem/Repo/tool-results".to_string()),
            scratchpad_dir: Some("/tmp/poem/repo/session-1/scratchpad".to_string()),
            ..ReadableInternalPathContext::default()
        };

        assert_eq!(
            check_readable_internal_path(
                "c:\\temp\\poem\\repo\\tool-results\\..\\tool-results\\result.txt",
                &context,
            ),
            InternalPathPermission::Allow {
                reason: "Tool result files are allowed for reading",
            }
        );
        assert_eq!(
            check_readable_internal_path(
                "/tmp/poem/repo/session-1/tmp/../scratchpad/data.json",
                &context,
            ),
            InternalPathPermission::Allow {
                reason: "Scratchpad files for current session are allowed for reading",
            }
        );
    }

    #[test]
    fn readable_internal_path_rejects_prefix_sibling_bypasses() {
        let context = ReadableInternalPathContext {
            tool_results_dir: Some("/tmp/poem/repo/tool-results".to_string()),
            tasks_dir: Some("/home/me/.poem/tasks".to_string()),
            bundled_skills_root: Some("/tmp/poem-skills/nonce".to_string()),
            ..ReadableInternalPathContext::default()
        };

        assert_eq!(
            check_readable_internal_path("/tmp/poem/repo/tool-results-evil/out.txt", &context),
            InternalPathPermission::Passthrough
        );
        assert_eq!(
            check_readable_internal_path("/home/me/.poem/tasks-evil/task.json", &context),
            InternalPathPermission::Passthrough
        );
        assert_eq!(
            check_readable_internal_path("/tmp/poem-skills/nonce-evil/README.md", &context),
            InternalPathPermission::Passthrough
        );
    }

    #[test]
    fn identifies_poem_config_paths() {
        assert!(is_poem_config_file_path("/repo/.poem/settings.json", &[]));
        assert!(is_poem_config_file_path(
            "/repo/.poem/commands/build.md",
            &[]
        ));
        assert!(is_poem_config_file_path(
            "/repo/custom.json",
            &["/repo/custom.json".to_string()]
        ));
        assert!(!is_poem_config_file_path("/repo/src/main.rs", &[]));
    }
}
