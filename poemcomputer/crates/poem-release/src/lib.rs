//! PoemAI 发布管理。
//!
//! 本 crate 覆盖版本管理、changelog 生成、artifacts 打包、签名验证、
//! RC 发布、灰度发布和回滚机制。

use poem_i18n::{t, t_with_params};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// 发布通道。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseChannel {
    /// 开发版。
    Dev,
    /// 发布候选。
    Rc,
    /// 灰度发布。
    Canary,
    /// 稳定版。
    Stable,
}

impl ReleaseChannel {
    /// 返回通道名称。
    pub fn name(&self) -> &'static str {
        match self {
            ReleaseChannel::Dev => "dev",
            ReleaseChannel::Rc => "rc",
            ReleaseChannel::Canary => "canary",
            ReleaseChannel::Stable => "stable",
        }
    }
}

/// 发布状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseStatus {
    /// 准备中。
    Preparing,
    /// 构建中。
    Building,
    /// 测试中。
    Testing,
    /// 监控中。
    Monitoring,
    /// 已回滚。
    RolledBack,
    /// 已发布。
    Released,
    /// 已取消。
    Cancelled,
}

/// 灰度规则。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RolloutRule {
    /// 百分比。
    pub percent: u8,
    /// 分组名称。
    pub cohort: String,
    /// 持续时间。
    pub duration: Duration,
}

impl RolloutRule {
    /// 创建灰度规则。
    ///
    /// `percent` 是百分比；`cohort` 是用户分组；`duration` 是持续时间。
    pub fn new(percent: u8, cohort: impl Into<String>, duration: Duration) -> Result<Self, String> {
        if percent > 100 {
            return Err(t("release.canaryPercentageExceeds100").to_string());
        }
        Ok(Self {
            percent,
            cohort: cohort.into(),
            duration,
        })
    }
}

/// 发布 artifact。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseArtifact {
    /// 文件名。
    pub filename: String,
    /// 目标平台。
    pub target: String,
    /// 文件大小（字节）。
    pub size: u64,
    /// SHA256 摘要。
    pub sha256: String,
}

impl ReleaseArtifact {
    /// 校验 artifact 元数据。
    pub fn validate(&self) -> Result<(), String> {
        if self.filename.trim().is_empty() || self.target.trim().is_empty() {
            return Err(t_with_params("release.artifactFilenameTargetEmpty", &[]));
        }
        if self.size == 0 {
            return Err(t_with_params(
                "release.artifactSizeZero",
                &[("filename", &self.filename)],
            ));
        }
        if self.sha256.len() != 64 || !self.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(t_with_params(
                "release.artifactSha256Invalid",
                &[("filename", &self.filename)],
            ));
        }
        Ok(())
    }
}

/// dist 发布 smoke 结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DistReleaseSmoke {
    /// 是否通过。
    pub passed: bool,
    /// 发布目标标签。
    pub target: String,
    /// 主二进制路径。
    pub binary_path: String,
    /// 从 dist manifest 读取出的发布产物。
    pub artifacts: Vec<ReleaseArtifact>,
    /// 发现的问题。
    pub issues: Vec<String>,
}

/// release manifest。
///
/// 该 manifest 由真实 dist smoke 生成，记录发布目标、主二进制和全部产物摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseManifest {
    /// manifest 版本。
    pub version: String,
    /// 发布目标标签。
    pub target: String,
    /// 主二进制相对路径。
    pub binary: String,
    /// dist manifest 摘要。
    pub dist_manifest_sha256: String,
    /// 产物列表。
    pub artifacts: Vec<ReleaseArtifact>,
}

impl ReleaseManifest {
    /// 从 dist smoke 结果创建 release manifest。
    pub fn from_smoke(smoke: &DistReleaseSmoke, dist_root: &Path) -> Result<Self, String> {
        if !smoke.passed {
            return Err(format!(
                "release manifest 不能从失败 smoke 生成：{}",
                smoke.issues.join("; ")
            ));
        }
        let manifest_path = dist_root.join("manifest.json");
        let dist_manifest_sha256 = sha256_file_hex(&manifest_path)?;
        let binary = relative_path_label(dist_root, &PathBuf::from(&smoke.binary_path))
            .unwrap_or_else(|| poem_build::dist_binary_name().to_string());
        let manifest = Self {
            version: "1".to_string(),
            target: smoke.target.clone(),
            binary,
            dist_manifest_sha256,
            artifacts: smoke.artifacts.clone(),
        };
        manifest.validate()?;
        Ok(manifest)
    }

    /// 解析 release manifest JSON。
    pub fn from_json(source: &str) -> Result<Self, String> {
        let value: serde_json::Value = serde_json::from_str(source).map_err(|error| {
            t_with_params(
                "release.manifestJsonInvalid",
                &[("error", &error.to_string())],
            )
        })?;
        let version = required_string(&value, "version")?.to_string();
        let target = required_string(&value, "target")?.to_string();
        let binary = required_string(&value, "binary")?.to_string();
        let dist_manifest_sha256 = required_string(&value, "dist_manifest_sha256")?.to_string();
        let artifacts_value = value
            .get("artifacts")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| t("release.manifestMissingArtifactsArray"))?;
        let mut artifacts = Vec::new();
        for item in artifacts_value {
            let filename = required_string(item, "filename")?.to_string();
            let target = required_string(item, "target")?.to_string();
            let sha256 = required_string(item, "sha256")?.to_string();
            let size = item
                .get("size")
                .and_then(serde_json::Value::as_u64)
                .ok_or_else(|| {
                    t_with_params(
                        "release.manifestArtifactMissingSize",
                        &[("filename", &filename)],
                    )
                })?;
            artifacts.push(ReleaseArtifact {
                filename,
                target,
                size,
                sha256,
            });
        }
        let manifest = Self {
            version,
            target,
            binary,
            dist_manifest_sha256,
            artifacts,
        };
        manifest.validate()?;
        Ok(manifest)
    }

    /// 渲染为 JSON。
    pub fn to_json(&self) -> String {
        let artifacts = self
            .artifacts
            .iter()
            .map(|artifact| {
                format!(
                    r#"{{"filename":"{}","target":"{}","size":{},"sha256":"{}"}}"#,
                    json_escape(&artifact.filename),
                    json_escape(&artifact.target),
                    artifact.size,
                    json_escape(&artifact.sha256)
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        format!(
            r#"{{"version":"{}","target":"{}","binary":"{}","dist_manifest_sha256":"{}","artifacts":[{}]}}"#,
            json_escape(&self.version),
            json_escape(&self.target),
            json_escape(&self.binary),
            json_escape(&self.dist_manifest_sha256),
            artifacts
        )
    }

    /// 校验 release manifest 字段。
    pub fn validate(&self) -> Result<(), String> {
        if self.version != "1" {
            return Err(t_with_params(
                "release.manifestVersionUnsupported",
                &[("version", &self.version)],
            ));
        }
        if self.target.trim().is_empty() {
            return Err(t("release.manifestTargetEmpty"));
        }
        if self.binary.trim().is_empty() {
            return Err(t("release.manifestBinaryEmpty"));
        }
        if self.dist_manifest_sha256.len() != 64
            || !self
                .dist_manifest_sha256
                .chars()
                .all(|ch| ch.is_ascii_hexdigit())
        {
            return Err(t("release.manifestDistManifestSha256Invalid"));
        }
        if self.artifacts.is_empty() {
            return Err(t("release.manifestArtifactsEmpty"));
        }
        if !self
            .artifacts
            .iter()
            .any(|artifact| artifact.filename == self.binary)
        {
            return Err(t_with_params(
                "release.manifestMissingBinaryArtifact",
                &[("binary", &self.binary)],
            ));
        }
        for artifact in &self.artifacts {
            artifact.validate()?;
            if artifact.target != self.target {
                return Err(t_with_params(
                    "release.manifestArtifactTargetMismatch",
                    &[
                        ("filename", &artifact.filename),
                        ("artifactTarget", &artifact.target),
                        ("manifestTarget", &self.target),
                    ],
                ));
            }
        }
        Ok(())
    }
}

/// 写入 release manifest。
pub fn write_release_manifest(
    dist_root: &Path,
    smoke: &DistReleaseSmoke,
) -> Result<ReleaseManifest, String> {
    let manifest = ReleaseManifest::from_smoke(smoke, dist_root)?;
    let path = release_manifest_path(dist_root);
    std::fs::write(&path, manifest.to_json()).map_err(|error| {
        t_with_params(
            "release.cannotWriteManifest",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })?;
    Ok(manifest)
}

/// 验证 release manifest。
pub fn verify_release_manifest(dist_root: &Path, target: &str) -> Result<ReleaseManifest, String> {
    let path = release_manifest_path(dist_root);
    let text = std::fs::read_to_string(&path).map_err(|error| {
        t_with_params(
            "release.cannotReadManifest",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })?;
    let manifest = ReleaseManifest::from_json(&text)?;
    if manifest.target != target {
        return Err(t_with_params(
            "release.manifestTargetMismatchVerify",
            &[("manifestTarget", &manifest.target), ("target", &target)],
        ));
    }
    let current_dist_manifest_sha256 = sha256_file_hex(&dist_root.join("manifest.json"))?;
    if manifest.dist_manifest_sha256 != current_dist_manifest_sha256 {
        return Err(t("release.manifestSha256Mismatch"));
    }
    for artifact in &manifest.artifacts {
        let artifact_path = dist_root.join(&artifact.filename);
        let metadata = std::fs::metadata(&artifact_path).map_err(|error| {
            t_with_params(
                "release.cannotReadArtifact",
                &[
                    ("filename", &artifact.filename),
                    ("error", &error.to_string()),
                ],
            )
        })?;
        if !metadata.is_file() {
            return Err(t_with_params(
                "release.artifactNotFile",
                &[("filename", &artifact.filename)],
            ));
        }
        if metadata.len() != artifact.size {
            return Err(t_with_params(
                "release.artifactSizeMismatch",
                &[
                    ("filename", &artifact.filename),
                    ("actual", &metadata.len().to_string()),
                    ("expected", &artifact.size.to_string()),
                ],
            ));
        }
        let sha256 = sha256_file_hex(&artifact_path)?;
        if sha256 != artifact.sha256 {
            return Err(t_with_params(
                "release.artifactSha256Mismatch",
                &[("filename", &artifact.filename)],
            ));
        }
    }
    Ok(manifest)
}

/// 返回 release manifest 路径。
pub fn release_manifest_path(dist_root: &Path) -> PathBuf {
    dist_root.join("release-manifest.json")
}

fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let content = std::fs::read(path).map_err(|error| {
        t_with_params(
            "release.cannotReadPath",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })?;
    Ok(poem_build::checksum_hex(&content))
}

fn relative_path_label(root: &Path, path: &Path) -> Option<String> {
    path.strip_prefix(root)
        .ok()
        .map(|relative| relative.to_string_lossy().replace('\\', "/"))
}

fn required_string<'a>(value: &'a serde_json::Value, field: &str) -> Result<&'a str, String> {
    value
        .get(field)
        .and_then(serde_json::Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| t_with_params("release.manifestMissingField", &[("field", field)]))
}

fn required_bool(value: &serde_json::Value, field: &str) -> Result<bool, String> {
    value
        .get(field)
        .and_then(serde_json::Value::as_bool)
        .ok_or_else(|| t_with_params("release.jsonMissingBoolField", &[("field", field)]))
}

fn json_escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

/// 从真实 dist 目录生成 release artifacts 并执行发布前 smoke。
///
/// `dist_root` 是 `cargo xtask dist` 生成的目录；`target` 是发布目标标签。
/// 函数会调用 `poem-build` 的 dist 校验，再读取 manifest 中的 sha256/size，
/// 并额外确认主二进制存在且非空，防止 release 审计只依赖手工构造数据。
pub fn smoke_dist_release(dist_root: &Path, target: &str) -> Result<DistReleaseSmoke, String> {
    let verification = poem_build::verify_dist_package(dist_root)?;
    let manifest_path = dist_root.join("manifest.json");
    let manifest_text = std::fs::read_to_string(&manifest_path).map_err(|error| {
        format!(
            "无法读取 release dist manifest {}：{error}",
            manifest_path.display()
        )
    })?;
    let manifest_json: serde_json::Value =
        serde_json::from_str(&manifest_text).map_err(|error| {
            t_with_params(
                "release.distManifestJsonInvalid",
                &[("error", &error.to_string())],
            )
        })?;
    let entries = manifest_json
        .get("entries")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| t("release.distManifestMissingEntries").to_string())?;

    let mut artifacts = Vec::new();
    let mut issues = verification.issues.clone();
    for entry in entries {
        let file = entry
            .get("file")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| t("release.distManifestEntryMissingFile").to_string())?;
        let sha256 = entry
            .get("sha256")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                t_with_params("release.distManifestEntryMissingSha256", &[("file", file)])
            })?;
        let size = entry
            .get("size")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| {
                t_with_params("release.distManifestEntryMissingSize", &[("file", file)])
            })?;
        let artifact = ReleaseArtifact {
            filename: file.replace('\\', "/"),
            target: target.to_string(),
            size,
            sha256: sha256.to_string(),
        };
        if let Err(error) = artifact.validate() {
            issues.push(error);
        }
        artifacts.push(artifact);
    }

    let binary_path = dist_root.join(poem_build::dist_binary_name());
    let binary_metadata = std::fs::metadata(&binary_path).map_err(|error| {
        format!(
            "无法读取 release 主二进制 {}：{error}",
            binary_path.display()
        )
    })?;
    if !binary_metadata.is_file() {
        issues.push(format!(
            "release 主二进制不是文件：{}",
            binary_path.display()
        ));
    }
    if binary_metadata.len() == 0 {
        issues.push(t_with_params(
            "release.mainBinaryEmpty",
            &[("path", &binary_path.display().to_string())],
        ));
    }

    Ok(DistReleaseSmoke {
        passed: verification.passed && issues.is_empty(),
        target: target.to_string(),
        binary_path: binary_path.to_string_lossy().replace('\\', "/"),
        artifacts,
        issues,
    })
}

/// 把 dist smoke 结果并入发布计划。
///
/// `plan` 是待发布计划；`smoke` 必须通过后才会写入 artifacts。
/// 该函数不修改 changelog 和发布状态，用于 release gate 前的产物注入。
pub fn apply_dist_release_smoke(
    plan: &mut ReleasePlan,
    smoke: DistReleaseSmoke,
) -> Result<(), String> {
    if !smoke.passed {
        return Err(format!(
            "dist release smoke 未通过：{}",
            smoke.issues.join("; ")
        ));
    }
    plan.artifacts.extend(smoke.artifacts);
    Ok(())
}

