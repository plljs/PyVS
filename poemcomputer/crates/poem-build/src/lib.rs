//! PoemAI 构建打包体系。
//!
//! 本 crate 覆盖 xtask、cargo build、dist、manifest 和 checksum 的完整构建流程。
//! 所有构建产物必须经过 checksum 校验，确保分发完整性。

use std::fs;
use std::path::{Path, PathBuf};

use poem_i18n::{t, t_with_params};
use sha2::{Digest, Sha256};

/// 构建目标平台。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildTarget {
    /// 目标三元组（如 x86_64-pc-windows-msvc）。
    pub triple: String,
    /// 是否发布构建。
    pub release: bool,
    /// 额外 cargo 特性。
    pub features: Vec<String>,
}

impl BuildTarget {
    /// 创建构建目标。
    ///
    /// `triple` 是目标三元组；`release` 是否发布模式。
    pub fn new(triple: impl Into<String>, release: bool) -> Self {
        Self {
            triple: triple.into(),
            release,
            features: Vec::new(),
        }
    }

    /// 添加特性。
    ///
    /// `feature` 是 cargo 特性名称。
    pub fn with_feature(mut self, feature: impl Into<String>) -> Self {
        self.features.push(feature.into());
        self
    }
}

/// 分发清单项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DistManifestEntry {
    /// 文件相对路径。
    pub file: String,
    /// 文件 SHA256 摘要（十六进制）。
    pub sha256: String,
    /// 文件大小（字节）。
    pub size: u64,
}

/// 分发清单。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DistManifest {
    /// 版本号。
    pub version: String,
    /// 构建时间戳。
    pub timestamp: String,
    /// 清单项。
    pub entries: Vec<DistManifestEntry>,
}

/// 核心发布 manifest。
///
/// 对应计划中的 `dist/poem-core-manifest.json`，描述单个平台二进制产物。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreManifest {
    /// 产品名。
    pub name: String,
    /// 版本号。
    pub version: String,
    /// Rust 编译器版本。
    pub rust_version: String,
    /// 协议版本。
    pub protocol_version: String,
    /// 平台名，如 `windows`、`macos`、`linux`。
    pub platform: String,
    /// CPU 架构，如 `x86_64`、`aarch64`。
    pub arch: String,
    /// Cargo features。
    pub features: Vec<String>,
    /// 主二进制 SHA-256。
    pub sha256: String,
}

impl CoreManifest {
    /// 创建核心发布 manifest。
    pub fn new(
        version: impl Into<String>,
        rust_version: impl Into<String>,
        protocol_version: impl Into<String>,
        platform: impl Into<String>,
        arch: impl Into<String>,
        sha256: impl Into<String>,
    ) -> Self {
        Self {
            name: "poem".to_string(),
            version: version.into(),
            rust_version: rust_version.into(),
            protocol_version: protocol_version.into(),
            platform: platform.into(),
            arch: arch.into(),
            features: Vec::new(),
            sha256: sha256.into(),
        }
    }

    /// 添加 feature。
    pub fn with_feature(mut self, feature: impl Into<String>) -> Self {
        self.features.push(feature.into());
        self
    }

    /// 验证 manifest 是否满足发布计划中的字段要求。
    pub fn validate(&self) -> Result<(), String> {
        if self.name != "poem" {
            return Err(t("build.core_manifest.name_must_be_poem"));
        }
        for (field, value) in [
            ("version", &self.version),
            ("rustVersion", &self.rust_version),
            ("protocolVersion", &self.protocol_version),
            ("platform", &self.platform),
            ("arch", &self.arch),
        ] {
            if value.trim().is_empty() {
                return Err(t_with_params(
                    "build.core_manifest.field_empty",
                    &[("field", field)],
                ));
            }
        }
        if self.sha256.len() != 64 || !self.sha256.chars().all(|ch| ch.is_ascii_hexdigit()) {
            return Err(t("build.core_manifest.sha256_invalid"));
        }
        Ok(())
    }

    /// 渲染为稳定 JSON。
    pub fn to_json(&self) -> String {
        let features = self
            .features
            .iter()
            .map(|feature| format!(r#""{}""#, json_escape(feature)))
            .collect::<Vec<_>>()
            .join(",");
        format!(
            r#"{{"name":"{}","version":"{}","rustVersion":"{}","protocolVersion":"{}","platform":"{}","arch":"{}","features":[{}],"sha256":"{}"}}"#,
            json_escape(&self.name),
            json_escape(&self.version),
            json_escape(&self.rust_version),
            json_escape(&self.protocol_version),
            json_escape(&self.platform),
            json_escape(&self.arch),
            features,
            json_escape(&self.sha256)
        )
    }
}

/// dist 包生成输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DistPackageSpec {
    /// release 二进制来源路径。
    pub binary_source: PathBuf,
    /// dist 输出根目录。
    pub dist_root: PathBuf,
    /// 版本号。
    pub version: String,
    /// Rust 编译器版本。
    pub rust_version: String,
    /// 协议版本。
    pub protocol_version: String,
    /// 平台名。
    pub platform: String,
    /// CPU 架构。
    pub arch: String,
    /// Cargo features。
    pub features: Vec<String>,
}

impl DistPackageSpec {
    /// 创建 dist 包生成输入。
    pub fn new(
        binary_source: impl Into<PathBuf>,
        dist_root: impl Into<PathBuf>,
        version: impl Into<String>,
        rust_version: impl Into<String>,
        protocol_version: impl Into<String>,
        platform: impl Into<String>,
        arch: impl Into<String>,
    ) -> Self {
        Self {
            binary_source: binary_source.into(),
            dist_root: dist_root.into(),
            version: version.into(),
            rust_version: rust_version.into(),
            protocol_version: protocol_version.into(),
            platform: platform.into(),
            arch: arch.into(),
            features: Vec::new(),
        }
    }

