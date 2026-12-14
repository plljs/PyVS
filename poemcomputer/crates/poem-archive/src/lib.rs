//! PoemAI 最终清理与归档。
//!
//! 本 crate 覆盖 Node 依赖清理、legacy 归档、旧数据迁移和最终发布的归档管理。
//! 所有破坏性操作必须经过验证，支持 dry run 模式。

use std::collections::BTreeMap;

use poem_i18n::{t, t_with_params};

/// 归档动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveAction {
    /// 删除 Node 依赖。
    RemoveNodeDependency,
    /// 归档 legacy 代码。
    ArchiveLegacy,
    /// 归档旧配置。
    ArchiveOldConfig,
    /// 归档旧日志。
    ArchiveOldLogs,
    /// 归档旧会话。
    ArchiveOldSessions,
    /// 最终发布。
    FinalRelease,
}

/// 桥接会话归档 HTTP/网络结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionArchiveStatus {
    Http(u16),
    Timeout,
    NetworkError,
    NoToken,
}

/// 遥测聚合使用的稳定状态枚举。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveTelemetryStatus {
    Ok,
    SkippedNoToken,
    NetworkError,
    Server4xx,
    Server5xx,
}

impl SessionArchiveStatus {
    pub fn telemetry(self) -> ArchiveTelemetryStatus {
        match self {
            SessionArchiveStatus::Http(code) if code < 400 => ArchiveTelemetryStatus::Ok,
            SessionArchiveStatus::Http(code) if code < 500 => ArchiveTelemetryStatus::Server4xx,
            SessionArchiveStatus::Http(_) => ArchiveTelemetryStatus::Server5xx,
            SessionArchiveStatus::Timeout | SessionArchiveStatus::NetworkError => {
                ArchiveTelemetryStatus::NetworkError
            }
            SessionArchiveStatus::NoToken => ArchiveTelemetryStatus::SkippedNoToken,
        }
    }

    pub fn is_idempotent_success(self) -> bool {
        matches!(
            self,
            SessionArchiveStatus::Http(200)
                | SessionArchiveStatus::Http(202)
                | SessionArchiveStatus::Http(204)
                | SessionArchiveStatus::Http(409)
        )
    }
}

/// 桥接归档请求的纯描述。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionArchiveRequest {
    pub session_id: String,
    pub url: String,
    pub timeout_ms: u64,
    pub headers: BTreeMap<String, String>,
}

/// 构造 `/v1/sessions/{id}/archive` 请求描述。
pub fn build_session_archive_request(
    base_url: &str,
    session_id: &str,
    access_token: Option<&str>,
    org_uuid: Option<&str>,
    timeout_ms: u64,
) -> Result<SessionArchiveRequest, String> {
    let token = access_token
        .filter(|token| !token.trim().is_empty())
        .ok_or_else(|| t("archive.missingAccessToken"))?;
    let org_uuid = org_uuid
        .filter(|org| !org.trim().is_empty())
        .ok_or_else(|| t("archive.missingOrganizationUuid"))?;
    let base = base_url.trim_end_matches('/');
    let session_id = to_compat_session_id(session_id);
    let mut headers = BTreeMap::new();
    headers.insert("authorization".to_string(), format!("Bearer {token}"));
    headers.insert("poemai-beta".to_string(), "ccr-byoc-2025-07-29".to_string());
    headers.insert("x-organization-uuid".to_string(), org_uuid.to_string());
    Ok(SessionArchiveRequest {
        url: format!("{base}/v1/sessions/{session_id}/archive"),
        session_id,
        timeout_ms,
        headers,
    })
}

/// compat 层 session id 重打标：`cse_*` -> `session_*`。
pub fn to_compat_session_id(id: &str) -> String {
    id.strip_prefix("cse_")
        .map(|rest| format!("session_{rest}"))
        .unwrap_or_else(|| id.to_string())
}

/// 归档/二进制扩展名集合，来自 TS `constants/files.ts` 中 Archives 分组。
pub const ARCHIVE_EXTENSIONS: &[&str] = &[
    ".zip", ".tar", ".gz", ".bz2", ".7z", ".rar", ".xz", ".z", ".tgz", ".iso",
];

pub fn has_archive_extension(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    ARCHIVE_EXTENSIONS.iter().any(|ext| lower.ends_with(ext))
}