/// 发布计划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleasePlan {
    /// 版本号。
    pub version: String,
    /// 通道。
    pub channel: ReleaseChannel,
    /// 灰度规则。
    pub rollout: RolloutRule,
    /// 状态。
    pub status: ReleaseStatus,
    /// artifacts。
    pub artifacts: Vec<ReleaseArtifact>,
    /// changelog 条目。
    pub changelog: Vec<String>,
    /// 是否取消。
    pub cancelled: bool,
    /// 超时。
    pub timeout: Duration,
}

impl ReleasePlan {
    /// 创建发布计划。
    ///
    /// `version` 是版本号；`channel` 是发布通道；`rollout` 是灰度规则。
    pub fn new(version: impl Into<String>, channel: ReleaseChannel, rollout: RolloutRule) -> Self {
        Self {
            version: version.into(),
            channel,
            rollout,
            status: ReleaseStatus::Preparing,
            artifacts: Vec::new(),
            changelog: Vec::new(),
            cancelled: false,
            timeout: Duration::from_secs(2),
        }
    }

    /// 添加 artifact。
    pub fn add_artifact(&mut self, artifact: ReleaseArtifact) {
        self.artifacts.push(artifact);
    }

    /// 添加 changelog 条目。
    pub fn add_changelog_entry(&mut self, entry: impl Into<String>) {
        self.changelog.push(entry.into());
    }

    /// 进入构建状态。
    pub fn start_build(&mut self) -> Result<(), String> {
        if self.cancelled {
            return Err(t("release.publishCancelled").to_string());
        }
        self.status = ReleaseStatus::Building;
        Ok(())
    }

    /// 进入测试状态。
    pub fn start_testing(&mut self) -> Result<(), String> {
        if self.cancelled {
            return Err(t("release.publishCancelled").to_string());
        }
        self.status = ReleaseStatus::Testing;
        Ok(())
    }

    /// 进入监控状态。
    pub fn monitor(&mut self) -> Result<(), String> {
        if self.cancelled {
            return Err(t("release.publishCancelled").to_string());
        }
        let started_at = Instant::now();
        self.status = ReleaseStatus::Monitoring;
        if started_at.elapsed() > self.timeout {
            return Err(t("release.publishMonitorTimeout").to_string());
        }
        Ok(())
    }

    /// 标记为已发布。
    pub fn release(&mut self) -> Result<(), String> {
        if self.cancelled {
            return Err(t("release.publishCancelled").to_string());
        }
        self.status = ReleaseStatus::Released;
        Ok(())
    }

    /// 回滚发布。
    ///
    /// `reason` 是回滚原因；返回回滚摘要。
    pub fn rollback(&mut self, reason: &str) -> String {
        self.status = ReleaseStatus::RolledBack;
        format!("rollback {}: {}", self.version, reason)
    }

    /// 取消发布。
    pub fn cancel(&mut self) {
        self.cancelled = true;
        self.status = ReleaseStatus::Cancelled;
    }

    /// 渲染发布快照。
    pub fn snapshot(&self) -> String {
        format!(
            "version={}, channel={}, rollout={}%, cohort={}, status={:?}, artifacts={}, changelog={}",
            self.version,
            self.channel.name(),
            self.rollout.percent,
            self.rollout.cohort,
            self.status,
            self.artifacts.len(),
            self.changelog.len()
        )
    }

    /// 渲染 changelog。
    pub fn render_changelog(&self) -> String {
        let mut lines = Vec::new();
        lines.push(format!("## {} ({})", self.version, self.channel.name()));
        for entry in &self.changelog {
            lines.push(format!("- {}", entry));
        }
        lines.join("\n")
    }
}

/// 发布审计报告。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAudit {
    /// 是否通过。
    pub passed: bool,
    /// 问题列表。
    pub issues: Vec<String>,
}

/// 审计发布计划。
pub fn audit_release_plan(plan: &ReleasePlan) -> Result<ReleaseAudit, String> {
    Version::parse(&plan.version)?;
    let mut issues = Vec::new();
    if plan.artifacts.is_empty() {
        issues.push(t("release.missingArtifacts").to_string());
    }
    if plan.changelog.is_empty() {
        issues.push(t("release.missingChangelogEntry").to_string());
    }
    for artifact in &plan.artifacts {
        if let Err(err) = artifact.validate() {
            issues.push(err);
        }
    }
    if plan.channel == ReleaseChannel::Stable && plan.rollout.percent == 0 {
        issues.push(t("release.stableRolloutCannotBeZero").to_string());
    }
    Ok(ReleaseAudit {
        passed: issues.is_empty(),
        issues,
    })
}

/// 发布 checklist 项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseChecklist {
    /// 版本 tag 是否就绪。
    pub tag_ready: bool,
    /// artifact 是否齐全。
    pub artifacts_ready: bool,
    /// smoke test 是否通过。
    pub smoke_tests_passed: bool,
    /// 插件兼容性是否通过。
    pub plugin_compatibility_passed: bool,
    /// 监控是否配置。
    pub monitoring_ready: bool,
}

impl ReleaseChecklist {
    /// 是否满足发布门禁。
    pub fn is_ready(&self) -> bool {
        self.tag_ready
            && self.artifacts_ready
            && self.smoke_tests_passed
            && self.plugin_compatibility_passed
            && self.monitoring_ready
    }

    /// 缺失项。
    pub fn missing_items(&self) -> Vec<&'static str> {
        let mut items = Vec::new();
        if !self.tag_ready {
            items.push("tag");
        }
        if !self.artifacts_ready {
            items.push("artifacts");
        }
        if !self.smoke_tests_passed {
            items.push("smoke_tests");
        }
        if !self.plugin_compatibility_passed {
            items.push("plugin_compatibility");
        }
        if !self.monitoring_ready {
            items.push("monitoring");
        }
        items
    }
}

/// 发布验收门禁。
///
/// 该结构用于区分本地 dist smoke 与完整发布验收。完整发布必须覆盖目标平台、
/// 安装 smoke、签名、上传、正式发布和回滚元数据，避免把单机产物校验误判为完成。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAcceptanceChecklist {
    /// 需要验收的目标平台。
    pub required_targets: Vec<String>,
    /// dist 包是否已经通过校验。
    pub dist_package_verified: bool,
    /// release manifest 是否已经通过校验。
    pub release_manifest_verified: bool,
    /// 安装入口 smoke 是否通过。
    pub install_smoke_passed: bool,
    /// 签名是否已经验证。
    pub signatures_verified: bool,
    /// 上传是否已经验证。
    pub upload_verified: bool,
    /// 正式发布是否已经验证。
    pub publish_verified: bool,
    /// 回滚元数据是否已经验证。
    pub rollback_metadata_verified: bool,
    /// changelog 是否已经验证。
    pub changelog_verified: bool,
}

impl ReleaseAcceptanceChecklist {
    /// 创建发布验收门禁。
    pub fn new(required_targets: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            required_targets: required_targets.into_iter().map(Into::into).collect(),
            dist_package_verified: false,
            release_manifest_verified: false,
            install_smoke_passed: false,
            signatures_verified: false,
            upload_verified: false,
            publish_verified: false,
            rollback_metadata_verified: false,
            changelog_verified: false,
        }
    }

    /// 创建只表达本地 dist 已通过的门禁。
    pub fn local_dist_verified(target: impl Into<String>) -> Self {
        Self {
            required_targets: vec![target.into()],
            dist_package_verified: true,
            release_manifest_verified: true,
            install_smoke_passed: false,
            signatures_verified: false,
            upload_verified: false,
            publish_verified: false,
            rollback_metadata_verified: false,
            changelog_verified: false,
        }
    }
}

/// 发布验收审计结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAcceptanceAudit {
    /// 已验收平台数量。
    pub present_targets: Vec<String>,
    /// 缺失平台数量。
    pub missing_targets: Vec<String>,
    /// 阻塞项。
    pub blockers: Vec<String>,
    /// 提示项。
    pub warnings: Vec<String>,
}

impl ReleaseAcceptanceAudit {
    /// 是否完整通过发布验收。
    pub fn is_complete(&self) -> bool {
        self.blockers.is_empty()
    }
}

/// 审计发布验收门禁。
pub fn audit_release_acceptance(
    manifest: &ReleaseManifest,
    checklist: &ReleaseAcceptanceChecklist,
) -> ReleaseAcceptanceAudit {
    let mut present_targets = Vec::new();
    let mut missing_targets = Vec::new();
    let mut blockers = Vec::new();
    let mut warnings = Vec::new();

    if checklist.required_targets.is_empty() {
        blockers.push(t("release.acceptanceMissingRequiredTargets").to_string());
    }

    for target in &checklist.required_targets {
        let has_target_artifact = manifest
            .artifacts
            .iter()
            .any(|artifact| artifact.target == *target);
        if has_target_artifact {
            present_targets.push(target.clone());
        } else {
            missing_targets.push(target.clone());
            blockers.push(t_with_params(
                "release.missingTargetArtifact",
                &[("target", target)],
            ));
        }
    }

    if !checklist.dist_package_verified {
        blockers.push(t("release.distPackageNotVerified").to_string());
    }
    if !checklist.release_manifest_verified {
        blockers.push(t("release.releaseManifestNotVerified").to_string());
    }
    if !checklist.install_smoke_passed {
        blockers.push(t("release.installEntrySmokeNotPassed").to_string());
    }
    if !checklist.signatures_verified {
        blockers.push(t("release.artifactSignatureNotVerified").to_string());
    }
    if !checklist.upload_verified {
        blockers.push(t("release.uploadProcessNotVerified").to_string());
    }
    if !checklist.publish_verified {
        blockers.push(t("release.stableReleaseProcessNotVerified").to_string());
    }
    if !checklist.rollback_metadata_verified {
        blockers.push(t("release.rollbackMetadataNotVerified").to_string());
    }
    if !checklist.changelog_verified {
        blockers.push(t("release.changelogNotVerified").to_string());
    }

    if present_targets.len() == 1 && checklist.required_targets.len() == 1 {
        warnings.push(t("release.singlePlatformOnly").to_string());
    }

    ReleaseAcceptanceAudit {
        present_targets,
        missing_targets,
        blockers,
        warnings,
    }
}

/// 跨平台签名发布证据。
///
/// 该结构对应严格外部 E2E `release_cross_platform_signed_publish` 产出的 JSON 文件，
/// 用于把发布命令生成的机器可读证据下沉到 release crate 校验，而不是只在 xtask 中检查字段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleasePublishEvidence {
    /// 场景名称。
    pub scenario: String,
    /// 成功 marker。
    pub marker: String,
    /// 外部发布验收运行 ID。
    pub run_id: String,
    /// 发布验收 runner 名称。
    pub evidence_runner: String,
    /// 发布验收 runner 版本或 commit。
    pub evidence_runner_version: String,
    /// 已发布目标平台。
    pub targets: Vec<String>,
    /// 已发布产物证据。
    pub artifacts: Vec<ReleasePublishArtifactEvidence>,
    /// 发布版本。
    pub release_version: String,
    /// 发布 commit。
    pub commit_sha: String,
    /// 聚合 artifact manifest SHA-256。
    pub artifact_manifest_sha256: String,
    /// 聚合 artifact manifest 的发布后路径或 URL。
    pub artifact_manifest_path: String,
    /// 发布通道或目标。
    pub publish_channel: String,
    /// 发布目标 URL 或 registry 标识。
    pub publish_destination: String,
    /// 签名是否验证通过。
    pub signatures_verified: bool,
    /// release manifest 是否验证通过。
    pub manifest_verified: bool,
    /// checksum 是否验证通过。
    pub checksums_verified: bool,
    /// 上传是否验证通过。
    pub upload_verified: bool,
    /// 正式发布是否验证通过。
    pub publish_verified: bool,
    /// 安装 smoke 是否通过。
    pub install_smoke_passed: bool,
    /// 回滚元数据是否验证通过。
    pub rollback_metadata_verified: bool,
    /// changelog 是否验证通过。
    pub changelog_verified: bool,
    /// 真实发布验收诊断摘要。
    pub diagnostics: Vec<String>,
}

/// 单个 release artifact 的外部验收证据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleasePublishArtifactEvidence {
    /// 目标平台，必须与 `targets` 中的平台一致。
    pub target: String,
    /// 文件名。
    pub name: String,
    /// 文件 SHA-256。
    pub sha256: String,
    /// 签名摘要或签名文件摘要。
    pub signature: String,
    /// 签名验证器名称，如 signtool/codesign/gpg/cosign。
    pub signature_verifier: String,
    /// 该 artifact 对应的 manifest SHA-256。
    pub manifest_sha256: String,
    /// 下载 URL 或发布后可获取位置。
    pub download_url: String,
    /// 安装 smoke 命令或检查名。
    pub install_smoke: String,
}

/// 跨平台签名发布 runner 的汇总配置。
///
/// 该配置由真实发布环境或 xtask 从环境变量注入，只描述发布元数据和三平台报告路径；
/// 它不会自己证明发布成功，最终仍必须由平台报告和 strict evidence verifier 共同通过。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleasePublishRunnerConfig {
    /// 外部发布验收运行 ID。
    pub run_id: String,
    /// 发布验收 runner 名称。
    pub evidence_runner: String,
    /// 发布验收 runner 版本或 commit。
    pub evidence_runner_version: String,
    /// 发布版本。
    pub release_version: String,
    /// 发布 commit。
    pub commit_sha: String,
    /// 聚合 artifact manifest SHA-256。
    pub artifact_manifest_sha256: String,
    /// 聚合 artifact manifest 的发布后路径或 URL。
    pub artifact_manifest_path: String,
    /// 发布通道。
    pub publish_channel: String,
    /// 发布目标 URL 或 registry。
    pub publish_destination: String,
    /// 回滚元数据是否验证通过。
    pub rollback_metadata_verified: bool,
    /// changelog 是否验证通过。
    pub changelog_verified: bool,
}

/// 单个平台发布 runner 的观测报告。
///
/// Windows、macOS 和 Linux runner 分别产出该报告；聚合器只在三个报告都存在且门禁全通过时
/// 才生成 `release_cross_platform_signed_publish` 的最终 evidence。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleasePublishPlatformReport {
    /// 目标平台，必须是 windows、macos 或 linux。
    pub target: String,
    /// 发布产物文件名。
    pub name: String,
    /// 发布产物 SHA-256。
    pub sha256: String,
    /// 签名摘要、签名文件摘要或平台签名 ticket 摘要。
    pub signature: String,
    /// 真实签名验证器名称或命令。
    pub signature_verifier: String,
    /// 该平台 manifest SHA-256。
    pub manifest_sha256: String,
    /// 发布后下载 URL。
    pub download_url: String,
    /// 下载后安装 smoke 命令或检查名。
    pub install_smoke: String,
    /// 签名是否由真实验证器验证通过。
    pub signatures_verified: bool,
    /// manifest 是否验证通过。
    pub manifest_verified: bool,
    /// checksum 是否验证通过。
    pub checksums_verified: bool,
    /// 上传是否验证通过。
    pub upload_verified: bool,
    /// 发布目标是否验证通过。
    pub publish_verified: bool,
    /// 下载后安装 smoke 是否通过。
    pub install_smoke_passed: bool,
    /// 平台 runner 诊断摘要。
    pub diagnostics: Vec<String>,
}