    /// 添加 feature。
    pub fn with_feature(mut self, feature: impl Into<String>) -> Self {
        self.features.push(feature.into());
        self
    }
}

/// dist 包生成结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DistPackage {
    /// 复制后的主二进制路径。
    pub binary_path: PathBuf,
    /// 写入后的核心 manifest 路径。
    pub core_manifest_path: PathBuf,
    /// 写入后的 dist manifest 路径。
    pub manifest_path: PathBuf,
    /// 核心 manifest 内容。
    pub core_manifest: CoreManifest,
    /// dist manifest 内容。
    pub dist_manifest: DistManifest,
    /// 布局审计结果。
    pub audit: DistLayoutAudit,
}

impl DistManifest {
    /// 创建分发清单。
    ///
    /// `version` 是语义化版本；`timestamp` 是 ISO8601 时间戳。
    pub fn new(version: impl Into<String>, timestamp: impl Into<String>) -> Self {
        Self {
            version: version.into(),
            timestamp: timestamp.into(),
            entries: Vec::new(),
        }
    }

    /// 添加清单项。
    ///
    /// `entry` 是分发文件信息。
    pub fn add_entry(&mut self, entry: DistManifestEntry) {
        self.entries.push(entry);
    }

    /// 渲染为 JSON 字符串。
    pub fn to_json(&self) -> String {
        let entries: Vec<String> = self
            .entries
            .iter()
            .map(|e| {
                format!(
                    r#"{{"file":"{}","sha256":"{}","size":{}}}"#,
                    json_escape(&e.file),
                    json_escape(&e.sha256),
                    e.size
                )
            })
            .collect();
        format!(
            r#"{{"version":"{}","timestamp":"{}","entries":[{}]}}"#,
            json_escape(&self.version),
            json_escape(&self.timestamp),
            entries.join(",")
        )
    }

    /// 验证 dist manifest 条目。
    pub fn validate(&self) -> Result<(), String> {
        if self.version.trim().is_empty() {
            return Err(t("build.dist_manifest.version_empty"));
        }
        if self.timestamp.trim().is_empty() {
            return Err(t("build.dist_manifest.timestamp_empty"));
        }
        if self.entries.is_empty() {
            return Err(t("build.dist_manifest.entries_empty"));
        }
        for entry in &self.entries {
            if entry.file.trim().is_empty() {
                return Err(t("build.dist_manifest.entry_file_empty"));
            }
            if entry.size == 0 {
                return Err(t_with_params(
                    "build.dist_manifest.entry_size_zero",
                    &[("file", &entry.file)],
                ));
            }
            if entry.sha256.len() != 64 || !entry.sha256.chars().all(|ch| ch.is_ascii_hexdigit()) {
                return Err(t_with_params(
                    "build.dist_manifest.entry_sha256_invalid",
                    &[("file", &entry.file)],
                ));
            }
        }
        Ok(())
    }
}

/// 构建计划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildPlan {
    /// 目标集合。
    pub targets: Vec<BuildTarget>,
    /// 输出目录。
    pub dist_dir: String,
    /// 工作区根目录。
    pub workspace_root: String,
    /// 包名。
    pub package_name: String,
}

impl BuildPlan {
    /// 创建构建计划。
    ///
    /// `targets` 是构建目标列表；`dist_dir` 是输出目录；`workspace_root` 是工作区根；
    /// `package_name` 是包名。
    pub fn new(
        targets: Vec<BuildTarget>,
        dist_dir: impl Into<String>,
        workspace_root: impl Into<String>,
        package_name: impl Into<String>,
    ) -> Self {
        Self {
            targets,
            dist_dir: dist_dir.into(),
            workspace_root: workspace_root.into(),
            package_name: package_name.into(),
        }
    }