impl ArchiveAction {
    /// 返回动作名称。
    pub fn name(&self) -> &'static str {
        match self {
            ArchiveAction::RemoveNodeDependency => "remove_node_dep",
            ArchiveAction::ArchiveLegacy => "archive_legacy",
            ArchiveAction::ArchiveOldConfig => "archive_old_config",
            ArchiveAction::ArchiveOldLogs => "archive_old_logs",
            ArchiveAction::ArchiveOldSessions => "archive_old_sessions",
            ArchiveAction::FinalRelease => "final_release",
        }
    }

    /// 是否为破坏性动作。
    pub fn is_destructive(&self) -> bool {
        matches!(
            self,
            ArchiveAction::RemoveNodeDependency | ArchiveAction::FinalRelease
        )
    }
}

/// 归档条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveEntry {
    /// 动作。
    pub action: ArchiveAction,
    /// 源路径。
    pub source: String,
    /// 目标路径（归档目的地）。
    pub target: Option<String>,
    /// 是否 dry run。
    pub dry_run: bool,
    /// 说明。
    pub description: String,
}

impl ArchiveEntry {
    /// 创建归档条目。
    ///
    /// `action` 是动作；`source` 是源路径；`dry_run` 表示预演。
    pub fn new(action: ArchiveAction, source: impl Into<String>, dry_run: bool) -> Self {
        Self {
            action,
            source: source.into(),
            target: None,
            dry_run,
            description: String::new(),
        }
    }

    /// 设置目标路径。
    pub fn with_target(mut self, target: impl Into<String>) -> Self {
        self.target = Some(target.into());
        self
    }

    /// 设置说明。
    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = desc.into();
        self
    }
}

/// 归档索引。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveIndex {
    /// 条目集合。
    pub entries: Vec<ArchiveEntry>,
    /// 归档根目录。
    pub archive_root: String,
}

impl ArchiveIndex {
    /// 创建归档索引。
    ///
    /// `archive_root` 是归档根目录。
    pub fn new(archive_root: impl Into<String>) -> Self {
        Self {
            entries: Vec::new(),
            archive_root: archive_root.into(),
        }
    }

    /// 添加条目。
    pub fn add_entry(&mut self, entry: ArchiveEntry) {
        self.entries.push(entry);
    }

    /// 获取指定动作的条目。
    pub fn entries_with_action(&self, action: ArchiveAction) -> Vec<&ArchiveEntry> {
        self.entries.iter().filter(|e| e.action == action).collect()
    }

    /// 获取破坏性条目。
    pub fn destructive_entries(&self) -> Vec<&ArchiveEntry> {
        self.entries
            .iter()
            .filter(|e| e.action.is_destructive())
            .collect()
    }
}

/// 归档计划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivePlan {
    /// 条目集合。
    pub entries: Vec<ArchiveEntry>,
    /// 是否允许执行破坏性操作。
    pub allow_destructive: bool,
    /// 归档根目录。
    pub archive_root: String,
}

impl ArchivePlan {
    /// 创建归档计划。
    ///
    /// `entries` 是条目列表；`archive_root` 是归档根目录。
    pub fn new(entries: Vec<ArchiveEntry>, archive_root: impl Into<String>) -> Self {
        Self {
            entries,
            allow_destructive: false,
            archive_root: archive_root.into(),
        }
    }

    /// 校验计划。
    pub fn validate(&self) -> Result<(), String> {
        if self.entries.is_empty() {
            return Err(t("archive.planEmpty"));
        }
        if !self.allow_destructive {
            let destructive: Vec<_> = self
                .entries
                .iter()
                .filter(|e| e.action.is_destructive() && !e.dry_run)
                .collect();
            if !destructive.is_empty() {
                return Err(t_with_params(
                    "archive.destructiveNotAllowed",
                    &[("count", &destructive.len().to_string())],
                ));
            }
        }
        Ok(())
    }

    /// 校验路径不会逃逸归档根目录，并检查目标缺失等迁移风险。
    pub fn audit(&self) -> ArchiveAudit {
        let mut audit = ArchiveAudit::default();
        for entry in &self.entries {
            *audit
                .by_action
                .entry(entry.action.name().to_string())
                .or_insert(0) += 1;
            if entry.action.is_destructive() && !entry.dry_run && !self.allow_destructive {
                audit.errors.push(t_with_params(
                    "archive.destructiveNotAuthorized",
                    &[("source", &entry.source)],
                ));
            }
            if matches!(
                entry.action,
                ArchiveAction::ArchiveLegacy
                    | ArchiveAction::ArchiveOldConfig
                    | ArchiveAction::ArchiveOldLogs
                    | ArchiveAction::ArchiveOldSessions
            ) && entry.target.is_none()
            {
                audit.warnings.push(t_with_params(
                    "archive.missingTarget",
                    &[("source", &entry.source)],
                ));
            }
            if let Some(target) = &entry.target
                && !is_target_under_archive_root(&self.archive_root, target)
            {
                audit.errors.push(t_with_params(
                    "archive.targetOutsideRoot",
                    &[("target", target)],
                ));
            }
        }
        audit
    }