/// 单个平台签名/发布前置条件探测。
///
/// 该结构不代表发布成功，只代表 runner 在执行真实签名/上传前已经检查到必需工具和凭据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseSigningPrerequisites {
    pub target: String,
    pub available_tools: Vec<String>,
    pub available_credentials: Vec<String>,
}

/// 签名/发布前置条件审计结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseSigningPrerequisiteAudit {
    pub target: String,
    pub required_tools: Vec<String>,
    pub required_credentials: Vec<String>,
    pub missing_tools: Vec<String>,
    pub missing_credentials: Vec<String>,
    pub ready: bool,
}

/// 跨平台签名发布 runner 阻塞报告。
///
/// 缺少凭据、三平台报告、签名工具或下载 smoke 证据时使用该报告 fail-closed；
/// 该报告的 marker 固定为 `publish=blocked`，不能通过最终迁移 verifier。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleasePublishBlockedReport {
    /// 场景名称。
    pub scenario: String,
    /// 阻塞 marker。
    pub marker: String,
    /// 外部发布验收运行 ID。
    pub run_id: String,
    /// 是否阻塞。
    pub blocked: bool,
    /// 阻塞原因。
    pub blockers: Vec<String>,
    /// 诊断摘要。
    pub diagnostics: Vec<String>,
}

impl ReleasePublishEvidence {
    /// 解析发布证据 JSON。
    pub fn from_json(source: &str) -> Result<Self, String> {
        let value: serde_json::Value = serde_json::from_str(source).map_err(|error| {
            t_with_params(
                "release.publishEvidenceJsonInvalid",
                &[("error", &error.to_string())],
            )
        })?;
        reject_template_json(&value, "release publish evidence")?;
        let scenario = required_string(&value, "scenario")?.to_string();
        let marker = required_string(&value, "marker")?.to_string();
        let targets = value
            .get("targets")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| t("release.publishEvidenceMissingTargetsArray"))?
            .iter()
            .map(|target| {
                target
                    .as_str()
                    .filter(|text| !text.trim().is_empty())
                    .map(str::to_string)
                    .ok_or_else(|| t("release.publishEvidenceTargetsMustBeNonEmptyString"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let artifacts = parse_release_publish_artifacts(&value)?;
        let evidence = Self {
            scenario,
            marker,
            run_id: required_string(&value, "run_id")?.to_string(),
            evidence_runner: required_string(&value, "evidence_runner")?.to_string(),
            evidence_runner_version: required_string(&value, "evidence_runner_version")?
                .to_string(),
            targets,
            artifacts,
            release_version: required_string(&value, "release_version")?.to_string(),
            commit_sha: required_string(&value, "commit_sha")?.to_string(),
            artifact_manifest_sha256: required_string(&value, "artifact_manifest_sha256")?
                .to_string(),
            artifact_manifest_path: required_string(&value, "artifact_manifest_path")?.to_string(),
            publish_channel: required_string(&value, "publish_channel")?.to_string(),
            publish_destination: required_string(&value, "publish_destination")?.to_string(),
            signatures_verified: required_bool(&value, "signatures_verified")?,
            manifest_verified: required_bool(&value, "manifest_verified")?,
            checksums_verified: required_bool(&value, "checksums_verified")?,
            upload_verified: required_bool(&value, "upload_verified")?,
            publish_verified: required_bool(&value, "publish_verified")?,
            install_smoke_passed: required_bool(&value, "install_smoke_passed")?,
            rollback_metadata_verified: required_bool(&value, "rollback_metadata_verified")?,
            changelog_verified: required_bool(&value, "changelog_verified")?,
            diagnostics: required_string_array(&value, "diagnostics")?,
        };
        evidence.validate()?;
        Ok(evidence)
    }

    /// 校验发布证据字段。
    pub fn validate(&self) -> Result<(), String> {
        if self.scenario != "release_cross_platform_signed_publish" {
            return Err(format!(
                "release publish evidence scenario 不匹配：{}",
                self.scenario
            ));
        }
        if self.marker != "publish=ok" {
            return Err(format!(
                "release publish evidence marker 不匹配：{}",
                self.marker
            ));
        }
        for (field, value) in [
            ("run_id", &self.run_id),
            ("evidence_runner", &self.evidence_runner),
            ("evidence_runner_version", &self.evidence_runner_version),
            ("release_version", &self.release_version),
            ("commit_sha", &self.commit_sha),
            ("artifact_manifest_sha256", &self.artifact_manifest_sha256),
            ("artifact_manifest_path", &self.artifact_manifest_path),
            ("publish_channel", &self.publish_channel),
            ("publish_destination", &self.publish_destination),
        ] {
            if value.trim().is_empty() {
                return Err(t_with_params(
                    "release.publishEvidenceFieldEmpty",
                    &[("field", field)],
                ));
            }
            reject_release_placeholder_value("release publish evidence", field, value)?;
        }
        if self.artifact_manifest_sha256.len() != 64
            || !self
                .artifact_manifest_sha256
                .chars()
                .all(|ch| ch.is_ascii_hexdigit())
        {
            return Err(
                "release publish evidence artifact_manifest_sha256 必须是 64 位十六进制"
                    .to_string(),
            );
        }
        reject_release_placeholder_sha256(
            "release publish evidence",
            "artifact_manifest_sha256",
            &self.artifact_manifest_sha256,
        )?;
        reject_release_non_external_url(
            "release publish evidence",
            "artifact_manifest_path",
            &self.artifact_manifest_path,
        )?;
        reject_release_non_external_url(
            "release publish evidence",
            "publish_destination",
            &self.publish_destination,
        )?;
        if self.diagnostics.is_empty() || self.diagnostics.iter().any(|item| item.trim().is_empty())
        {
            return Err(t("release.evidenceDiagnosticsMustBeNonEmptyArray").to_string());
        }
        let mut sorted_targets = self.targets.clone();
        sorted_targets.sort();
        sorted_targets.dedup();
        if sorted_targets.len() != self.targets.len() {
            return Err(t("release.evidenceTargetsDuplicatePlatform").to_string());
        }
        if sorted_targets != ["linux", "macos", "windows"] {
            return Err(t("release.evidenceTargetsMustMatchExactly").to_string());
        }
        if self.artifacts.len() != 3 {
            return Err(t("release.evidenceArtifactsMustContainThreePlatforms").to_string());
        }
        for required in ["windows", "macos", "linux"] {
            if !self.targets.iter().any(|target| target == required) {
                return Err(t_with_params(
                    "release.publishEvidenceMissingTarget",
                    &[("required", required)],
                ));
            }
            let artifact = self
                .artifacts
                .iter()
                .find(|artifact| artifact.target == required);
            match artifact {
                Some(artifact) => artifact.validate_for_target()?,
                None => {
                    return Err(format!(
                        "release publish evidence 缺少目标平台 artifact：{required}"
                    ));
                }
            }
        }
        for artifact in &self.artifacts {
            if !self.targets.iter().any(|target| target == &artifact.target) {
                return Err(format!(
                    "release publish evidence artifact 平台不在 targets 中：{}",
                    artifact.target
                ));
            }
        }
        let mut artifact_targets = self
            .artifacts
            .iter()
            .map(|artifact| artifact.target.clone())
            .collect::<Vec<_>>();
        artifact_targets.sort();
        artifact_targets.dedup();
        if artifact_targets.len() != self.artifacts.len() {
            return Err(t("release.evidenceArtifactsDuplicatePlatform").to_string());
        }
        let mut missing = Vec::new();
        if !self.signatures_verified {
            missing.push("signatures_verified");
        }
        if !self.manifest_verified {
            missing.push("manifest_verified");
        }
        if !self.checksums_verified {
            missing.push("checksums_verified");
        }
        if !self.upload_verified {
            missing.push("upload_verified");
        }
        if !self.publish_verified {
            missing.push("publish_verified");
        }
        if !self.install_smoke_passed {
            missing.push("install_smoke_passed");
        }
        if !self.rollback_metadata_verified {
            missing.push("rollback_metadata_verified");
        }
        if !self.changelog_verified {
            missing.push("changelog_verified");
        }
        if !missing.is_empty() {
            return Err(format!(
                "release publish evidence 未满足门禁：{}",
                missing.join(", ")
            ));
        }
        Ok(())
    }

    /// 转成 release acceptance checklist。
    pub fn to_acceptance_checklist(&self) -> ReleaseAcceptanceChecklist {
        ReleaseAcceptanceChecklist {
            required_targets: self.targets.clone(),
            dist_package_verified: self.checksums_verified,
            release_manifest_verified: self.manifest_verified,
            install_smoke_passed: self.install_smoke_passed,
            signatures_verified: self.signatures_verified,
            upload_verified: self.upload_verified,
            publish_verified: self.publish_verified,
            rollback_metadata_verified: self.rollback_metadata_verified,
            changelog_verified: self.changelog_verified,
        }
    }
}

impl ReleasePublishArtifactEvidence {
    /// 校验单个发布产物证据。
    pub fn validate(&self) -> Result<(), String> {
        for (field, value) in [
            ("target", &self.target),
            ("name", &self.name),
            ("sha256", &self.sha256),
            ("signature", &self.signature),
            ("signature_verifier", &self.signature_verifier),
            ("manifest_sha256", &self.manifest_sha256),
            ("download_url", &self.download_url),
            ("install_smoke", &self.install_smoke),
        ] {
            if value.trim().is_empty() {
                return Err(format!(
                    "release publish evidence artifact {} 字段不能为空：{field}",
                    self.target
                ));
            }
            reject_release_placeholder_value("release publish evidence artifact", field, value)?;
        }
        if self.sha256.len() != 64 || !self.sha256.chars().all(|ch| ch.is_ascii_hexdigit()) {
            return Err(format!(
                "release publish evidence artifact {} sha256 必须是 64 位十六进制",
                self.target
            ));
        }
        reject_release_placeholder_sha256(
            "release publish evidence artifact",
            "sha256",
            &self.sha256,
        )?;
        if self.manifest_sha256.len() != 64
            || !self
                .manifest_sha256
                .chars()
                .all(|ch| ch.is_ascii_hexdigit())
        {
            return Err(format!(
                "release publish evidence artifact {} manifest_sha256 必须是 64 位十六进制",
                self.target
            ));
        }
        reject_release_placeholder_sha256(
            "release publish evidence artifact",
            "manifest_sha256",
            &self.manifest_sha256,
        )?;
        reject_release_non_external_url(
            "release publish evidence artifact",
            "download_url",
            &self.download_url,
        )?;
        Ok(())
    }

    /// 校验 artifact 证据和目标平台签名验证器匹配。
    fn validate_for_target(&self) -> Result<(), String> {
        self.validate()?;
        let required_verifier = match self.target.as_str() {
            "windows" => "signtool",
            "macos" => "codesign",
            "linux" => "gpg",
            other => {
                return Err(format!(
                    "release publish evidence artifact target 不支持：{other}"
                ));
            }
        };
        let verifier = self.signature_verifier.to_ascii_lowercase();
        if !verifier.contains(required_verifier) {
            return Err(format!(
                "release publish evidence artifact {} signature_verifier 必须包含 {}",
                self.target, required_verifier
            ));
        }
        Ok(())
    }
}

impl ReleasePublishPlatformReport {
    /// 从单个平台 runner JSON 解析发布报告。
    pub fn from_json(source: &str) -> Result<Self, String> {
        let value: serde_json::Value = serde_json::from_str(source).map_err(|error| {
            t_with_params(
                "release.platformReportJsonInvalid",
                &[("error", &error.to_string())],
            )
        })?;
        reject_template_json(&value, "release platform report")?;
        let report = Self {
            target: required_string(&value, "target")?.to_string(),
            name: required_string(&value, "name")?.to_string(),
            sha256: required_string(&value, "sha256")?.to_string(),
            signature: required_string(&value, "signature")?.to_string(),
            signature_verifier: required_string(&value, "signature_verifier")?.to_string(),
            manifest_sha256: required_string(&value, "manifest_sha256")?.to_string(),
            download_url: required_string(&value, "download_url")?.to_string(),
            install_smoke: required_string(&value, "install_smoke")?.to_string(),
            signatures_verified: required_bool(&value, "signatures_verified")?,
            manifest_verified: required_bool(&value, "manifest_verified")?,
            checksums_verified: required_bool(&value, "checksums_verified")?,
            upload_verified: required_bool(&value, "upload_verified")?,
            publish_verified: required_bool(&value, "publish_verified")?,
            install_smoke_passed: required_bool(&value, "install_smoke_passed")?,
            diagnostics: required_string_array(&value, "diagnostics")?,
        };
        report.validate()?;
        Ok(report)
    }

    /// 校验单个平台发布报告。
    pub fn validate(&self) -> Result<(), String> {
        match self.target.as_str() {
            "windows" | "macos" | "linux" => {}
            other => {
                return Err(t_with_params(
                    "release.platformReportTargetUnsupported",
                    &[("target", other)],
                ));
            }
        }
        self.to_artifact_evidence().validate_for_target()?;
        if self.diagnostics.is_empty() || self.diagnostics.iter().any(|item| item.trim().is_empty())
        {
            return Err(t("release.platformReportDiagnosticsMustBeNonEmptyArray").to_string());
        }
        for item in &self.diagnostics {
            reject_release_placeholder_value("release platform report", "diagnostics", item)?;
        }
        Ok(())
    }

    /// 转换为最终 release evidence 中的 artifact 证据。
    pub fn to_artifact_evidence(&self) -> ReleasePublishArtifactEvidence {
        ReleasePublishArtifactEvidence {
            target: self.target.clone(),
            name: self.name.clone(),
            sha256: self.sha256.clone(),
            signature: self.signature.clone(),
            signature_verifier: self.signature_verifier.clone(),
            manifest_sha256: self.manifest_sha256.clone(),
            download_url: self.download_url.clone(),
            install_smoke: self.install_smoke.clone(),
        }
    }

    /// 返回该平台未通过的发布门禁。
    pub fn blockers(&self) -> Vec<String> {
        let mut blockers = Vec::new();
        if !self.signatures_verified {
            blockers.push(format!("{}:signatures_verified=false", self.target));
        }
        if !self.manifest_verified {
            blockers.push(format!("{}:manifest_verified=false", self.target));
        }
        if !self.checksums_verified {
            blockers.push(format!("{}:checksums_verified=false", self.target));
        }
        if !self.upload_verified {
            blockers.push(format!("{}:upload_verified=false", self.target));
        }
        if !self.publish_verified {
            blockers.push(format!("{}:publish_verified=false", self.target));
        }
        if !self.install_smoke_passed {
            blockers.push(format!("{}:install_smoke_passed=false", self.target));
        }
        blockers
    }
}

impl ReleaseSigningPrerequisites {
    /// 审计单平台签名/发布前置条件。
    pub fn audit(&self) -> Result<ReleaseSigningPrerequisiteAudit, String> {
        let (required_tools, required_credentials): (&[&str], &[&str]) = match self.target.as_str()
        {
            "windows" => (&["signtool"], &["WINDOWS_SIGNING_CERT"]),
            "macos" => (
                &["codesign", "notarytool"],
                &["APPLE_DEVELOPER_ID_APPLICATION", "APPLE_NOTARYTOOL_PROFILE"],
            ),
            "linux" => (&["gpg"], &["GPG_SIGNING_KEY"]),
            other => {
                return Err(format!(
                    "release signing prerequisites target 不支持：{other}"
                ));
            }
        };
        let available_tools = self
            .available_tools
            .iter()
            .map(|tool| tool.to_ascii_lowercase())
            .collect::<Vec<_>>();
        let available_credentials = self
            .available_credentials
            .iter()
            .map(|credential| credential.to_ascii_uppercase())
            .collect::<Vec<_>>();
        let missing_tools = required_tools
            .iter()
            .filter(|tool| !available_tools.iter().any(|actual| actual == **tool))
            .map(|tool| (*tool).to_string())
            .collect::<Vec<_>>();
        let missing_credentials = required_credentials
            .iter()
            .filter(|credential| {
                !available_credentials
                    .iter()
                    .any(|actual| actual == **credential)
            })
            .map(|credential| (*credential).to_string())
            .collect::<Vec<_>>();
        let ready = missing_tools.is_empty() && missing_credentials.is_empty();
        Ok(ReleaseSigningPrerequisiteAudit {
            target: self.target.clone(),
            required_tools: required_tools
                .iter()
                .map(|tool| (*tool).to_string())
                .collect(),
            required_credentials: required_credentials
                .iter()
                .map(|credential| (*credential).to_string())
                .collect(),
            missing_tools,
            missing_credentials,
            ready,
        })
    }
}

/// 拒绝 fixture/template JSON 被误用为真实 E2E 证据。
fn reject_template_json(value: &serde_json::Value, label: &str) -> Result<(), String> {
    if value
        .get("template")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        return Err(format!(
            "{label} 不能使用 template:true 占位文件作为真实证据"
        ));
    }
    Ok(())
}

/// 拒绝 release 证据中明显来自模板的占位文本。
fn reject_release_placeholder_value(label: &str, field: &str, value: &str) -> Result<(), String> {
    let lower = value.trim().to_ascii_lowercase();
    if lower.starts_with("fill-")
        || lower.contains("fill-real")
        || lower.contains("<evidence")
        || lower.contains("<report")
        || lower.contains("<artifact")
        || lower.contains("template")
        || lower.contains("填入")
        || lower.contains("占位")
    {
        return Err(format!(
            "{label} {field} 不能使用模板占位文本：{}",
            value.trim()
        ));
    }
    Ok(())
}

fn reject_release_placeholder_sha256(label: &str, field: &str, value: &str) -> Result<(), String> {
    if value
        .chars()
        .next()
        .map(|first| value.chars().all(|ch| ch == first))
        .unwrap_or(false)
    {
        return Err(format!(
            "{label} {field} 不能使用重复字符占位 sha256：{}",
            value.trim()
        ));
    }
    Ok(())
}

fn reject_release_non_external_url(label: &str, field: &str, value: &str) -> Result<(), String> {
    let lower = value.trim().to_ascii_lowercase();
    if lower.contains("example.invalid")
        || lower.contains("localhost")
        || lower.contains("127.0.0.1")
        || lower.contains("file://")
    {
        return Err(format!(
            "{label} {field} 必须指向真实外部发布/下载位置，不能使用本地或示例 URL：{}",
            value.trim()
        ));
    }
    Ok(())
}

impl ReleasePublishBlockedReport {
    /// 创建发布阻塞报告。
    pub fn new(run_id: impl Into<String>, blockers: Vec<String>, diagnostics: Vec<String>) -> Self {
        Self {
            scenario: "release_cross_platform_signed_publish".to_string(),
            marker: "publish=blocked".to_string(),
            run_id: run_id.into(),
            blocked: true,
            blockers,
            diagnostics,
        }
    }

    /// 渲染为稳定 JSON。
    pub fn to_json(&self) -> String {
        serde_json::json!({
            "scenario": self.scenario,
            "marker": self.marker,
            "run_id": self.run_id,
            "blocked": self.blocked,
            "blockers": self.blockers,
            "diagnostics": self.diagnostics,
        })
        .to_string()
    }
}

/// 从三平台真实 runner 报告聚合最终签名发布 evidence。
pub fn render_release_publish_evidence_from_platform_reports(
    config: &ReleasePublishRunnerConfig,
    reports: &[ReleasePublishPlatformReport],
) -> Result<String, Box<ReleasePublishBlockedReport>> {
    let mut blockers = Vec::new();
    let mut diagnostics = vec![
        format!("release_runner={}", config.evidence_runner),
        format!("release_runner_version={}", config.evidence_runner_version),
    ];
    for (field, value) in [
        ("run_id", &config.run_id),
        ("evidence_runner", &config.evidence_runner),
        ("evidence_runner_version", &config.evidence_runner_version),
        ("release_version", &config.release_version),
        ("commit_sha", &config.commit_sha),
        ("artifact_manifest_sha256", &config.artifact_manifest_sha256),
        ("artifact_manifest_path", &config.artifact_manifest_path),
        ("publish_channel", &config.publish_channel),
        ("publish_destination", &config.publish_destination),
    ] {
        if value.trim().is_empty() {
            blockers.push(format!("missing_config:{field}"));
        }
    }
    if config.artifact_manifest_sha256.len() != 64
        || !config
            .artifact_manifest_sha256
            .chars()
            .all(|ch| ch.is_ascii_hexdigit())
    {
        blockers.push("invalid_config:artifact_manifest_sha256".to_string());
    }
    if !config.rollback_metadata_verified {
        blockers.push("rollback_metadata_verified=false".to_string());
    }
    if !config.changelog_verified {
        blockers.push("changelog_verified=false".to_string());
    }

    let mut reports_by_target = BTreeMap::new();
    for report in reports {
        if reports_by_target
            .insert(report.target.clone(), report.clone())
            .is_some()
        {
            blockers.push(format!("duplicate_platform_report:{}", report.target));
        }
        blockers.extend(report.blockers());
        diagnostics.extend(
            report
                .diagnostics
                .iter()
                .map(|item| format!("{}:{item}", report.target)),
        );
    }
    for required in ["windows", "macos", "linux"] {
        if !reports_by_target.contains_key(required) {
            blockers.push(format!("missing_platform_report:{required}"));
        }
    }

    if !blockers.is_empty() {
        return Err(Box::new(ReleasePublishBlockedReport::new(
            config.run_id.clone(),
            blockers,
            diagnostics,
        )));
    }

    let artifacts = ["windows", "macos", "linux"]
        .into_iter()
        .filter_map(|target| reports_by_target.get(target))
        .map(ReleasePublishPlatformReport::to_artifact_evidence)
        .collect::<Vec<_>>();
    let evidence_value = serde_json::json!({
        "scenario": "release_cross_platform_signed_publish",
        "marker": "publish=ok",
        "run_id": config.run_id,
        "evidence_runner": config.evidence_runner,
        "evidence_runner_version": config.evidence_runner_version,
        "release_version": config.release_version,
        "commit_sha": config.commit_sha,
        "artifact_manifest_sha256": config.artifact_manifest_sha256,
        "artifact_manifest_path": config.artifact_manifest_path,
        "publish_channel": config.publish_channel,
        "publish_destination": config.publish_destination,
        "targets": ["windows", "macos", "linux"],
        "artifacts": artifacts.iter().map(|artifact| {
            serde_json::json!({
                "target": artifact.target,
                "name": artifact.name,
                "sha256": artifact.sha256,
                "signature": artifact.signature,
                "signature_verifier": artifact.signature_verifier,
                "manifest_sha256": artifact.manifest_sha256,
                "download_url": artifact.download_url,
                "install_smoke": artifact.install_smoke,
            })
        }).collect::<Vec<_>>(),
        "signatures_verified": true,
        "manifest_verified": true,
        "checksums_verified": true,
        "upload_verified": true,
        "publish_verified": true,
        "install_smoke_passed": true,
        "rollback_metadata_verified": true,
        "changelog_verified": true,
        "diagnostics": diagnostics,
    });
    let evidence = evidence_value.to_string();
    verify_release_publish_evidence_json(&evidence).map_err(|error| {
        ReleasePublishBlockedReport::new(
            config.run_id.clone(),
            vec![format!("final_evidence_verification_failed:{error}")],
            vec![t("release.finalEvidenceFailedStrictVerifier").to_string()],
        )
    })?;
    Ok(evidence)
}

/// 渲染跨平台签名发布 runner 阻塞报告 JSON。
pub fn render_release_publish_blocked_report_json(
    run_id: impl Into<String>,
    blockers: Vec<String>,
    diagnostics: Vec<String>,
) -> String {
    ReleasePublishBlockedReport::new(run_id, blockers, diagnostics).to_json()
}

/// 解析发布产物证据数组。
fn parse_release_publish_artifacts(
    value: &serde_json::Value,
) -> Result<Vec<ReleasePublishArtifactEvidence>, String> {
    let artifacts = value
        .get("artifacts")
        .and_then(serde_json::Value::as_array)
        .filter(|items| !items.is_empty())
        .ok_or_else(|| t("release.evidenceMissingNonEmptyArtifacts").to_string())?;
    artifacts
        .iter()
        .enumerate()
        .map(|(index, item)| {
            Ok(ReleasePublishArtifactEvidence {
                target: required_string(item, "target")
                    .map_err(|error| format!("artifacts[{index}] {error}"))?
                    .to_string(),
                name: required_string(item, "name")
                    .map_err(|error| format!("artifacts[{index}] {error}"))?
                    .to_string(),
                sha256: required_string(item, "sha256")
                    .map_err(|error| format!("artifacts[{index}] {error}"))?
                    .to_string(),
                signature: required_string(item, "signature")
                    .map_err(|error| format!("artifacts[{index}] {error}"))?
                    .to_string(),
                signature_verifier: required_string(item, "signature_verifier")
                    .map_err(|error| format!("artifacts[{index}] {error}"))?
                    .to_string(),
                manifest_sha256: required_string(item, "manifest_sha256")
                    .map_err(|error| format!("artifacts[{index}] {error}"))?
                    .to_string(),
                download_url: required_string(item, "download_url")
                    .map_err(|error| format!("artifacts[{index}] {error}"))?
                    .to_string(),
                install_smoke: required_string(item, "install_smoke")
                    .map_err(|error| format!("artifacts[{index}] {error}"))?
                    .to_string(),
            })
        })
        .collect()
}

/// 读取非空字符串数组字段。
fn required_string_array(value: &serde_json::Value, field: &str) -> Result<Vec<String>, String> {
    let items = value
        .get(field)
        .and_then(serde_json::Value::as_array)
        .filter(|items| !items.is_empty())
        .ok_or_else(|| {
            t_with_params(
                "release.publishEvidenceMissingArrayField",
                &[("field", field)],
            )
        })?;
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            item.as_str()
                .filter(|text| !text.trim().is_empty())
                .map(str::to_string)
                .ok_or_else(|| {
                    t_with_params(
                        "release.publishEvidenceFieldMustBeNonEmptyString",
                        &[("field", field), ("index", &index.to_string())],
                    )
                })
        })
        .collect()
}