    /// 渲染 cargo 构建命令。
    pub fn cargo_commands(&self) -> Vec<String> {
        self.targets
            .iter()
            .map(|target| {
                let mut cmd = format!("cargo build --target {}", target.triple);
                if target.release {
                    cmd.push_str(" --release");
                }
                if !target.features.is_empty() {
                    cmd.push_str(" --features ");
                    cmd.push_str(&target.features.join(","));
                }
                cmd
            })
            .collect()
    }

    /// 渲染分发目录路径。
    ///
    /// `target` 是构建目标；返回值是该目标的输出目录。
    pub fn dist_path_for_target(&self, target: &BuildTarget) -> PathBuf {
        Path::new(&self.dist_dir).join(&target.triple)
    }

    /// 获取所有目标的输出路径。
    pub fn all_dist_paths(&self) -> Vec<PathBuf> {
        self.targets
            .iter()
            .map(|t| self.dist_path_for_target(t))
            .collect()
    }
}

/// 计算 SHA-256 checksum。
///
/// `content` 是文件内容；返回值是校验值。
pub fn checksum(content: &[u8]) -> [u8; 32] {
    Sha256::digest(content).into()
}

/// 将 SHA-256 checksum 渲染为十六进制字符串。
///
/// `content` 是文件内容；返回值是十六进制摘要。
pub fn checksum_hex(content: &[u8]) -> String {
    checksum(content)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// 返回当前平台 dist 中的主二进制文件名。
pub fn dist_binary_name() -> &'static str {
    if cfg!(windows) { "poem.exe" } else { "poem" }
}

fn json_escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

/// xtask 命令枚举。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XtaskCommand {
    /// 构建所有目标。
    Build,
    /// 运行测试。
    Test,
    /// 打包 CLI 二进制。
    Package,
    /// 生成分发包。
    Dist,
    /// 清理构建产物。
    Clean,
    /// 运行 clippy 检查。
    Clippy,
    /// 格式化检查。
    FmtCheck,
}

impl XtaskCommand {
    /// 返回命令名称。
    pub fn name(&self) -> &'static str {
        match self {
            XtaskCommand::Build => "build",
            XtaskCommand::Test => "test",
            XtaskCommand::Package => "package",
            XtaskCommand::Dist => "dist",
            XtaskCommand::Clean => "clean",
            XtaskCommand::Clippy => "clippy",
            XtaskCommand::FmtCheck => "fmt-check",
        }
    }

    /// 渲染为 cargo 子命令。
    pub fn to_cargo_args(&self) -> Vec<String> {
        match self {
            XtaskCommand::Build => vec!["build".to_string(), "--all-targets".to_string()],
            XtaskCommand::Test => vec!["test".to_string(), "--all".to_string()],
            XtaskCommand::Package => vec![
                "build".to_string(),
                "--release".to_string(),
                "--package".to_string(),
                "poem-cli".to_string(),
            ],
            XtaskCommand::Dist => vec!["build".to_string(), "--release".to_string()],
            XtaskCommand::Clean => vec!["clean".to_string()],
            XtaskCommand::Clippy => vec![
                "clippy".to_string(),
                "--all-targets".to_string(),
                "--all-features".to_string(),
                "--".to_string(),
                "-D".to_string(),
                "warnings".to_string(),
            ],
            XtaskCommand::FmtCheck => vec!["fmt".to_string(), "--check".to_string()],
        }
    }
}

/// dist 包布局审计结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DistLayoutAudit {
    /// 是否通过。
    pub passed: bool,
    /// 缺失路径。
    pub missing_paths: Vec<String>,
}

/// 审计发布计划要求的 dist 包布局。
///
/// 该函数只读取路径元数据，不创建或修改文件。
pub fn audit_dist_layout(root: &Path) -> DistLayoutAudit {
    let required_paths = [
        dist_binary_name(),
        "poem-core-manifest.json",
        "manifest.json",
        "assets",
        "schemas",
        "completions",
        "licenses",
    ];
    let missing_paths = required_paths
        .iter()
        .filter(|relative| !root.join(relative).exists())
        .map(|relative| (*relative).to_string())
        .collect::<Vec<_>>();
    DistLayoutAudit {
        passed: missing_paths.is_empty(),
        missing_paths,
    }
}