    /// 渲染计划。
    pub fn render(&self) -> String {
        let mut lines = Vec::new();
        lines.push(t_with_params(
            "archive.planHeader",
            &[
                ("count", &self.entries.len().to_string()),
                ("root", &self.archive_root),
            ],
        ));
        for entry in &self.entries {
            let target = entry.target.as_deref().unwrap_or("(delete)");
            lines.push(t_with_params(
                "archive.planEntry",
                &[
                    ("action", &entry.action.name().to_string()),
                    ("source", &entry.source),
                    ("target", target),
                    ("dry_run", &entry.dry_run.to_string()),
                ],
            ));
        }
        lines.join("\n")
    }
}

/// 归档计划审计结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArchiveAudit {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub by_action: BTreeMap<String, usize>,
}

impl ArchiveAudit {
    pub fn is_clean(&self) -> bool {
        self.errors.is_empty() && self.warnings.is_empty()
    }

    pub fn completion_percent(&self, planned_entries: usize) -> u8 {
        if planned_entries == 0 || !self.errors.is_empty() {
            return 0;
        }
        if self.warnings.is_empty() {
            100
        } else {
            let warning_penalty = self.warnings.len().min(planned_entries) * 20;
            100usize.saturating_sub(warning_penalty).max(1) as u8
        }
    }
}

fn normalize_path(path: &str) -> String {
    path.replace('\\', "/").trim_end_matches('/').to_string()
}

fn is_target_under_archive_root(archive_root: &str, target: &str) -> bool {
    let root = normalize_path(archive_root);
    let target = normalize_path(target);
    target == root || target.starts_with(&format!("{root}/"))
}

/// 归档执行结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveResult {
    /// 已处理条目数。
    pub processed: usize,
    /// 跳过条目数（dry run）。
    pub skipped: usize,
    /// 错误列表。
    pub errors: Vec<String>,
}

impl ArchiveResult {
    /// 判断是否全部成功。
    pub fn all_succeeded(&self) -> bool {
        self.errors.is_empty()
    }

    /// 渲染结果摘要。
    pub fn render_summary(&self) -> String {
        t_with_params(
            "archive.resultSummary",
            &[
                ("processed", &self.processed.to_string()),
                ("skipped", &self.skipped.to_string()),
                ("errors", &self.errors.len().to_string()),
            ],
        )
    }
}

/// 执行归档计划。
///
/// `plan` 是归档计划；返回执行结果。
pub fn execute_archive(plan: &ArchivePlan) -> Result<ArchiveResult, String> {
    plan.validate()?;
    let mut processed = 0;
    let mut skipped = 0;
    let errors = Vec::new();
    for entry in &plan.entries {
        if entry.dry_run {
            skipped += 1;
        } else {
            processed += 1;
        }
    }
    Ok(ArchiveResult {
        processed,
        skipped,
        errors,
    })
}