/// 校验跨平台签名发布证据，并返回 release acceptance checklist。
pub fn verify_release_publish_evidence_json(
    source: &str,
) -> Result<ReleaseAcceptanceChecklist, String> {
    let evidence = ReleasePublishEvidence::from_json(source)?;
    Ok(evidence.to_acceptance_checklist())
}

/// 旧版 update 诊断出的安装类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateInstallationType {
    /// 本地 npm 安装。
    NpmLocal,
    /// 全局 npm 安装。
    NpmGlobal,
    /// native installer 安装。
    Native,
    /// 系统包管理器安装。
    PackageManager,
    /// 开发构建。
    Development,
    /// 未知安装方式。
    Unknown,
}

/// 旧版全局配置中的安装方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateInstallMethod {
    /// 本地安装。
    Local,
    /// 全局安装。
    Global,
    /// native 安装。
    Native,
    /// 未知。
    Unknown,
}

impl UpdateInstallMethod {
    /// 返回旧版配置字符串。
    pub fn label(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Global => "global",
            Self::Native => "native",
            Self::Unknown => "unknown",
        }
    }
}

/// 旧版 update 支持识别的包管理器。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdatePackageManager {
    /// Homebrew。
    Homebrew,
    /// winget。
    Winget,
    /// apk。
    Apk,
    /// 其他包管理器。
    Other,
}

impl UpdatePackageManager {
    /// 返回旧版提示命令。
    pub fn upgrade_command(self) -> Option<&'static str> {
        match self {
            Self::Homebrew => Some("brew upgrade poem-code"),
            Self::Winget => Some("winget upgrade PoemAI.PoemCode"),
            Self::Apk => Some("apk upgrade poem-code"),
            Self::Other => None,
        }
    }
}

/// update 路由输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateRouteContext {
    /// 诊断出的当前安装类型。
    pub installation_type: UpdateInstallationType,
    /// 配置中的安装方式。
    pub configured_install_method: Option<UpdateInstallMethod>,
    /// doctor 诊断映射出的配置安装方式。
    pub diagnostic_config_install_method: Option<UpdateInstallMethod>,
    /// 包管理器类型。
    pub package_manager: Option<UpdatePackageManager>,
    /// unknown 安装类型时，磁盘探测是否存在 local installation。
    pub local_installation_exists: Option<bool>,
}

impl UpdateRouteContext {
    /// 创建 update 路由输入。
    pub fn new(installation_type: UpdateInstallationType) -> Self {
        Self {
            installation_type,
            configured_install_method: None,
            diagnostic_config_install_method: None,
            package_manager: None,
            local_installation_exists: None,
        }
    }
}

/// update 执行动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateRouteAction {
    /// 写入配置安装方式。
    SetConfigInstallMethod(UpdateInstallMethod),
    /// 因开发构建终止。
    AbortDevelopmentBuild,
    /// 提示用户使用包管理器更新。
    PackageManagerInstruction {
        /// 包管理器。
        package_manager: UpdatePackageManager,
        /// 可展示的升级命令。
        command: Option<String>,
    },
    /// 当前安装是 native，交给 native installer。
    NativeUpdate,
    /// 删除 native symlink。
    RemoveNativeSymlink,
    /// 使用 npm local 更新。
    NpmLocalUpdate,
    /// 使用 npm global 更新。
    NpmGlobalUpdate,
    /// unknown 安装方式触发本地/全局 fallback。
    UnknownInstallFallback {
        /// fallback 是否走 local 更新。
        use_local_update: bool,
    },
    /// 当前安装方式不能由 update 命令处理。
    CannotUpdate(UpdateInstallationType),
}