/// 生成计划要求的 dist 包布局。
///
/// 该函数要求 release 二进制已经存在；它只负责复制产物、生成 manifest、
/// 创建固定资源目录并执行最终布局审计。
pub fn create_dist_package(spec: &DistPackageSpec) -> Result<DistPackage, String> {
    if !spec.binary_source.exists() {
        return Err(t_with_params(
            "build.create_dist.binary_not_found",
            &[("path", &spec.binary_source.display().to_string())],
        ));
    }
    if !spec.binary_source.is_file() {
        return Err(t_with_params(
            "build.create_dist.binary_not_file",
            &[("path", &spec.binary_source.display().to_string())],
        ));
    }

    fs::create_dir_all(&spec.dist_root).map_err(|error| {
        t_with_params(
            "build.create_dist.cannot_create_dist_dir",
            &[
                ("path", &spec.dist_root.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })?;
    for relative in ["assets", "schemas", "completions", "licenses"] {
        let path = spec.dist_root.join(relative);
        fs::create_dir_all(&path).map_err(|error| {
            t_with_params(
                "build.create_dist.cannot_create_subdir",
                &[
                    ("path", &path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            )
        })?;
    }

    let binary_content = fs::read(&spec.binary_source).map_err(|error| {
        t_with_params(
            "build.create_dist.cannot_read_binary",
            &[
                ("path", &spec.binary_source.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })?;
    if binary_content.is_empty() {
        return Err(t_with_params(
            "build.create_dist.binary_empty",
            &[("path", &spec.binary_source.display().to_string())],
        ));
    }

    let binary_path = spec.dist_root.join(dist_binary_name());
    fs::write(&binary_path, &binary_content).map_err(|error| {
        t_with_params(
            "build.create_dist.cannot_write_binary",
            &[
                ("path", &binary_path.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })?;
    ensure_dist_binary_executable(&binary_path)?;

    let mut core_manifest = CoreManifest::new(
        &spec.version,
        &spec.rust_version,
        &spec.protocol_version,
        &spec.platform,
        &spec.arch,
        checksum_hex(&binary_content),
    );
    core_manifest.features = spec.features.clone();
    core_manifest.validate()?;

    let core_manifest_path = spec.dist_root.join("poem-core-manifest.json");
    fs::write(&core_manifest_path, core_manifest.to_json()).map_err(|error| {
        t_with_params(
            "build.create_dist.cannot_write_core_manifest",
            &[
                ("path", &core_manifest_path.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })?;

    let resource_files = write_dist_resource_files(&spec.dist_root)?;
    let mut dist_manifest = DistManifest::new(&spec.version, current_timestamp_label());
    dist_manifest.add_entry(file_manifest_entry(&binary_path, dist_binary_name())?);
    dist_manifest.add_entry(file_manifest_entry(
        &core_manifest_path,
        "poem-core-manifest.json",
    )?);
    for (path, relative) in resource_files {
        dist_manifest.add_entry(file_manifest_entry(&path, &relative)?);
    }
    dist_manifest.validate()?;

    let manifest_path = spec.dist_root.join("manifest.json");
    fs::write(&manifest_path, dist_manifest.to_json()).map_err(|error| {
        t_with_params(
            "build.create_dist.cannot_write_dist_manifest",
            &[
                ("path", &manifest_path.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })?;

    let audit = audit_dist_layout(&spec.dist_root);
    if !audit.passed {
        return Err(t_with_params(
            "build.create_dist.layout_audit_failed",
            &[("paths", &audit.missing_paths.join(", "))],
        ));
    }

    Ok(DistPackage {
        binary_path,
        core_manifest_path,
        manifest_path,
        core_manifest,
        dist_manifest,
        audit,
    })
}

fn write_dist_resource_files(root: &Path) -> Result<Vec<(PathBuf, String)>, String> {
    let files = [
        ("assets/README.txt", "PoemAI runtime assets directory.\n"),
        (
            "schemas/poem-core-manifest.schema.json",
            r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","required":["name","version","rustVersion","protocolVersion","platform","arch","features","sha256"]}"#,
        ),
        (
            "completions/poem.ps1",
            "Register-ArgumentCompleter -Native -CommandName poem -ScriptBlock { param($wordToComplete) @() }\n",
        ),
        (
            "licenses/UNLICENSED.txt",
            "PoemAI Rust distribution is UNLICENSED unless a release manifest states otherwise.\n",
        ),
    ];
    let mut written = Vec::new();
    for (relative, content) in files {
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                t_with_params(
                    "build.write_dist_resource.cannot_create_resource_dir",
                    &[
                        ("path", &parent.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                )
            })?;
        }
        fs::write(&path, content).map_err(|error| {
            t_with_params(
                "build.write_dist_resource.cannot_write_resource",
                &[
                    ("path", &path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            )
        })?;
        written.push((path, relative.to_string()));
    }
    Ok(written)
}

fn file_manifest_entry(path: &Path, relative: &str) -> Result<DistManifestEntry, String> {
    let content = fs::read(path).map_err(|error| {
        t_with_params(
            "build.file_manifest_entry.cannot_read",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })?;
    Ok(DistManifestEntry {
        file: relative.replace('\\', "/"),
        sha256: checksum_hex(&content),
        size: content.len() as u64,
    })
}

fn current_timestamp_label() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format!("unix:{seconds}")
}

/// 构建产物验证结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactVerification {
    /// 文件路径。
    pub path: String,
    /// 是否存在。
    pub exists: bool,
    /// 校验是否匹配。
    pub checksum_matches: bool,
    /// 预期大小。
    pub expected_size: u64,
    /// 实际大小。
    pub actual_size: u64,
}

/// dist 包验证结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DistPackageVerification {
    /// 是否通过。
    pub passed: bool,
    /// 布局审计结果。
    pub layout: DistLayoutAudit,
    /// 每个 manifest 条目的文件验证结果。
    pub artifacts: Vec<ArtifactVerification>,
    /// 安装入口 smoke 验证结果。
    pub install_smoke: InstallSmokeVerification,
    /// 发现的问题。
    pub issues: Vec<String>,
}

/// dist 安装入口 smoke 验证结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallSmokeVerification {
    /// 主二进制路径。
    pub binary_path: String,
    /// 主二进制是否存在。
    pub binary_exists: bool,
    /// 主二进制是否非空。
    pub binary_non_empty: bool,
    /// 主二进制命名是否符合当前平台。
    pub binary_name_matches_platform: bool,
    /// Unix 平台下是否具备执行位；Windows 不需要执行位时为 true。
    pub executable_permission_ok: bool,
    /// 发现的问题。
    pub issues: Vec<String>,
}

impl InstallSmokeVerification {
    /// 是否通过安装入口 smoke。
    pub fn passed(&self) -> bool {
        self.binary_exists
            && self.binary_non_empty
            && self.binary_name_matches_platform
            && self.executable_permission_ok
            && self.issues.is_empty()
    }
}

/// 验证构建产物。
///
/// `path` 是文件路径；`expected_sha256` 是预期摘要；`expected_size` 是预期大小。
/// 返回值描述验证结果。该函数只读取文件，不修改任何内容。
pub fn verify_artifact(
    path: &str,
    expected_sha256: &str,
    expected_size: u64,
) -> ArtifactVerification {
    let file_path = Path::new(path);
    if !file_path.exists() {
        return ArtifactVerification {
            path: path.to_string(),
            exists: false,
            checksum_matches: false,
            expected_size,
            actual_size: 0,
        };
    }
    let actual_size = std::fs::metadata(file_path).map(|m| m.len()).unwrap_or(0);
    let actual_sha256 = std::fs::read(file_path)
        .map(|content| checksum_hex(&content))
        .unwrap_or_default();
    ArtifactVerification {
        path: path.to_string(),
        exists: true,
        checksum_matches: actual_sha256 == expected_sha256,
        expected_size,
        actual_size,
    }
}

/// 验证 dist 包产物。
///
/// `root` 是 dist 输出目录。函数会重新读取 `manifest.json` 和
/// `poem-core-manifest.json`，校验布局、manifest 条目、文件大小、SHA-256，
/// 并确认 core manifest 中的主二进制摘要与实际二进制一致。
pub fn verify_dist_package(root: &Path) -> Result<DistPackageVerification, String> {
    let layout = audit_dist_layout(root);
    let mut artifacts = Vec::new();
    let mut issues = Vec::new();
    if !layout.passed {
        issues.push(t_with_params(
            "build.verify_dist.missing_layout_paths",
            &[("paths", &layout.missing_paths.join(", "))],
        ));
    }

    let manifest_path = root.join("manifest.json");
    let manifest_text = fs::read_to_string(&manifest_path).map_err(|error| {
        t_with_params(
            "build.verify_dist.cannot_read_manifest",
            &[
                ("path", &manifest_path.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })?;
    let manifest_value: serde_json::Value =
        serde_json::from_str(&manifest_text).map_err(|error| {
            t_with_params(
                "build.verify_dist.manifest_json_invalid",
                &[("error", &error.to_string())],
            )
        })?;
    let entries = manifest_value
        .get("entries")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| t("build.dist_manifest.missing_entries"))?;
    if entries.is_empty() {
        issues.push(t("build.dist_manifest.entries_empty"));
    }
    for entry in entries {
        let file = entry
            .get("file")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| t("build.dist_manifest.entry_missing_file"))?;
        let sha256 = entry
            .get("sha256")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                t_with_params(
                    "build.dist_manifest.entry_missing_sha256",
                    &[("file", file)],
                )
            })?;
        let size = entry
            .get("size")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| {
                t_with_params("build.dist_manifest.entry_missing_size", &[("file", file)])
            })?;
        let verification = verify_artifact(&root.join(file).to_string_lossy(), sha256, size);
        if !verification.exists {
            issues.push(t_with_params(
                "build.verify_dist.entry_file_not_found",
                &[("file", file)],
            ));
        }
        if verification.actual_size != verification.expected_size {
            issues.push(t_with_params(
                "build.verify_dist.entry_size_mismatch",
                &[
                    ("file", file),
                    ("expected", &verification.expected_size.to_string()),
                    ("actual", &verification.actual_size.to_string()),
                ],
            ));
        }
        if !verification.checksum_matches {
            issues.push(t_with_params(
                "build.verify_dist.entry_sha256_mismatch",
                &[("file", file)],
            ));
        }
        artifacts.push(verification);
    }

    let core_manifest_path = root.join("poem-core-manifest.json");
    let core_text = fs::read_to_string(&core_manifest_path).map_err(|error| {
        t_with_params(
            "build.verify_dist.cannot_read_core_manifest",
            &[
                ("path", &core_manifest_path.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })?;
    let core_value: serde_json::Value = serde_json::from_str(&core_text).map_err(|error| {
        t_with_params(
            "build.verify_dist.core_manifest_json_invalid",
            &[("error", &error.to_string())],
        )
    })?;
    let core_sha = core_value
        .get("sha256")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| t("build.core_manifest.missing_sha256"))?;
    let binary_path = root.join(dist_binary_name());
    let binary_content = fs::read(&binary_path).map_err(|error| {
        t_with_params(
            "build.verify_dist.cannot_read_binary",
            &[
                ("path", &binary_path.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })?;
    let binary_sha = checksum_hex(&binary_content);
    if core_sha != binary_sha {
        issues.push(t_with_params(
            "build.verify_dist.sha256_mismatch",
            &[("expected", core_sha), ("actual", &binary_sha)],
        ));
    }
    let install_smoke = verify_install_smoke(root);
    issues.extend(install_smoke.issues.clone());

    Ok(DistPackageVerification {
        passed: layout.passed && install_smoke.passed() && issues.is_empty(),
        layout,
        artifacts,
        install_smoke,
        issues,
    })
}

fn verify_install_smoke(root: &Path) -> InstallSmokeVerification {
    let binary_path = root.join(dist_binary_name());
    let mut issues = Vec::new();
    let binary_exists = binary_path.exists();
    let metadata = fs::metadata(&binary_path).ok();
    let binary_non_empty = metadata.as_ref().is_some_and(|metadata| metadata.len() > 0);
    let binary_name_matches_platform = dist_binary_name_matches_platform(&binary_path);
    let executable_permission_ok = dist_binary_is_executable(&binary_path, metadata.as_ref());

    if !binary_exists {
        issues.push(t_with_params(
            "build.verify_install_smoke.binary_not_found",
            &[("path", &binary_path.display().to_string())],
        ));
    }
    if binary_exists && !binary_non_empty {
        issues.push(t_with_params(
            "build.verify_install_smoke.binary_empty",
            &[("path", &binary_path.display().to_string())],
        ));
    }
    if !binary_name_matches_platform {
        issues.push(t_with_params(
            "build.verify_install_smoke.binary_name_mismatch",
            &[("path", &binary_path.display().to_string())],
        ));
    }
    if !executable_permission_ok {
        issues.push(t_with_params(
            "build.verify_install_smoke.binary_not_executable",
            &[("path", &binary_path.display().to_string())],
        ));
    }

    InstallSmokeVerification {
        binary_path: binary_path.to_string_lossy().replace('\\', "/"),
        binary_exists,
        binary_non_empty,
        binary_name_matches_platform,
        executable_permission_ok,
        issues,
    }
}

fn dist_binary_name_matches_platform(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if cfg!(windows) {
        name.eq_ignore_ascii_case("poem.exe")
    } else {
        name == "poem"
    }
}

#[cfg(unix)]
fn dist_binary_is_executable(_path: &Path, metadata: Option<&fs::Metadata>) -> bool {
    use std::os::unix::fs::PermissionsExt;

    metadata
        .map(|metadata| metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn dist_binary_is_executable(_path: &Path, metadata: Option<&fs::Metadata>) -> bool {
    metadata.is_some()
}

#[cfg(unix)]
fn ensure_dist_binary_executable(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let metadata = fs::metadata(path).map_err(|error| {
        t_with_params(
            "build.ensure_executable.cannot_read_permissions",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })?;
    let mut permissions = metadata.permissions();
    permissions.set_mode(permissions.mode() | 0o755);
    fs::set_permissions(path, permissions).map_err(|error| {
        t_with_params(
            "build.ensure_executable.cannot_set_permissions",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })
}

#[cfg(not(unix))]
fn ensure_dist_binary_executable(_path: &Path) -> Result<(), String> {
    Ok(())
}

/// 平台默认构建目标。
///
/// 返回当前平台对应的默认目标三元组。
pub fn default_target_triple() -> &'static str {
    if cfg!(target_os = "windows") {
        "x86_64-pc-windows-msvc"
    } else if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            "aarch64-apple-darwin"
        } else {
            "x86_64-apple-darwin"
        }
    } else {
        "x86_64-unknown-linux-gnu"
    }
}

/// 常见跨平台构建目标列表。
pub fn common_targets() -> Vec<BuildTarget> {
    vec![
        BuildTarget::new("x86_64-pc-windows-msvc", true),
        BuildTarget::new("x86_64-apple-darwin", true),
        BuildTarget::new("aarch64-apple-darwin", true),
        BuildTarget::new("x86_64-unknown-linux-gnu", true),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验构建计划命令渲染。
    #[test]
    fn build_plan_renders_commands() {
        let plan = BuildPlan::new(
            vec![BuildTarget::new("x86_64-pc-windows-msvc", true)],
            "dist",
            "/workspace",
            "poem",
        );
        let cmds = plan.cargo_commands();
        assert_eq!(cmds.len(), 1);
        assert!(cmds[0].contains("--release"));
        assert!(cmds[0].contains("x86_64-pc-windows-msvc"));
    }

    /// 校验特性参数渲染。
    #[test]
    fn build_target_with_features() {
        let target = BuildTarget::new("x86_64-unknown-linux-gnu", false)
            .with_feature("feat-a")
            .with_feature("feat-b");
        let plan = BuildPlan::new(vec![target], "dist", "/w", "p");
        assert!(plan.cargo_commands()[0].contains("--features feat-a,feat-b"));
    }

    /// 校验 checksum 稳定性。
    #[test]
    fn checksum_is_stable() {
        assert_eq!(checksum(b"abc"), checksum(b"abc"));
        assert_ne!(checksum(b"abc"), checksum(b"def"));
    }

    /// 校验 checksum_hex 格式。
    #[test]
    fn checksum_hex_is_sha256() {
        let hex = checksum_hex(b"abc");
        assert_eq!(hex.len(), 64);
        assert_eq!(
            hex,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    /// 校验 xtask 命令名称。
    #[test]
    fn xtask_command_names() {
        assert_eq!(XtaskCommand::Build.name(), "build");
        assert_eq!(XtaskCommand::Test.name(), "test");
        assert_eq!(XtaskCommand::Package.name(), "package");
        assert_eq!(XtaskCommand::Dist.name(), "dist");
        assert_eq!(XtaskCommand::Clean.name(), "clean");
        assert_eq!(XtaskCommand::Clippy.name(), "clippy");
        assert_eq!(XtaskCommand::FmtCheck.name(), "fmt-check");
    }

    /// 校验分发清单 JSON 渲染。
    #[test]
    fn dist_manifest_renders_json() {
        let mut manifest = DistManifest::new("1.0.0", "2026-01-01T00:00:00Z");
        manifest.add_entry(DistManifestEntry {
            file: "poem.exe".to_string(),
            sha256: checksum_hex(b"poem"),
            size: 1024,
        });
        manifest.validate().unwrap();
        let json = manifest.to_json();
        assert!(json.contains("1.0.0"));
        assert!(json.contains("poem.exe"));
    }

    /// 校验核心 manifest 字段满足发布计划。
    #[test]
    fn core_manifest_validates_and_renders_plan_shape() {
        let manifest = CoreManifest::new(
            "1.2.3",
            "rustc 1.90.0",
            "2026-06-03",
            "windows",
            "x86_64",
            checksum_hex(b"poem.exe"),
        )
        .with_feature("default");
        manifest.validate().unwrap();
        let json = manifest.to_json();
        assert!(json.contains(r#""name":"poem""#));
        assert!(json.contains(r#""rustVersion":"rustc 1.90.0""#));
        assert!(json.contains(r#""protocolVersion":"2026-06-03""#));
        assert!(json.contains(r#""features":["default"]"#));
    }

    /// 校验 dist layout 审计能发现计划要求的缺失路径。
    #[test]
    fn dist_layout_audit_reports_missing_required_paths() {
        let temp =
            std::env::temp_dir().join(format!("poem-build-dist-layout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&temp).unwrap();
        let audit = audit_dist_layout(&temp);
        assert!(!audit.passed);
        assert!(
            audit
                .missing_paths
                .contains(&"poem-core-manifest.json".to_string())
        );
        let _ = std::fs::remove_dir_all(&temp);
    }

    /// 校验 dist 包生成会复制二进制并写入计划要求的 manifest 和目录。
    #[test]
    fn create_dist_package_writes_required_layout() {
        let temp =
            std::env::temp_dir().join(format!("poem-build-create-dist-{}", std::process::id()));
        let source_dir = temp.join("source");
        let dist_dir = temp.join("dist");
        let source = source_dir.join(dist_binary_name());
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(&source, b"binary-content").unwrap();

        let package = create_dist_package(
            &DistPackageSpec::new(
                &source,
                &dist_dir,
                "0.1.0",
                "rustc test",
                "1",
                "windows",
                "x86_64",
            )
            .with_feature("default"),
        )
        .unwrap();

        assert!(package.audit.passed);
        assert!(package.binary_path.exists());
        assert!(package.core_manifest_path.exists());
        assert!(package.manifest_path.exists());
        assert_eq!(
            package.core_manifest.sha256,
            checksum_hex(b"binary-content")
        );
        package.dist_manifest.validate().unwrap();
        let files = package
            .dist_manifest
            .entries
            .iter()
            .map(|entry| entry.file.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        assert!(files.contains(dist_binary_name()));
        assert!(files.contains("poem-core-manifest.json"));
        assert!(files.contains("assets/README.txt"));
        assert!(files.contains("schemas/poem-core-manifest.schema.json"));
        assert!(files.contains("completions/poem.ps1"));
        assert!(files.contains("licenses/UNLICENSED.txt"));
        assert!(dist_dir.join("assets").is_dir());
        assert!(dist_dir.join("schemas").is_dir());
        assert!(dist_dir.join("completions").is_dir());
        assert!(dist_dir.join("licenses").is_dir());
        assert!(dist_dir.join("assets/README.txt").is_file());
        assert!(
            dist_dir
                .join("schemas/poem-core-manifest.schema.json")
                .is_file()
        );
        assert!(dist_dir.join("completions/poem.ps1").is_file());
        assert!(dist_dir.join("licenses/UNLICENSED.txt").is_file());

        let verification = verify_dist_package(&dist_dir).unwrap();
        assert!(verification.passed, "{:?}", verification.issues);
        assert!(verification.install_smoke.passed());
        assert!(verification.install_smoke.binary_non_empty);
        assert_eq!(
            verification.artifacts.len(),
            package.dist_manifest.entries.len()
        );
        assert!(verification.artifacts.iter().all(|artifact| artifact.exists
            && artifact.checksum_matches
            && artifact.actual_size == artifact.expected_size));
        let _ = std::fs::remove_dir_all(&temp);
    }

    /// 校验安装 smoke 会拒绝缺少执行位的 Unix 主二进制。
    #[cfg(unix)]
    #[test]
    fn verify_dist_package_rejects_non_executable_unix_binary() {
        use std::os::unix::fs::PermissionsExt;

        let temp =
            std::env::temp_dir().join(format!("poem-build-install-smoke-{}", std::process::id()));
        let source_dir = temp.join("source");
        let dist_dir = temp.join("dist");
        let source = source_dir.join(dist_binary_name());
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(&source, b"binary-content").unwrap();

        create_dist_package(&DistPackageSpec::new(
            &source,
            &dist_dir,
            "0.1.0",
            "rustc test",
            "1",
            "linux",
            "x86_64",
        ))
        .unwrap();
        let binary = dist_dir.join(dist_binary_name());
        let mut permissions = std::fs::metadata(&binary).unwrap().permissions();
        permissions.set_mode(0o644);
        std::fs::set_permissions(&binary, permissions).unwrap();

        let verification = verify_dist_package(&dist_dir).unwrap();
        assert!(!verification.passed);
        assert!(!verification.install_smoke.executable_permission_ok);
        assert!(
            verification
                .issues
                .iter()
                .any(|issue| issue.contains("install smoke"))
        );
        let _ = std::fs::remove_dir_all(&temp);
    }

    /// 校验 dist smoke 能发现 manifest 条目损坏。
    #[test]
    fn verify_dist_package_rejects_tampered_file() {
        let temp =
            std::env::temp_dir().join(format!("poem-build-verify-dist-{}", std::process::id()));
        let source_dir = temp.join("source");
        let dist_dir = temp.join("dist");
        let source = source_dir.join(dist_binary_name());
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(&source, b"binary-content").unwrap();

        create_dist_package(&DistPackageSpec::new(
            &source,
            &dist_dir,
            "0.1.0",
            "rustc test",
            "1",
            "windows",
            "x86_64",
        ))
        .unwrap();
        std::fs::write(dist_dir.join("assets/README.txt"), b"tampered").unwrap();

        let verification = verify_dist_package(&dist_dir).unwrap();
        assert!(!verification.passed);
        assert!(
            verification
                .issues
                .iter()
                .any(|issue| issue.contains("assets/README.txt"))
        );
        let _ = std::fs::remove_dir_all(&temp);
    }

    /// 校验 dist 包生成不会在缺失二进制时伪造成功。
    #[test]
    fn create_dist_package_rejects_missing_binary() {
        let temp =
            std::env::temp_dir().join(format!("poem-build-missing-dist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let result = create_dist_package(&DistPackageSpec::new(
            temp.join("missing.exe"),
            temp.join("dist"),
            "0.1.0",
            "rustc test",
            "1",
            "windows",
            "x86_64",
        ));
        let error = result.expect_err("missing release binary must fail closed");
        // The human-facing message is localized; the source path is the stable diagnostic.
        assert!(error.contains("missing.exe"), "unexpected error: {error}");
    }

    /// 校验默认目标三元组非空。
    #[test]
    fn default_target_triple_is_nonempty() {
        assert!(!default_target_triple().is_empty());
    }

    /// 校验常见目标列表非空。
    #[test]
    fn common_targets_is_nonempty() {
        assert!(!common_targets().is_empty());
    }

    /// 校验分发路径生成。
    #[test]
    fn dist_path_for_target() {
        let plan = BuildPlan::new(
            vec![BuildTarget::new("x86_64-pc-windows-msvc", true)],
            "dist",
            "/workspace",
            "poem",
        );
        let path = plan.dist_path_for_target(&plan.targets[0]);
        assert!(path.to_string_lossy().contains("x86_64-pc-windows-msvc"));
    }
}