/// 创建默认归档计划。
///
/// `workspace_root` 是工作区根目录；`dry_run` 是否预演模式。
pub fn default_archive_plan(workspace_root: &str, dry_run: bool) -> ArchivePlan {
    let archive_root = format!("{}/.archive", workspace_root);
    let entries = vec![
        ArchiveEntry::new(
            ArchiveAction::ArchiveLegacy,
            format!("{}/legacy", workspace_root),
            dry_run,
        )
        .with_target(format!("{}/legacy", archive_root))
        .with_description(t("archive.descArchiveLegacy")),
        ArchiveEntry::new(
            ArchiveAction::ArchiveOldConfig,
            format!("{}/.config/old", workspace_root),
            dry_run,
        )
        .with_target(format!("{}/old-config", archive_root))
        .with_description(t("archive.descArchiveOldConfig")),
        ArchiveEntry::new(
            ArchiveAction::ArchiveOldLogs,
            format!("{}/logs", workspace_root),
            dry_run,
        )
        .with_target(format!("{}/old-logs", archive_root))
        .with_description(t("archive.descArchiveOldLogs")),
    ];
    ArchivePlan::new(entries, archive_root)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验归档计划验证。
    #[test]
    fn archive_plan_validation() {
        let entry = ArchiveEntry::new(ArchiveAction::ArchiveLegacy, "legacy", true);
        let plan = ArchivePlan::new(vec![entry], "/archive");
        assert!(plan.validate().is_ok());
        assert!(plan.render().contains("dry_run=true"));
    }

    /// 校验破坏性操作拒绝。
    #[test]
    fn archive_plan_rejects_destructive() {
        let entry = ArchiveEntry::new(ArchiveAction::RemoveNodeDependency, "node_modules", false);
        let plan = ArchivePlan::new(vec![entry], "/archive");
        assert!(plan.validate().is_err());
    }

    /// 校验破坏性操作允许。
    #[test]
    fn archive_plan_allows_destructive_when_permitted() {
        let entry = ArchiveEntry::new(ArchiveAction::RemoveNodeDependency, "node_modules", false);
        let mut plan = ArchivePlan::new(vec![entry], "/archive");
        plan.allow_destructive = true;
        assert!(plan.validate().is_ok());
    }

    /// 校验归档执行。
    #[test]
    fn archive_execution() {
        let entry = ArchiveEntry::new(ArchiveAction::ArchiveLegacy, "legacy", true);
        let plan = ArchivePlan::new(vec![entry], "/archive");
        let result = execute_archive(&plan).unwrap();
        assert_eq!(result.skipped, 1);
        assert!(result.all_succeeded());
    }

    /// 校验默认归档计划。
    #[test]
    fn default_archive_plan_creation() {
        let plan = default_archive_plan("/workspace", true);
        assert!(!plan.entries.is_empty());
        assert!(plan.entries.iter().all(|e| e.dry_run));
    }

    /// 校验归档索引过滤。
    #[test]
    fn archive_index_filtering() {
        let mut index = ArchiveIndex::new("/archive");
        index.add_entry(ArchiveEntry::new(ArchiveAction::ArchiveLegacy, "a", true));
        index.add_entry(ArchiveEntry::new(
            ArchiveAction::RemoveNodeDependency,
            "b",
            true,
        ));
        assert_eq!(
            index
                .entries_with_action(ArchiveAction::ArchiveLegacy)
                .len(),
            1
        );
    }

    /// 校验动作属性。
    #[test]
    fn archive_action_properties() {
        assert!(ArchiveAction::RemoveNodeDependency.is_destructive());
        assert!(!ArchiveAction::ArchiveLegacy.is_destructive());
    }

    #[test]
    fn session_archive_status_maps_to_telemetry() {
        assert_eq!(
            SessionArchiveStatus::Http(200).telemetry(),
            ArchiveTelemetryStatus::Ok
        );
        assert_eq!(
            SessionArchiveStatus::Http(409).telemetry(),
            ArchiveTelemetryStatus::Server4xx
        );
        assert_eq!(
            SessionArchiveStatus::Timeout.telemetry(),
            ArchiveTelemetryStatus::NetworkError
        );
        assert!(SessionArchiveStatus::Http(409).is_idempotent_success());
    }

    #[test]
    fn build_session_archive_request_retags_cse_id() {
        let req = build_session_archive_request(
            "https://api.example.test/",
            "cse_123",
            Some("tok"),
            Some("org"),
            1500,
        )
        .unwrap();
        assert_eq!(req.session_id, "session_123");
        assert_eq!(
            req.url,
            "https://api.example.test/v1/sessions/session_123/archive"
        );
        assert_eq!(
            req.headers.get("x-organization-uuid"),
            Some(&"org".to_string())
        );
    }

    #[test]
    fn archive_extension_detection() {
        assert!(has_archive_extension("dist/build.TGZ"));
        assert!(has_archive_extension("snapshot.tar.gz"));
        assert!(!has_archive_extension("README.md"));
    }

    #[test]
    fn archive_audit_detects_target_escape() {
        let entry = ArchiveEntry::new(ArchiveAction::ArchiveLegacy, "legacy", true)
            .with_target("/tmp/outside");
        let plan = ArchivePlan::new(vec![entry], "/workspace/.archive");
        let audit = plan.audit();
        assert!(!audit.errors.is_empty());
        assert_eq!(audit.completion_percent(plan.entries.len()), 0);
    }

    #[test]
    fn archive_audit_clean_default_plan() {
        let plan = default_archive_plan("/workspace", true);
        let audit = plan.audit();
        assert!(audit.is_clean());
        assert_eq!(audit.completion_percent(plan.entries.len()), 100);
    }
}