/// update 路由计划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateRoutePlan {
    /// 顺序动作。
    pub actions: Vec<UpdateRouteAction>,
    /// 用户可见警告。
    pub warnings: Vec<String>,
    /// 最终 update method 名称。
    pub update_method_name: Option<String>,
}

/// 规划旧版 `cli/update.ts` 的安装方式路由。
///
/// 该函数只迁移确定性分支：配置安装方式补写、开发构建/package-manager/native/npm
/// 分流、config/reality mismatch 修正，以及 unknown 安装时的 local/global fallback。
/// 它不访问 npm registry、不执行安装、不删除 symlink。
pub fn plan_update_route(context: &UpdateRouteContext) -> UpdateRoutePlan {
    let mut actions = Vec::new();
    let mut warnings = Vec::new();

    if context.configured_install_method.is_none()
        && context.installation_type != UpdateInstallationType::PackageManager
    {
        actions.push(UpdateRouteAction::SetConfigInstallMethod(
            install_method_from_installation_type(context.installation_type),
        ));
    }

    if context.installation_type == UpdateInstallationType::Development {
        actions.push(UpdateRouteAction::AbortDevelopmentBuild);
        return UpdateRoutePlan {
            actions,
            warnings,
            update_method_name: None,
        };
    }

    if context.installation_type == UpdateInstallationType::PackageManager {
        let package_manager = context
            .package_manager
            .unwrap_or(UpdatePackageManager::Other);
        actions.push(UpdateRouteAction::PackageManagerInstruction {
            package_manager,
            command: package_manager.upgrade_command().map(str::to_string),
        });
        return UpdateRoutePlan {
            actions,
            warnings,
            update_method_name: None,
        };
    }

    if let (Some(configured), Some(diagnostic)) = (
        context.configured_install_method,
        context.diagnostic_config_install_method,
    ) && diagnostic != UpdateInstallMethod::Unknown
        && configured != diagnostic
    {
        warnings.push(format!(
            "Configuration mismatch: config expects {}, currently running {}",
            configured.label(),
            diagnostic.label()
        ));
        actions.push(UpdateRouteAction::SetConfigInstallMethod(diagnostic));
    }

    if context.installation_type == UpdateInstallationType::Native {
        actions.push(UpdateRouteAction::NativeUpdate);
        return UpdateRoutePlan {
            actions,
            warnings,
            update_method_name: Some("native".to_string()),
        };
    }

    if context.configured_install_method != Some(UpdateInstallMethod::Native) {
        actions.push(UpdateRouteAction::RemoveNativeSymlink);
    }

    let (method_name, action) = match context.installation_type {
        UpdateInstallationType::NpmLocal => {
            ("local".to_string(), UpdateRouteAction::NpmLocalUpdate)
        }
        UpdateInstallationType::NpmGlobal => {
            ("global".to_string(), UpdateRouteAction::NpmGlobalUpdate)
        }
        UpdateInstallationType::Unknown => {
            let use_local_update = context.local_installation_exists.unwrap_or(false);
            warnings.push("Could not determine installation type".to_string());
            (
                if use_local_update { "local" } else { "global" }.to_string(),
                UpdateRouteAction::UnknownInstallFallback { use_local_update },
            )
        }
        other => {
            actions.push(UpdateRouteAction::CannotUpdate(other));
            return UpdateRoutePlan {
                actions,
                warnings,
                update_method_name: None,
            };
        }
    };
    actions.push(action);
    UpdateRoutePlan {
        actions,
        warnings,
        update_method_name: Some(method_name),
    }
}

fn install_method_from_installation_type(
    installation_type: UpdateInstallationType,
) -> UpdateInstallMethod {
    match installation_type {
        UpdateInstallationType::NpmLocal => UpdateInstallMethod::Local,
        UpdateInstallationType::NpmGlobal => UpdateInstallMethod::Global,
        UpdateInstallationType::Native => UpdateInstallMethod::Native,
        _ => UpdateInstallMethod::Unknown,
    }
}

/// native installer 支持的自动更新通道。
///
/// TS 对照：`src/utils/config.ts` 的 `ReleaseChannel = 'stable' | 'latest'`，
/// 以及 `src/utils/nativeInstaller/download.ts` 的 `getLatestVersion()` 通道校验。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeInstallerChannel {
    /// 最新通道。
    Latest,
    /// 稳定通道。
    Stable,
}

impl NativeInstallerChannel {
    /// 返回旧版通道字符串。
    pub fn label(self) -> &'static str {
        match self {
            Self::Latest => "latest",
            Self::Stable => "stable",
        }
    }
}

/// native installer 版本请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeInstallerVersionRequest {
    /// 显式版本号，已经去掉可选的 `v` 前缀。
    DirectVersion(String),
    /// 需要远端查询的自动更新通道。
    Channel(NativeInstallerChannel),
}

/// native installer 版本查询来源。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeInstallerVersionSource {
    /// 直接使用调用方传入的显式版本号。
    DirectVersion {
        /// 已归一化版本号。
        version: String,
    },
    /// ant 用户从 Artifactory npm tag 查询。
    Artifactory {
        /// npm dist-tag。
        npm_tag: String,
    },
    /// 外部用户从二进制仓库通道文件查询。
    BinaryRepo {
        /// GCS/二进制仓库通道名。
        channel: String,
    },
}

/// 解析旧版 native installer 的 channel-or-version 参数。
///
/// `input` 是用户配置或调用方传入的 `stable`、`latest` 或显式版本号；
/// `allow_test_versions` 对齐 TS 的 `feature('ALLOW_TEST_VERSIONS')`。
/// 函数只执行本地判定，不访问网络。
pub fn parse_native_installer_version_request(
    input: &str,
    allow_test_versions: bool,
) -> Result<NativeInstallerVersionRequest, String> {
    let trimmed = input.trim();
    if let Some(normalized) = normalize_native_installer_semver(trimmed) {
        if normalized.starts_with("99.99.") && !allow_test_versions {
            return Err(format!(
                "Version {normalized} is not available for installation. Use 'stable' or 'latest'."
            ));
        }
        return Ok(NativeInstallerVersionRequest::DirectVersion(normalized));
    }

    match trimmed {
        "latest" => Ok(NativeInstallerVersionRequest::Channel(
            NativeInstallerChannel::Latest,
        )),
        "stable" => Ok(NativeInstallerVersionRequest::Channel(
            NativeInstallerChannel::Stable,
        )),
        _ => Err(format!(
            "Invalid channel: {input}. Use 'stable' or 'latest'"
        )),
    }
}

/// 规划旧版 native installer 的版本查询来源。
///
/// `input` 是 channel-or-version 参数；`user_type` 对齐 `process.env.USER_TYPE`，
/// 只有值为 `ant` 时走 Artifactory，其余情况走二进制仓库。
/// 该函数不执行 `npm view` 或 HTTP 请求，只返回后续执行器应使用的来源。
pub fn plan_native_installer_version_source(
    input: &str,
    user_type: Option<&str>,
    allow_test_versions: bool,
) -> Result<NativeInstallerVersionSource, String> {
    match parse_native_installer_version_request(input, allow_test_versions)? {
        NativeInstallerVersionRequest::DirectVersion(version) => {
            Ok(NativeInstallerVersionSource::DirectVersion { version })
        }
        NativeInstallerVersionRequest::Channel(channel) => {
            if user_type == Some("ant") {
                Ok(NativeInstallerVersionSource::Artifactory {
                    npm_tag: channel.label().to_string(),
                })
            } else {
                Ok(NativeInstallerVersionSource::BinaryRepo {
                    channel: channel.label().to_string(),
                })
            }
        }
    }
}

/// 归一化旧版 native installer 接受的显式 semver。
///
/// 返回值去掉可选 `v` 前缀；匹配规则对齐 TS 正则
/// `/^v?\d+\.\d+\.\d+(-\S+)?$/`，允许 `1.0.30-dev.shaf4937ce`
/// 这样的内部预发布版本。
fn normalize_native_installer_semver(input: &str) -> Option<String> {
    let body = input.strip_prefix('v').unwrap_or(input);
    let (version_part, suffix) = match body.split_once('-') {
        Some((version_part, suffix)) => (version_part, Some(suffix)),
        None => (body, None),
    };
    if let Some(suffix) = suffix
        && (suffix.is_empty() || suffix.chars().any(char::is_whitespace))
    {
        return None;
    }
    let parts: Vec<&str> = version_part.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    if parts
        .iter()
        .any(|part| part.is_empty() || !part.chars().all(|ch| ch.is_ascii_digit()))
    {
        return None;
    }
    Some(body.to_string())
}

/// Changelog 生成器。
#[derive(Debug, Clone)]
pub struct ChangelogGenerator {
    /// 版本号。
    pub version: String,
    /// 条目分类。
    pub categories: BTreeMap<String, Vec<String>>,
}

impl ChangelogGenerator {
    /// 创建 changelog 生成器。
    ///
    /// `version` 是版本号。
    pub fn new(version: impl Into<String>) -> Self {
        Self {
            version: version.into(),
            categories: BTreeMap::new(),
        }
    }

    /// 添加条目。
    ///
    /// `category` 是分类（如 "Features"、"Bug Fixes"）；`entry` 是条目内容。
    pub fn add(&mut self, category: impl Into<String>, entry: impl Into<String>) {
        self.categories
            .entry(category.into())
            .or_default()
            .push(entry.into());
    }

    /// 渲染 changelog。
    pub fn render(&self) -> String {
        let mut lines = Vec::new();
        lines.push(format!("## {}", self.version));
        lines.push(String::new());
        for (category, entries) in &self.categories {
            lines.push(format!("### {}", category));
            for entry in entries {
                lines.push(format!("- {}", entry));
            }
            lines.push(String::new());
        }
        lines.join("\n")
    }
}

/// 版本号解析。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    /// 主版本号。
    pub major: u32,
    /// 次版本号。
    pub minor: u32,
    /// 补丁版本号。
    pub patch: u32,
    /// 预发布标签。
    pub pre_release: Option<String>,
}

impl Version {
    /// 解析版本号。
    ///
    /// `version` 是版本号字符串（如 "1.2.3" 或 "1.2.3-rc.1"）。
    pub fn parse(version: &str) -> Result<Self, String> {
        let parts: Vec<&str> = version.split('-').collect();
        let version_part = parts[0];
        let pre_release = if parts.len() > 1 {
            Some(parts[1..].join("-"))
        } else {
            None
        };
        let nums: Vec<u32> = version_part
            .split('.')
            .map(|s| {
                s.parse()
                    .map_err(|_| t_with_params("release.invalidVersionNumber", &[("version", s)]))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if nums.len() != 3 {
            return Err(t_with_params(
                "release.versionIncomplete",
                &[("version", &version.to_string())],
            ));
        }
        Ok(Self {
            major: nums[0],
            minor: nums[1],
            patch: nums[2],
            pre_release,
        })
    }

    /// 判断是否为预发布版本。
    pub fn is_pre_release(&self) -> bool {
        self.pre_release.is_some()
    }

    /// 比较版本，不包含复杂 semver 预发布权重，只用于 release notes 排序。
    pub fn cmp_base(&self, other: &Self) -> std::cmp::Ordering {
        (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch))
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if let Some(pre) = &self.pre_release {
            write!(f, "-{}", pre)?;
        }
        Ok(())
    }
}

/// 签名验证结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureVerification {
    /// 文件路径。
    pub file: String,
    /// 是否有效。
    pub valid: bool,
    /// 签名者。
    pub signer: Option<String>,
    /// 错误信息。
    pub error: Option<String>,
}

/// 解析 markdown changelog：`## 1.2.3` 下的 `- item`。
pub fn parse_changelog(content: &str) -> BTreeMap<String, Vec<String>> {
    let mut result = BTreeMap::new();
    let mut current: Option<String> = None;
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(header) = trimmed.strip_prefix("## ") {
            let version = header.split(" - ").next().unwrap_or(header).trim();
            if Version::parse(version).is_ok() {
                current = Some(version.to_string());
                result.entry(version.to_string()).or_insert_with(Vec::new);
            } else {
                current = None;
            }
            continue;
        }
        if let (Some(version), Some(note)) = (&current, trimmed.strip_prefix("- ")) {
            let note = note.trim();
            if !note.is_empty() {
                result
                    .entry(version.clone())
                    .or_insert_with(Vec::new)
                    .push(note.to_string());
            }
        }
    }
    result.retain(|_, notes| !notes.is_empty());
    result
}

/// 获取最近 release notes，最多返回 `limit` 条。
pub fn recent_release_notes(
    current_version: &str,
    previous_version: Option<&str>,
    changelog: &str,
    limit: usize,
) -> Vec<String> {
    let Ok(current) = Version::parse(current_version) else {
        return Vec::new();
    };
    let previous = previous_version.and_then(|v| Version::parse(v).ok());
    let mut versions: Vec<(Version, Vec<String>)> = parse_changelog(changelog)
        .into_iter()
        .filter_map(|(version, notes)| Version::parse(&version).ok().map(|v| (v, notes)))
        .filter(|(version, _)| {
            version.cmp_base(&current) != std::cmp::Ordering::Greater
                && previous
                    .as_ref()
                    .is_none_or(|prev| version.cmp_base(prev) == std::cmp::Ordering::Greater)
        })
        .collect();
    versions.sort_by(|(a, _), (b, _)| b.cmp_base(a));
    versions
        .into_iter()
        .flat_map(|(_, notes)| notes)
        .take(limit)
        .collect()
}

/// 聚合签名验证结果。
pub fn signature_audit(results: &[SignatureVerification]) -> ReleaseAudit {
    let issues: Vec<String> = results
        .iter()
        .filter(|r| !r.valid)
        .map(|r| {
            format!(
                "{}: {}",
                r.file,
                r.error.as_deref().unwrap_or("签名验证失败")
            )
        })
        .collect();
    ReleaseAudit {
        passed: issues.is_empty(),
        issues,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验发布计划状态转换。
    #[test]
    fn release_plan_state_transitions() {
        let rollout = RolloutRule::new(10, "internal", Duration::from_hours(24)).unwrap();
        let mut plan = ReleasePlan::new("0.1.0-rc.1", ReleaseChannel::Rc, rollout);
        plan.start_build().unwrap();
        assert_eq!(plan.status, ReleaseStatus::Building);
        plan.start_testing().unwrap();
        assert_eq!(plan.status, ReleaseStatus::Testing);
        plan.monitor().unwrap();
        assert_eq!(plan.status, ReleaseStatus::Monitoring);
        plan.release().unwrap();
        assert_eq!(plan.status, ReleaseStatus::Released);
    }

    /// 校验回滚。
    #[test]
    fn release_plan_rollback() {
        let rollout = RolloutRule::new(10, "internal", Duration::from_hours(24)).unwrap();
        let mut plan = ReleasePlan::new("0.1.0", ReleaseChannel::Stable, rollout);
        let result = plan.rollback("failed check");
        assert!(result.contains("failed check"));
        assert_eq!(plan.status, ReleaseStatus::RolledBack);
    }

    /// 校验取消发布。
    #[test]
    fn release_plan_cancel() {
        let rollout = RolloutRule::new(10, "internal", Duration::from_hours(24)).unwrap();
        let mut plan = ReleasePlan::new("0.1.0", ReleaseChannel::Stable, rollout);
        plan.cancel();
        assert!(plan.cancelled);
        assert_eq!(plan.status, ReleaseStatus::Cancelled);
        assert!(plan.monitor().is_err());
    }

    /// 校验 update 路由覆盖旧版安装方式分支。
    #[test]
    fn update_route_matches_legacy_installation_branches() {
        let local = plan_update_route(&UpdateRouteContext::new(UpdateInstallationType::NpmLocal));
        assert_eq!(
            local.actions,
            vec![
                UpdateRouteAction::SetConfigInstallMethod(UpdateInstallMethod::Local),
                UpdateRouteAction::RemoveNativeSymlink,
                UpdateRouteAction::NpmLocalUpdate
            ]
        );
        assert_eq!(local.update_method_name.as_deref(), Some("local"));

        let native = plan_update_route(&UpdateRouteContext {
            configured_install_method: Some(UpdateInstallMethod::Native),
            ..UpdateRouteContext::new(UpdateInstallationType::Native)
        });
        assert_eq!(native.actions, vec![UpdateRouteAction::NativeUpdate]);
        assert_eq!(native.update_method_name.as_deref(), Some("native"));

        let package_manager = plan_update_route(&UpdateRouteContext {
            package_manager: Some(UpdatePackageManager::Winget),
            ..UpdateRouteContext::new(UpdateInstallationType::PackageManager)
        });
        assert_eq!(
            package_manager.actions,
            vec![UpdateRouteAction::PackageManagerInstruction {
                package_manager: UpdatePackageManager::Winget,
                command: Some("winget upgrade PoemAI.PoemCode".to_string())
            }]
        );
        assert_eq!(package_manager.update_method_name, None);

        let development = plan_update_route(&UpdateRouteContext::new(
            UpdateInstallationType::Development,
        ));
        assert!(
            development
                .actions
                .contains(&UpdateRouteAction::AbortDevelopmentBuild)
        );
    }

    /// 校验 update unknown fallback 和配置不一致修正。
    #[test]
    fn update_route_matches_legacy_unknown_and_mismatch_branches() {
        let unknown_local = plan_update_route(&UpdateRouteContext {
            local_installation_exists: Some(true),
            ..UpdateRouteContext::new(UpdateInstallationType::Unknown)
        });
        assert!(
            unknown_local
                .actions
                .contains(&UpdateRouteAction::UnknownInstallFallback {
                    use_local_update: true
                })
        );
        assert_eq!(unknown_local.update_method_name.as_deref(), Some("local"));
        assert!(
            unknown_local
                .warnings
                .iter()
                .any(|warning| warning.contains("Could not determine"))
        );

        let mismatch = plan_update_route(&UpdateRouteContext {
            configured_install_method: Some(UpdateInstallMethod::Global),
            diagnostic_config_install_method: Some(UpdateInstallMethod::Local),
            ..UpdateRouteContext::new(UpdateInstallationType::NpmLocal)
        });
        assert!(
            mismatch
                .actions
                .contains(&UpdateRouteAction::SetConfigInstallMethod(
                    UpdateInstallMethod::Local
                ))
        );
        assert!(
            mismatch
                .warnings
                .iter()
                .any(|warning| warning.contains("Configuration mismatch"))
        );
    }

    /// 校验 native installer channel-or-version 解析对齐 TS `getLatestVersion()`。
    #[test]
    fn native_installer_version_request_matches_legacy_download_rules() {
        assert_eq!(
            parse_native_installer_version_request("v1.2.3", false).unwrap(),
            NativeInstallerVersionRequest::DirectVersion("1.2.3".to_string())
        );
        assert_eq!(
            parse_native_installer_version_request("1.0.30-dev.shaf4937ce", false).unwrap(),
            NativeInstallerVersionRequest::DirectVersion("1.0.30-dev.shaf4937ce".to_string())
        );
        assert_eq!(
            parse_native_installer_version_request("latest", false).unwrap(),
            NativeInstallerVersionRequest::Channel(NativeInstallerChannel::Latest)
        );
        assert_eq!(
            parse_native_installer_version_request("stable", false).unwrap(),
            NativeInstallerVersionRequest::Channel(NativeInstallerChannel::Stable)
        );

        let invalid_channel = parse_native_installer_version_request("canary", false).unwrap_err();
        assert!(invalid_channel.contains("Invalid channel: canary"));

        let test_fixture = parse_native_installer_version_request("99.99.1", false).unwrap_err();
        assert!(test_fixture.contains("not available for installation"));
        assert_eq!(
            parse_native_installer_version_request("99.99.1", true).unwrap(),
            NativeInstallerVersionRequest::DirectVersion("99.99.1".to_string())
        );
    }

    /// 校验 native installer 根据用户类型规划 Artifactory/GCS 查询源。
    #[test]
    fn native_installer_version_source_matches_ant_and_external_routes() {
        assert_eq!(
            plan_native_installer_version_source("stable", Some("ant"), false).unwrap(),
            NativeInstallerVersionSource::Artifactory {
                npm_tag: "stable".to_string()
            }
        );
        assert_eq!(
            plan_native_installer_version_source("latest", None, false).unwrap(),
            NativeInstallerVersionSource::BinaryRepo {
                channel: "latest".to_string()
            }
        );
        assert_eq!(
            plan_native_installer_version_source("v2.3.4-rc.1", Some("ant"), false).unwrap(),
            NativeInstallerVersionSource::DirectVersion {
                version: "2.3.4-rc.1".to_string()
            }
        );
    }

    /// 校验灰度规则。
    #[test]
    fn rollout_rule_validation() {
        assert!(RolloutRule::new(50, "beta", Duration::from_hours(24)).is_ok());
        assert!(RolloutRule::new(101, "bad", Duration::from_hours(24)).is_err());
    }

    /// 校验 changelog 生成器。
    #[test]
    fn changelog_generator() {
        let mut generator = ChangelogGenerator::new("1.0.0");
        generator.add("Features", "添加新功能");
        generator.add("Bug Fixes", "修复 bug");
        let changelog = generator.render();
        assert!(changelog.contains("1.0.0"));
        assert!(changelog.contains("Features"));
        assert!(changelog.contains("添加新功能"));
    }

    /// 校验版本号解析。
    #[test]
    fn version_parsing() {
        let v = Version::parse("1.2.3").unwrap();
        assert_eq!(v.major, 1);
        assert_eq!(v.minor, 2);
        assert_eq!(v.patch, 3);
        assert!(!v.is_pre_release());
        let pre = Version::parse("1.2.3-rc.1").unwrap();
        assert!(pre.is_pre_release());
        assert_eq!(pre.to_string(), "1.2.3-rc.1");
        assert!(Version::parse("1.2.3.4").is_err());
    }

    /// 校验发布快照。
    #[test]
    fn release_snapshot() {
        let rollout = RolloutRule::new(10, "internal", Duration::from_hours(24)).unwrap();
        let plan = ReleasePlan::new("0.1.0", ReleaseChannel::Canary, rollout);
        let snapshot = plan.snapshot();
        assert!(snapshot.contains("0.1.0"));
        assert!(snapshot.contains("canary"));
    }

    /// 校验 changelog 渲染。
    #[test]
    fn release_changelog_render() {
        let rollout = RolloutRule::new(10, "internal", Duration::from_hours(24)).unwrap();
        let mut plan = ReleasePlan::new("0.1.0", ReleaseChannel::Stable, rollout);
        plan.add_changelog_entry("新增功能 A");
        plan.add_changelog_entry("修复问题 B");
        let changelog = plan.render_changelog();
        assert!(changelog.contains("0.1.0"));
        assert!(changelog.contains("新增功能 A"));
    }

    #[test]
    fn changelog_parse_and_recent_notes() {
        let content = "## 1.1.0 - 2026-01-02\n- A\n- B\n## 1.0.0\n- C\n";
        let parsed = parse_changelog(content);
        assert_eq!(parsed.get("1.1.0").unwrap().len(), 2);
        let recent = recent_release_notes("1.1.0", Some("1.0.0"), content, 5);
        assert_eq!(recent, vec!["A".to_string(), "B".to_string()]);
    }

    #[test]
    fn release_audit_requires_artifacts_and_changelog() {
        let rollout = RolloutRule::new(10, "internal", Duration::from_hours(24)).unwrap();
        let plan = ReleasePlan::new("1.0.0", ReleaseChannel::Stable, rollout);
        let audit = audit_release_plan(&plan).unwrap();
        assert!(!audit.passed);
        assert_eq!(audit.issues.len(), 2);
    }

    /// 校验 release smoke 会从真实 dist manifest 导入 artifacts。
    #[test]
    fn dist_release_smoke_imports_verified_manifest_artifacts() {
        let temp =
            std::env::temp_dir().join(format!("poem-release-dist-smoke-{}", std::process::id()));
        let source_dir = temp.join("source");
        let dist_dir = temp.join("dist");
        let source = source_dir.join(poem_build::dist_binary_name());
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(&source, b"release-binary").unwrap();
        poem_build::create_dist_package(&poem_build::DistPackageSpec::new(
            &source,
            &dist_dir,
            "1.0.0",
            "rustc test",
            "1",
            "windows",
            "x86_64",
        ))
        .unwrap();

        let smoke = smoke_dist_release(&dist_dir, "x86_64-pc-windows-msvc").unwrap();
        assert!(smoke.passed, "{:?}", smoke.issues);
        assert!(smoke.binary_path.ends_with(poem_build::dist_binary_name()));
        assert!(smoke.artifacts.iter().any(|artifact| artifact.filename
            == poem_build::dist_binary_name()
            && artifact.target == "x86_64-pc-windows-msvc"
            && artifact.size > 0
            && artifact.sha256.len() == 64));

        let rollout = RolloutRule::new(100, "stable", Duration::from_hours(24)).unwrap();
        let mut plan = ReleasePlan::new("1.0.0", ReleaseChannel::Stable, rollout);
        plan.add_changelog_entry("release smoke imported dist artifacts");
        apply_dist_release_smoke(&mut plan, smoke).unwrap();
        let audit = audit_release_plan(&plan).unwrap();
        assert!(audit.passed, "{:?}", audit.issues);
        let _ = std::fs::remove_dir_all(&temp);
    }

    /// 校验 release manifest 会从真实 dist smoke 写入并重新验证产物摘要。
    #[test]
    fn release_manifest_writes_and_verifies_dist_gate() {
        let temp =
            std::env::temp_dir().join(format!("poem-release-manifest-gate-{}", std::process::id()));
        let source_dir = temp.join("source");
        let dist_dir = temp.join("dist");
        let source = source_dir.join(poem_build::dist_binary_name());
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(&source, b"release-binary").unwrap();
        poem_build::create_dist_package(&poem_build::DistPackageSpec::new(
            &source,
            &dist_dir,
            "1.0.0",
            "rustc test",
            "1",
            "windows",
            "x86_64",
        ))
        .unwrap();

        let smoke = smoke_dist_release(&dist_dir, "x86_64-pc-windows-msvc").unwrap();
        let manifest = write_release_manifest(&dist_dir, &smoke).unwrap();
        assert_eq!(manifest.target, "x86_64-pc-windows-msvc");
        assert_eq!(manifest.binary, poem_build::dist_binary_name());
        assert!(release_manifest_path(&dist_dir).is_file());

        let verified = verify_release_manifest(&dist_dir, "x86_64-pc-windows-msvc").unwrap();
        assert_eq!(verified, manifest);
        assert!(
            verified
                .artifacts
                .iter()
                .any(|artifact| artifact.filename == poem_build::dist_binary_name())
        );
        let _ = std::fs::remove_dir_all(&temp);
    }

    /// 校验 release manifest 会拒绝与当前 dist manifest 不一致的发布目录。
    #[test]
    fn release_manifest_rejects_tampered_dist_manifest() {
        let temp = std::env::temp_dir().join(format!(
            "poem-release-manifest-tampered-{}",
            std::process::id()
        ));
        let source_dir = temp.join("source");
        let dist_dir = temp.join("dist");
        let source = source_dir.join(poem_build::dist_binary_name());
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(&source, b"release-binary").unwrap();
        poem_build::create_dist_package(&poem_build::DistPackageSpec::new(
            &source,
            &dist_dir,
            "1.0.0",
            "rustc test",
            "1",
            "windows",
            "x86_64",
        ))
        .unwrap();

        let smoke = smoke_dist_release(&dist_dir, "x86_64-pc-windows-msvc").unwrap();
        write_release_manifest(&dist_dir, &smoke).unwrap();
        std::fs::write(
            dist_dir.join("manifest.json"),
            r#"{"version":"1.0.0","timestamp":"tampered","entries":[]}"#,
        )
        .unwrap();

        let error = verify_release_manifest(&dist_dir, "x86_64-pc-windows-msvc").unwrap_err();
        assert!(error.contains("dist_manifest_sha256"));
        let _ = std::fs::remove_dir_all(&temp);
    }

    /// 校验 release smoke 会拒绝被篡改的 dist 文件。
    #[test]
    fn dist_release_smoke_rejects_tampered_dist_file() {
        let temp =
            std::env::temp_dir().join(format!("poem-release-dist-tampered-{}", std::process::id()));
        let source_dir = temp.join("source");
        let dist_dir = temp.join("dist");
        let source = source_dir.join(poem_build::dist_binary_name());
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(&source, b"release-binary").unwrap();
        poem_build::create_dist_package(&poem_build::DistPackageSpec::new(
            &source,
            &dist_dir,
            "1.0.0",
            "rustc test",
            "1",
            "windows",
            "x86_64",
        ))
        .unwrap();
        std::fs::write(dist_dir.join("assets/README.txt"), b"tampered").unwrap();

        let smoke = smoke_dist_release(&dist_dir, "x86_64-pc-windows-msvc").unwrap();
        assert!(!smoke.passed);
        assert!(
            smoke
                .issues
                .iter()
                .any(|issue| issue.contains("assets/README.txt"))
        );

        let rollout = RolloutRule::new(100, "stable", Duration::from_hours(24)).unwrap();
        let mut plan = ReleasePlan::new("1.0.0", ReleaseChannel::Stable, rollout);
        let error = apply_dist_release_smoke(&mut plan, smoke).unwrap_err();
        assert!(error.contains("dist release smoke 未通过"));
        assert!(plan.artifacts.is_empty());
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn checklist_reports_missing_items() {
        let checklist = ReleaseChecklist {
            tag_ready: true,
            artifacts_ready: false,
            smoke_tests_passed: true,
            plugin_compatibility_passed: false,
            monitoring_ready: true,
        };
        assert!(!checklist.is_ready());
        assert_eq!(
            checklist.missing_items(),
            vec!["artifacts", "plugin_compatibility"]
        );
    }

    fn acceptance_manifest(target: &str) -> ReleaseManifest {
        ReleaseManifest {
            version: "1".to_string(),
            target: target.to_string(),
            binary: poem_build::dist_binary_name().to_string(),
            dist_manifest_sha256: "a".repeat(64),
            artifacts: vec![ReleaseArtifact {
                filename: poem_build::dist_binary_name().to_string(),
                target: target.to_string(),
                size: 12,
                sha256: "b".repeat(64),
            }],
        }
    }

    /// 校验本地 dist 通过不等于完整发布验收通过。
    #[test]
    fn release_acceptance_rejects_local_dist_only_gate() {
        let manifest = acceptance_manifest("x86_64-pc-windows-msvc");
        let checklist = ReleaseAcceptanceChecklist::local_dist_verified("x86_64-pc-windows-msvc");

        let audit = audit_release_acceptance(&manifest, &checklist);

        assert!(!audit.is_complete());
        assert_eq!(
            audit.present_targets,
            vec!["x86_64-pc-windows-msvc".to_string()]
        );
        assert!(audit.missing_targets.is_empty());
        assert_eq!(audit.blockers.len(), 6);
        assert_eq!(audit.warnings.len(), 1);
    }

    /// 校验发布验收会拒绝缺失的目标平台产物。
    #[test]
    fn release_acceptance_rejects_missing_required_target() {
        let manifest = acceptance_manifest("x86_64-pc-windows-msvc");
        let mut checklist =
            ReleaseAcceptanceChecklist::new(["x86_64-pc-windows-msvc", "aarch64-apple-darwin"]);
        checklist.dist_package_verified = true;
        checklist.release_manifest_verified = true;
        checklist.install_smoke_passed = true;
        checklist.signatures_verified = true;
        checklist.upload_verified = true;
        checklist.publish_verified = true;
        checklist.rollback_metadata_verified = true;
        checklist.changelog_verified = true;

        let audit = audit_release_acceptance(&manifest, &checklist);

        assert!(!audit.is_complete());
        assert_eq!(
            audit.missing_targets,
            vec!["aarch64-apple-darwin".to_string()]
        );
        assert!(
            audit
                .blockers
                .iter()
                .any(|blocker| blocker.contains("aarch64-apple-darwin"))
        );
    }

    /// 校验所有发布门禁满足后才允许完整发布验收通过。
    #[test]
    fn release_acceptance_passes_full_gate() {
        let target = "x86_64-pc-windows-msvc";
        let manifest = acceptance_manifest(target);
        let mut checklist = ReleaseAcceptanceChecklist::new([target]);
        checklist.dist_package_verified = true;
        checklist.release_manifest_verified = true;
        checklist.install_smoke_passed = true;
        checklist.signatures_verified = true;
        checklist.upload_verified = true;
        checklist.publish_verified = true;
        checklist.rollback_metadata_verified = true;
        checklist.changelog_verified = true;

        let audit = audit_release_acceptance(&manifest, &checklist);

        assert!(audit.is_complete(), "{:?}", audit.blockers);
        assert_eq!(audit.present_targets, vec![target.to_string()]);
        assert!(audit.missing_targets.is_empty());
    }

    /// 校验跨平台签名发布证据会生成完整 release acceptance checklist。
    #[test]
    fn release_publish_evidence_accepts_complete_cross_platform_json() {
        let checklist = verify_release_publish_evidence_json(
            r#"{"scenario":"release_cross_platform_signed_publish","marker":"publish=ok","run_id":"run-release-1","evidence_runner":"poem-release-e2e","evidence_runner_version":"test","release_version":"1.0.0","commit_sha":"abcdef1234567890","artifact_manifest_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","artifact_manifest_path":"https://releases.poem.ai/poem/1.0.0/artifact-manifest.json","publish_channel":"stable","publish_destination":"https://releases.poem.ai/poem/1.0.0","targets":["windows","macos","linux"],"artifacts":[{"target":"windows","name":"poem-x86_64-pc-windows-msvc.zip","sha256":"123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0","signature":"windows-sigstore-bundle-sha256","signature_verifier":"signtool+cosign","manifest_sha256":"23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01","download_url":"https://releases.poem.ai/poem/1.0.0/windows.zip","install_smoke":"poem.exe --version"},{"target":"macos","name":"poem-aarch64-apple-darwin.tar.gz","sha256":"3456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012","signature":"macos-notary-ticket-sha256","signature_verifier":"codesign+notarytool","manifest_sha256":"456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123","download_url":"https://releases.poem.ai/poem/1.0.0/macos.tar.gz","install_smoke":"poem --version after quarantine check"},{"target":"linux","name":"poem-x86_64-unknown-linux-gnu.tar.gz","sha256":"56789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01234","signature":"linux-cosign-bundle-sha256","signature_verifier":"gpg+cosign","manifest_sha256":"6789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012345","download_url":"https://releases.poem.ai/poem/1.0.0/linux.tar.gz","install_smoke":"poem --version"}],"signatures_verified":true,"manifest_verified":true,"checksums_verified":true,"upload_verified":true,"publish_verified":true,"install_smoke_passed":true,"rollback_metadata_verified":true,"changelog_verified":true,"diagnostics":["release e2e diagnostics"]}"#,
        )
        .unwrap();

        assert_eq!(
            checklist.required_targets,
            vec![
                "windows".to_string(),
                "macos".to_string(),
                "linux".to_string()
            ]
        );
        assert!(checklist.dist_package_verified);
        assert!(checklist.release_manifest_verified);
        assert!(checklist.install_smoke_passed);
        assert!(checklist.signatures_verified);
        assert!(checklist.upload_verified);
        assert!(checklist.publish_verified);
        assert!(checklist.rollback_metadata_verified);
        assert!(checklist.changelog_verified);
    }

    /// 校验跨平台签名发布证据会拒绝缺失平台和未通过门禁。
    #[test]
    fn release_publish_evidence_rejects_incomplete_json() {
        let template_evidence = ReleasePublishEvidence::from_json(
            r#"{"template":true,"scenario":"release_cross_platform_signed_publish","marker":"publish=ok","run_id":"run-release-1","evidence_runner":"poem-release-e2e","evidence_runner_version":"test","release_version":"1.0.0","commit_sha":"abcdef1234567890","artifact_manifest_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","artifact_manifest_path":"https://releases.poem.ai/poem/1.0.0/artifact-manifest.json","publish_channel":"stable","publish_destination":"https://releases.poem.ai/poem/1.0.0","targets":["windows","macos","linux"],"artifacts":[{"target":"windows","name":"poem.zip","sha256":"123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0","signature":"sig","signature_verifier":"signtool","manifest_sha256":"23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01","download_url":"https://releases.poem.ai/windows.zip","install_smoke":"poem.exe --version"},{"target":"macos","name":"poem.tar.gz","sha256":"3456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012","signature":"sig","signature_verifier":"codesign","manifest_sha256":"456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123","download_url":"https://releases.poem.ai/macos.tar.gz","install_smoke":"poem --version"},{"target":"linux","name":"poem.tar.gz","sha256":"56789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01234","signature":"sig","signature_verifier":"gpg","manifest_sha256":"6789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012345","download_url":"https://releases.poem.ai/linux.tar.gz","install_smoke":"poem --version"}],"signatures_verified":true,"manifest_verified":true,"checksums_verified":true,"upload_verified":true,"publish_verified":true,"install_smoke_passed":true,"rollback_metadata_verified":true,"changelog_verified":true,"diagnostics":["release e2e diagnostics"]}"#,
        )
        .unwrap_err();
        assert!(template_evidence.contains("template:true"));

        let missing_target = ReleasePublishEvidence::from_json(
            r#"{"scenario":"release_cross_platform_signed_publish","marker":"publish=ok","run_id":"run-release-1","evidence_runner":"poem-release-e2e","evidence_runner_version":"test","release_version":"1.0.0","commit_sha":"abcdef1234567890","artifact_manifest_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","artifact_manifest_path":"https://releases.poem.ai/poem/1.0.0/artifact-manifest.json","publish_channel":"stable","publish_destination":"https://releases.poem.ai/poem/1.0.0","targets":["windows","linux"],"artifacts":[{"target":"windows","name":"poem.zip","sha256":"123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0","signature":"sig","signature_verifier":"signtool","manifest_sha256":"23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01","download_url":"https://releases.poem.ai/windows.zip","install_smoke":"poem.exe --version"},{"target":"linux","name":"poem.tar.gz","sha256":"56789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01234","signature":"sig","signature_verifier":"gpg","manifest_sha256":"6789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012345","download_url":"https://releases.poem.ai/linux.tar.gz","install_smoke":"poem --version"}],"signatures_verified":true,"manifest_verified":true,"checksums_verified":true,"upload_verified":true,"publish_verified":true,"install_smoke_passed":true,"rollback_metadata_verified":true,"changelog_verified":true,"diagnostics":["release e2e diagnostics"]}"#,
        )
        .unwrap_err();
        assert!(missing_target.contains("macos"));

        let missing_gate = ReleasePublishEvidence::from_json(
            r#"{"scenario":"release_cross_platform_signed_publish","marker":"publish=ok","run_id":"run-release-1","evidence_runner":"poem-release-e2e","evidence_runner_version":"test","release_version":"1.0.0","commit_sha":"abcdef1234567890","artifact_manifest_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","artifact_manifest_path":"https://releases.poem.ai/poem/1.0.0/artifact-manifest.json","publish_channel":"stable","publish_destination":"https://releases.poem.ai/poem/1.0.0","targets":["windows","macos","linux"],"artifacts":[{"target":"windows","name":"poem.zip","sha256":"123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0","signature":"sig","signature_verifier":"signtool","manifest_sha256":"23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01","download_url":"https://releases.poem.ai/windows.zip","install_smoke":"poem.exe --version"},{"target":"macos","name":"poem.tar.gz","sha256":"3456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012","signature":"sig","signature_verifier":"codesign","manifest_sha256":"456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123","download_url":"https://releases.poem.ai/macos.tar.gz","install_smoke":"poem --version"},{"target":"linux","name":"poem.tar.gz","sha256":"56789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01234","signature":"sig","signature_verifier":"gpg","manifest_sha256":"6789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012345","download_url":"https://releases.poem.ai/linux.tar.gz","install_smoke":"poem --version"}],"signatures_verified":true,"manifest_verified":true,"checksums_verified":true,"upload_verified":true,"publish_verified":false,"install_smoke_passed":true,"rollback_metadata_verified":true,"changelog_verified":true,"diagnostics":["release e2e diagnostics"]}"#,
        )
        .unwrap_err();
        assert!(missing_gate.contains("publish_verified"));

        let wrong_marker = ReleasePublishEvidence::from_json(
            r#"{"scenario":"release_cross_platform_signed_publish","marker":"done","run_id":"run-release-1","evidence_runner":"poem-release-e2e","evidence_runner_version":"test","release_version":"1.0.0","commit_sha":"abcdef1234567890","artifact_manifest_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","artifact_manifest_path":"https://releases.poem.ai/poem/1.0.0/artifact-manifest.json","publish_channel":"stable","publish_destination":"https://releases.poem.ai/poem/1.0.0","targets":["windows","macos","linux"],"artifacts":[{"target":"windows","name":"poem.zip","sha256":"123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0","signature":"sig","signature_verifier":"signtool","manifest_sha256":"23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01","download_url":"https://releases.poem.ai/windows.zip","install_smoke":"poem.exe --version"},{"target":"macos","name":"poem.tar.gz","sha256":"3456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012","signature":"sig","signature_verifier":"codesign","manifest_sha256":"456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123","download_url":"https://releases.poem.ai/macos.tar.gz","install_smoke":"poem --version"},{"target":"linux","name":"poem.tar.gz","sha256":"56789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01234","signature":"sig","signature_verifier":"gpg","manifest_sha256":"6789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012345","download_url":"https://releases.poem.ai/linux.tar.gz","install_smoke":"poem --version"}],"signatures_verified":true,"manifest_verified":true,"checksums_verified":true,"upload_verified":true,"publish_verified":true,"install_smoke_passed":true,"rollback_metadata_verified":true,"changelog_verified":true,"diagnostics":["release e2e diagnostics"]}"#,
        )
        .unwrap_err();
        assert!(wrong_marker.contains("marker"));

        let missing_artifact_gate = ReleasePublishEvidence::from_json(
            r#"{"scenario":"release_cross_platform_signed_publish","marker":"publish=ok","run_id":"run-release-1","evidence_runner":"poem-release-e2e","evidence_runner_version":"test","release_version":"1.0.0","commit_sha":"abcdef1234567890","artifact_manifest_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","artifact_manifest_path":"https://releases.poem.ai/poem/1.0.0/artifact-manifest.json","publish_channel":"stable","publish_destination":"https://releases.poem.ai/poem/1.0.0","targets":["windows","macos","linux"],"artifacts":[{"target":"windows","name":"poem.zip","sha256":"123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0","signature":"sig","signature_verifier":"signtool","manifest_sha256":"23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01","download_url":"https://releases.poem.ai/windows.zip","install_smoke":"poem.exe --version"},{"target":"macos","name":"poem.tar.gz","sha256":"3456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012","signature":"sig","signature_verifier":"","manifest_sha256":"456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123","download_url":"https://releases.poem.ai/macos.tar.gz","install_smoke":"poem --version"},{"target":"linux","name":"poem.tar.gz","sha256":"56789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01234","signature":"sig","signature_verifier":"gpg","manifest_sha256":"6789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012345","download_url":"https://releases.poem.ai/linux.tar.gz","install_smoke":"poem --version"}],"signatures_verified":true,"manifest_verified":true,"checksums_verified":true,"upload_verified":true,"publish_verified":true,"install_smoke_passed":true,"rollback_metadata_verified":true,"changelog_verified":true,"diagnostics":["release e2e diagnostics"]}"#,
        )
        .unwrap_err();
        assert!(missing_artifact_gate.contains("signature_verifier"));

        let placeholder_value = ReleasePublishEvidence::from_json(
            r#"{"scenario":"release_cross_platform_signed_publish","marker":"publish=ok","run_id":"run-release-1","evidence_runner":"fill-real-release-e2e-runner","evidence_runner_version":"test","release_version":"1.0.0","commit_sha":"abcdef1234567890","artifact_manifest_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","artifact_manifest_path":"https://releases.poem.ai/poem/1.0.0/artifact-manifest.json","publish_channel":"stable","publish_destination":"https://releases.poem.ai/poem/1.0.0","targets":["windows","macos","linux"],"artifacts":[{"target":"windows","name":"poem.zip","sha256":"123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0","signature":"sig","signature_verifier":"signtool","manifest_sha256":"23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01","download_url":"https://releases.poem.ai/windows.zip","install_smoke":"poem.exe --version"},{"target":"macos","name":"poem.tar.gz","sha256":"3456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012","signature":"sig","signature_verifier":"codesign","manifest_sha256":"456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123","download_url":"https://releases.poem.ai/macos.tar.gz","install_smoke":"poem --version"},{"target":"linux","name":"poem.tar.gz","sha256":"56789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01234","signature":"sig","signature_verifier":"gpg","manifest_sha256":"6789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012345","download_url":"https://releases.poem.ai/linux.tar.gz","install_smoke":"poem --version"}],"signatures_verified":true,"manifest_verified":true,"checksums_verified":true,"upload_verified":true,"publish_verified":true,"install_smoke_passed":true,"rollback_metadata_verified":true,"changelog_verified":true,"diagnostics":["release e2e diagnostics"]}"#,
        )
        .unwrap_err();
        assert!(placeholder_value.contains("占位"));

        let duplicate_artifact = ReleasePublishEvidence::from_json(
            r#"{"scenario":"release_cross_platform_signed_publish","marker":"publish=ok","run_id":"run-release-1","evidence_runner":"poem-release-e2e","evidence_runner_version":"test","release_version":"1.0.0","commit_sha":"abcdef1234567890","artifact_manifest_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","artifact_manifest_path":"https://releases.poem.ai/poem/1.0.0/artifact-manifest.json","publish_channel":"stable","publish_destination":"https://releases.poem.ai/poem/1.0.0","targets":["windows","macos","linux"],"artifacts":[{"target":"windows","name":"poem.zip","sha256":"123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0","signature":"sig","signature_verifier":"signtool","manifest_sha256":"23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01","download_url":"https://releases.poem.ai/windows.zip","install_smoke":"poem.exe --version"},{"target":"macos","name":"poem.tar.gz","sha256":"3456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012","signature":"sig","signature_verifier":"codesign","manifest_sha256":"456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123","download_url":"https://releases.poem.ai/macos.tar.gz","install_smoke":"poem --version"},{"target":"linux","name":"poem.tar.gz","sha256":"56789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01234","signature":"sig","signature_verifier":"gpg","manifest_sha256":"6789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012345","download_url":"https://releases.poem.ai/linux.tar.gz","install_smoke":"poem --version"},{"target":"linux","name":"poem2.tar.gz","sha256":"2222222222222222222222222222222222222222222222222222222222222222","signature":"sig2","signature_verifier":"gpg","manifest_sha256":"3333333333333333333333333333333333333333333333333333333333333333","download_url":"https://releases.poem.ai/linux2.tar.gz","install_smoke":"poem --version"}],"signatures_verified":true,"manifest_verified":true,"checksums_verified":true,"upload_verified":true,"publish_verified":true,"install_smoke_passed":true,"rollback_metadata_verified":true,"changelog_verified":true,"diagnostics":["release e2e diagnostics"]}"#,
        )
        .unwrap_err();
        assert!(!duplicate_artifact.trim().is_empty());

        let missing_changelog_gate = ReleasePublishEvidence::from_json(
            r#"{"scenario":"release_cross_platform_signed_publish","marker":"publish=ok","run_id":"run-release-1","evidence_runner":"poem-release-e2e","evidence_runner_version":"test","release_version":"1.0.0","commit_sha":"abcdef1234567890","artifact_manifest_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","artifact_manifest_path":"https://releases.poem.ai/poem/1.0.0/artifact-manifest.json","publish_channel":"stable","publish_destination":"https://releases.poem.ai/poem/1.0.0","targets":["windows","macos","linux"],"artifacts":[{"target":"windows","name":"poem.zip","sha256":"123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0","signature":"sig","signature_verifier":"signtool","manifest_sha256":"23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01","download_url":"https://releases.poem.ai/windows.zip","install_smoke":"poem.exe --version"},{"target":"macos","name":"poem.tar.gz","sha256":"3456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012","signature":"sig","signature_verifier":"codesign","manifest_sha256":"456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123","download_url":"https://releases.poem.ai/macos.tar.gz","install_smoke":"poem --version"},{"target":"linux","name":"poem.tar.gz","sha256":"56789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01234","signature":"sig","signature_verifier":"gpg","manifest_sha256":"6789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012345","download_url":"https://releases.poem.ai/linux.tar.gz","install_smoke":"poem --version"}],"signatures_verified":true,"manifest_verified":true,"checksums_verified":true,"upload_verified":true,"publish_verified":true,"install_smoke_passed":true,"rollback_metadata_verified":true,"diagnostics":["release e2e diagnostics"]}"#,
        )
        .unwrap_err();
        assert!(missing_changelog_gate.contains("changelog_verified"));

        let extra_target = ReleasePublishEvidence::from_json(
            r#"{"scenario":"release_cross_platform_signed_publish","marker":"publish=ok","run_id":"run-release-1","evidence_runner":"poem-release-e2e","evidence_runner_version":"test","release_version":"1.0.0","commit_sha":"abcdef1234567890","artifact_manifest_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","artifact_manifest_path":"https://releases.poem.ai/poem/1.0.0/artifact-manifest.json","publish_channel":"stable","publish_destination":"https://releases.poem.ai/poem/1.0.0","targets":["windows","macos","linux","freebsd"],"artifacts":[{"target":"windows","name":"poem.zip","sha256":"123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0","signature":"sig","signature_verifier":"signtool","manifest_sha256":"23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01","download_url":"https://releases.poem.ai/windows.zip","install_smoke":"poem.exe --version"},{"target":"macos","name":"poem.tar.gz","sha256":"3456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012","signature":"sig","signature_verifier":"codesign","manifest_sha256":"456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123","download_url":"https://releases.poem.ai/macos.tar.gz","install_smoke":"poem --version"},{"target":"linux","name":"poem.tar.gz","sha256":"56789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01234","signature":"sig","signature_verifier":"gpg","manifest_sha256":"6789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012345","download_url":"https://releases.poem.ai/linux.tar.gz","install_smoke":"poem --version"}],"signatures_verified":true,"manifest_verified":true,"checksums_verified":true,"upload_verified":true,"publish_verified":true,"install_smoke_passed":true,"rollback_metadata_verified":true,"changelog_verified":true,"diagnostics":["release e2e diagnostics"]}"#,
        )
        .unwrap_err();
        assert!(extra_target.contains("严格等于"));
    }

    /// 校验最终 release evidence 不能用其他平台签名验证器冒充当前平台验收。
    #[test]
    fn release_publish_evidence_requires_target_specific_signature_verifier() {
        let mut evidence = release_publish_evidence_from_reports(vec![
            release_platform_report("windows"),
            release_platform_report("macos"),
            release_platform_report("linux"),
        ]);
        evidence.artifacts[0].signature_verifier = "codesign+notarytool".to_string();

        let error = evidence.validate().unwrap_err();

        assert!(error.contains("signature_verifier"));
        assert!(error.contains("signtool"));
    }

    /// 校验最终 release evidence 不能用示例或本地 URL 冒充外部发布位置。
    #[test]
    fn release_publish_evidence_rejects_non_external_publish_urls() {
        let mut evidence = release_publish_evidence_from_reports(vec![
            release_platform_report("windows"),
            release_platform_report("macos"),
            release_platform_report("linux"),
        ]);
        evidence.artifact_manifest_path =
            "https://releases.example.invalid/poem/1.0.0/artifact-manifest.json".to_string();

        let error = evidence.validate().unwrap_err();

        assert!(error.contains("真实外部发布/下载位置"));

        let mut evidence = release_publish_evidence_from_reports(vec![
            release_platform_report("windows"),
            release_platform_report("macos"),
            release_platform_report("linux"),
        ]);
        evidence.artifacts[0].download_url = "http://127.0.0.1/windows.zip".to_string();

        let error = evidence.validate().unwrap_err();

        assert!(error.contains("真实外部发布/下载位置"));
    }

    /// 校验三平台 runner 报告能聚合成最终 strict release evidence。
    #[test]
    fn release_publish_runner_aggregates_platform_reports() {
        let config = release_runner_config();
        let reports = vec![
            release_platform_report("windows"),
            release_platform_report("macos"),
            release_platform_report("linux"),
        ];

        let evidence =
            render_release_publish_evidence_from_platform_reports(&config, &reports).unwrap();
        let checklist = verify_release_publish_evidence_json(&evidence).unwrap();

        assert_eq!(
            checklist.required_targets,
            vec![
                "windows".to_string(),
                "macos".to_string(),
                "linux".to_string()
            ]
        );
        assert!(evidence.contains(r#""marker":"publish=ok""#));
    }

    /// 校验三平台 runner 聚合器在缺平台或门禁失败时 fail-closed。
    #[test]
    fn release_publish_runner_blocks_missing_or_failed_reports() {
        let config = release_runner_config();
        let mut linux = release_platform_report("linux");
        linux.install_smoke_passed = false;
        let blocked = render_release_publish_evidence_from_platform_reports(
            &config,
            &[release_platform_report("windows"), linux],
        )
        .unwrap_err();

        assert!(blocked.blocked);
        assert_eq!(blocked.marker, "publish=blocked");
        assert!(
            blocked
                .blockers
                .iter()
                .any(|blocker| blocker == "missing_platform_report:macos")
        );
        assert!(
            blocked
                .blockers
                .iter()
                .any(|blocker| blocker == "linux:install_smoke_passed=false")
        );
    }

    /// 校验平台 runner 报告进入聚合前也必须匹配平台签名验证器。
    #[test]
    fn release_platform_report_requires_target_specific_signature_verifier() {
        let mut windows = release_platform_report("windows");
        windows.signature_verifier = "codesign+notarytool".to_string();

        let error = windows.validate().unwrap_err();

        assert!(error.contains("signature_verifier"));
        assert!(error.contains("signtool"));
    }

    #[test]
    fn release_signing_prerequisites_require_platform_tools_and_credentials() {
        let windows = ReleaseSigningPrerequisites {
            target: "windows".to_string(),
            available_tools: vec!["signtool".to_string()],
            available_credentials: vec![],
        }
        .audit()
        .unwrap();

        assert!(!windows.ready);
        assert!(windows.missing_tools.is_empty());
        assert_eq!(
            windows.missing_credentials,
            vec!["WINDOWS_SIGNING_CERT".to_string()]
        );

        let macos = ReleaseSigningPrerequisites {
            target: "macos".to_string(),
            available_tools: vec!["codesign".to_string(), "notarytool".to_string()],
            available_credentials: vec![
                "APPLE_DEVELOPER_ID_APPLICATION".to_string(),
                "APPLE_NOTARYTOOL_PROFILE".to_string(),
            ],
        }
        .audit()
        .unwrap();

        assert!(macos.ready);
        assert!(macos.missing_tools.is_empty());
        assert!(macos.missing_credentials.is_empty());
    }

    fn release_runner_config() -> ReleasePublishRunnerConfig {
        ReleasePublishRunnerConfig {
            run_id: "run-release-platform-reports".to_string(),
            evidence_runner: "poem-release-e2e".to_string(),
            evidence_runner_version: "test-runner".to_string(),
            release_version: "1.0.0".to_string(),
            commit_sha: "abcdef1234567890".to_string(),
            artifact_manifest_sha256:
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string(),
            artifact_manifest_path: "https://releases.poem.ai/poem/1.0.0/artifact-manifest.json"
                .to_string(),
            publish_channel: "stable".to_string(),
            publish_destination: "https://releases.poem.ai/poem/1.0.0".to_string(),
            rollback_metadata_verified: true,
            changelog_verified: true,
        }
    }

    fn release_publish_evidence_from_reports(
        reports: Vec<ReleasePublishPlatformReport>,
    ) -> ReleasePublishEvidence {
        let config = release_runner_config();
        ReleasePublishEvidence {
            scenario: "release_cross_platform_signed_publish".to_string(),
            marker: "publish=ok".to_string(),
            run_id: config.run_id,
            evidence_runner: config.evidence_runner,
            evidence_runner_version: config.evidence_runner_version,
            targets: vec![
                "windows".to_string(),
                "macos".to_string(),
                "linux".to_string(),
            ],
            artifacts: reports
                .iter()
                .map(ReleasePublishPlatformReport::to_artifact_evidence)
                .collect(),
            release_version: config.release_version,
            commit_sha: config.commit_sha,
            artifact_manifest_sha256: config.artifact_manifest_sha256,
            artifact_manifest_path: config.artifact_manifest_path,
            publish_channel: config.publish_channel,
            publish_destination: config.publish_destination,
            signatures_verified: true,
            manifest_verified: true,
            checksums_verified: true,
            upload_verified: true,
            publish_verified: true,
            install_smoke_passed: true,
            rollback_metadata_verified: config.rollback_metadata_verified,
            changelog_verified: config.changelog_verified,
            diagnostics: vec!["release e2e diagnostics".to_string()],
        }
    }

    fn release_platform_report(target: &str) -> ReleasePublishPlatformReport {
        let sha = match target {
            "windows" => "123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0",
            "macos" => "3456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012",
            "linux" => "56789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01234",
            _ => "2222222222222222222222222222222222222222222222222222222222222222",
        };
        let manifest_sha = match target {
            "windows" => "23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01",
            "macos" => "456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123",
            "linux" => "6789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012345",
            _ => "3333333333333333333333333333333333333333333333333333333333333333",
        };
        ReleasePublishPlatformReport {
            target: target.to_string(),
            name: format!("poem-{target}.tar.gz"),
            sha256: sha.to_string(),
            signature: format!("{target}-signature-bundle"),
            signature_verifier: match target {
                "windows" => "signtool+cosign",
                "macos" => "codesign+notarytool",
                "linux" => "gpg+cosign",
                _ => "unknown",
            }
            .to_string(),
            manifest_sha256: manifest_sha.to_string(),
            download_url: format!("https://releases.poem.ai/poem/1.0.0/{target}.tar.gz"),
            install_smoke: "poem --version".to_string(),
            signatures_verified: true,
            manifest_verified: true,
            checksums_verified: true,
            upload_verified: true,
            publish_verified: true,
            install_smoke_passed: true,
            diagnostics: vec![format!("{target} release runner completed")],
        }
    }
}
