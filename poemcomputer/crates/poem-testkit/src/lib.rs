//! PoemAI Rust 测试工具。
//!
//! 本 crate 覆盖 fixture 加载、golden 比较、snapshot 测试、mock server、测试环境管理和
//! 断言工具。所有测试工具只操作内存或临时目录，不修改项目文件。

use poem_i18n::{t, t_with_params};
use serde::de::DeserializeOwned;
use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

/// testkit 错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestkitError {
    /// fixture 路径不允许。
    InvalidFixturePath { reason: String },
    /// fixture 读取失败。
    FixtureRead { reason: String },
    /// golden 对照失败。
    GoldenMismatch { expected: String, actual: String },
    /// JSON 解析失败。
    JsonParse { reason: String },
    /// 快照不存在（首次运行时创建）。
    SnapshotCreated { name: String },
    /// 超时。
    Timeout,
    /// 断言失败。
    AssertionFailed { message: String },
}

impl TestkitError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-testkit 子范围 0xP001A001–0xP001A007。
    pub fn error_code(&self) -> &'static str {
        match self {
            TestkitError::InvalidFixturePath { .. } => "0xP001A001",
            TestkitError::FixtureRead { .. } => "0xP001A002",
            TestkitError::GoldenMismatch { .. } => "0xP001A003",
            TestkitError::JsonParse { .. } => "0xP001A004",
            TestkitError::SnapshotCreated { .. } => "0xP001A005",
            TestkitError::Timeout => "0xP001A006",
            TestkitError::AssertionFailed { .. } => "0xP001A007",
        }
    }
}

impl std::fmt::Display for TestkitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            TestkitError::InvalidFixturePath { reason } => {
                write!(
                    f,
                    "{}",
                    t_with_params(
                        "testkit.invalidFixturePath",
                        &[("reason", &reason.to_string())]
                    )
                )
            }
            TestkitError::FixtureRead { reason } => {
                write!(
                    f,
                    "{}",
                    t_with_params(
                        "testkit.fixtureReadFailed",
                        &[("reason", &reason.to_string())]
                    )
                )
            }
            TestkitError::GoldenMismatch { expected, actual } => {
                write!(
                    f,
                    "{}",
                    t_with_params(
                        "testkit.goldenMismatch",
                        &[
                            ("expected", &expected.to_string()),
                            ("actual", &actual.to_string())
                        ]
                    )
                )
            }
            TestkitError::JsonParse { reason } => write!(
                f,
                "{}",
                t_with_params(
                    "testkit.jsonParseFailed",
                    &[("reason", &reason.to_string())]
                )
            ),
            TestkitError::SnapshotCreated { name } => {
                write!(
                    f,
                    "{}",
                    t_with_params("testkit.snapshotCreated", &[("name", &name.to_string())])
                )
            }
            TestkitError::Timeout => write!(f, "[{code}] {}", t("testkit.timeout")),
            TestkitError::AssertionFailed { message } => {
                write!(
                    f,
                    "[{code}] {}",
                    t_with_params("testkit.assertionFailed", &[("message", message)])
                )
            }
        }
    }
}

impl std::error::Error for TestkitError {}

/// fixture 类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixtureKind {
    /// 输入 fixture。
    Input,
    /// 期望输出 fixture。
    Expected,
    /// 配置 fixture。
    Config,
    /// 快照 fixture。
    Snapshot,
}

/// fixture 条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixtureEntry {
    /// fixture 名称。
    pub name: String,
    /// fixture 类型。
    pub kind: FixtureKind,
    /// 文件路径（相对）。
    pub path: String,
    /// 内容。
    pub content: String,
}

/// fixture 加载器。
///
/// 支持加载 JSON、JSONL 和纯文本 fixture 文件。
/// 所有路径相对于 workspace 根目录的 fixtures/ 子目录。
#[derive(Debug, Clone)]
pub struct FixtureLoader {
    /// fixture 根目录。
    root: PathBuf,
    /// 已加载的 fixture 缓存。
    cache: BTreeMap<String, String>,
}

impl FixtureLoader {
    /// 创建 fixture 加载器。
    ///
    /// `root` 是 fixture 根目录。
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            cache: BTreeMap::new(),
        }
    }

    /// 从 workspace 根目录创建 fixture 加载器。
    ///
    /// 自动使用 `{workspace_root}/fixtures/` 作为 fixture 根目录。
    pub fn from_workspace(workspace_root: impl Into<PathBuf>) -> Self {
        Self::new(workspace_root.into().join("fixtures"))
    }

    /// 读取 UTF-8 fixture。
    ///
    /// `relative` 是相对 fixture 路径；返回值是文件文本。
    pub fn read_text(&self, relative: impl AsRef<Path>) -> Result<String, TestkitError> {
        let relative = relative.as_ref();
        reject_unsafe_relative_path(relative)?;
        let path = self.root.join(relative);
        std::fs::read_to_string(&path).map_err(|error| TestkitError::FixtureRead {
            reason: format!("{}: {}", path.display(), error),
        })
    }

    /// 加载 JSON fixture 并反序列化。
    ///
    /// `relative` 是相对路径，如 `"api/response_text_only.json"`。
    /// 返回反序列化后的类型 `T`。
    pub fn load_json<T: DeserializeOwned>(
        &self,
        relative: impl AsRef<Path>,
    ) -> Result<T, TestkitError> {
        let text = self.read_text(relative)?;
        serde_json::from_str(&text).map_err(|e| TestkitError::JsonParse {
            reason: e.to_string(),
        })
    }

    /// 加载 JSONL fixture 并反序列化为行列表。
    ///
    /// `relative` 是相对路径，如 `"session/transcript_v1.jsonl"`。
    /// 每行独立解析，空行被跳过。
    pub fn load_jsonl<T: DeserializeOwned>(
        &self,
        relative: impl AsRef<Path>,
    ) -> Result<Vec<T>, TestkitError> {
        let text = self.read_text(relative)?;
        let mut results = Vec::new();
        for (line_no, line) in text.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let item: T = serde_json::from_str(trimmed).map_err(|e| TestkitError::JsonParse {
                reason: t_with_params(
                    "testkit.fixture.lineParseError",
                    &[
                        ("line_no", &(line_no + 1).to_string()),
                        ("e", &e.to_string()),
                    ],
                ),
            })?;
            results.push(item);
        }
        Ok(results)
    }

    /// 加载纯文本 fixture。
    ///
    /// `relative` 是相对路径，如 `"tui/repl-entry.snapshot.md"`。
    /// 返回文本内容。
    pub fn load_text(&self, relative: impl AsRef<Path>) -> Result<String, TestkitError> {
        self.read_text(relative)
    }

    /// 读取并缓存 fixture。
    ///
    /// `name` 是缓存键；`relative` 是相对路径。
    pub fn load_and_cache(
        &mut self,
        name: &str,
        relative: impl AsRef<Path>,
    ) -> Result<String, TestkitError> {
        if let Some(cached) = self.cache.get(name) {
            return Ok(cached.clone());
        }
        let content = self.read_text(relative)?;
        self.cache.insert(name.to_string(), content.clone());
        Ok(content)
    }

    /// 获取缓存的 fixture。
    pub fn cached(&self, name: &str) -> Option<&str> {
        self.cache.get(name).map(|s| s.as_str())
    }

    /// 清空缓存。
    pub fn clear_cache(&mut self) {
        self.cache.clear();
    }

    /// 列出 fixture 目录下的文件。
    pub fn list_files(&self) -> Result<Vec<String>, TestkitError> {
        list_dir_recursive(&self.root, &self.root)
    }

    /// 获取 fixture 根目录。
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 检查 fixture 文件是否存在。
    pub fn exists(&self, relative: impl AsRef<Path>) -> bool {
        let relative = relative.as_ref();
        if reject_unsafe_relative_path(relative).is_err() {
            return false;
        }
        self.root.join(relative).exists()
    }
}

/// 递归列出目录文件。
fn list_dir_recursive(base: &Path, dir: &Path) -> Result<Vec<String>, TestkitError> {
    let entries = std::fs::read_dir(dir).map_err(|error| TestkitError::FixtureRead {
        reason: format!("{}: {}", dir.display(), error),
    })?;
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| TestkitError::FixtureRead {
            reason: error.to_string(),
        })?;
        let path = entry.path();
        if path.is_dir() {
            files.extend(list_dir_recursive(base, &path)?);
        } else if let Ok(relative) = path.strip_prefix(base)
            && let Some(name) = relative.to_str()
        {
            files.push(name.replace('\\', "/"));
        }
    }
    files.sort();
    Ok(files)
}

/// 拒绝不安全相对路径。
fn reject_unsafe_relative_path(relative: &Path) -> Result<(), TestkitError> {
    if relative.is_absolute() {
        return Err(TestkitError::InvalidFixturePath {
            reason: t("testkit.fixture.absolutePathNotAllowed"),
        });
    }
    for component in relative.components() {
        if matches!(
            component,
            Component::ParentDir | Component::Prefix(_) | Component::RootDir
        ) {
            return Err(TestkitError::InvalidFixturePath {
                reason: t("testkit.fixture.traversalNotAllowed"),
            });
        }
    }
    Ok(())
}

/// 归一化 golden 文本。
///
/// `input` 是待对照文本；返回值会统一换行、去除行尾空白。
pub fn normalize_golden_text(input: &str) -> String {
    input
        .replace("\r\n", "\n")
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
}

/// 断言 golden 文本一致。
///
/// `expected` 是期望文本；`actual` 是实际文本。
pub fn assert_golden_equal(expected: &str, actual: &str) -> Result<(), TestkitError> {
    let expected = normalize_golden_text(expected);
    let actual = normalize_golden_text(actual);
    if expected != actual {
        return Err(TestkitError::GoldenMismatch { expected, actual });
    }
    Ok(())
}

/// 断言包含子串。
///
/// `haystack` 是目标文本；`needle` 是期望子串。
pub fn assert_contains(haystack: &str, needle: &str) -> Result<(), TestkitError> {
    if !haystack.contains(needle) {
        return Err(TestkitError::AssertionFailed {
            message: t_with_params(
                "testkit.expectedContainsButGot",
                &[("expected", needle), ("actual", haystack)],
            ),
        });
    }
    Ok(())
}

/// 断言不包含子串。
pub fn assert_not_contains(haystack: &str, needle: &str) -> Result<(), TestkitError> {
    if haystack.contains(needle) {
        return Err(TestkitError::AssertionFailed {
            message: t_with_params(
                "testkit.expectedNotContainsButContains",
                &[("expected", needle)],
            ),
        });
    }
    Ok(())
}

/// 断言相等。
pub fn assert_eq<T: PartialEq + std::fmt::Debug>(
    expected: T,
    actual: T,
) -> Result<(), TestkitError> {
    if expected != actual {
        return Err(TestkitError::AssertionFailed {
            message: t_with_params(
                "testkit.expectedVsActual",
                &[
                    ("expected", &format!("{:?}", expected)),
                    ("actual", &format!("{:?}", actual)),
                ],
            ),
        });
    }
    Ok(())
}

// ── GoldenComparator ──

/// JSON diff 行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonDiffLine {
    /// diff 类型：`"+"` 新增，`"-"` 删除，`"~"` 修改。
    pub kind: String,
    /// JSON 路径。
    pub path: String,
    /// 旧值（删除/修改时）。
    pub old_value: Option<String>,
    /// 新值（新增/修改时）。
    pub new_value: Option<String>,
}

impl std::fmt::Display for JsonDiffLine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.kind.as_str() {
            "+" => write!(
                f,
                "+ {} = {}",
                self.path,
                self.new_value.as_deref().unwrap_or("null")
            ),
            "-" => write!(
                f,
                "- {} = {}",
                self.path,
                self.old_value.as_deref().unwrap_or("null")
            ),
            "~" => write!(
                f,
                "~ {}: {} -> {}",
                self.path,
                self.old_value.as_deref().unwrap_or("null"),
                self.new_value.as_deref().unwrap_or("null")
            ),
            _ => write!(f, "? {} {}", self.path, self.kind),
        }
    }
}

/// Golden 比较器。
///
/// 支持 JSON 对比和文本快照对比。
/// 对比时可忽略特定字段（如 timestamp、id）。
#[derive(Debug, Clone)]
pub struct GoldenComparator {
    /// 需要忽略的 JSON 字段路径。
    ignore_fields: HashSet<String>,
    /// fixture 加载器引用。
    fixture_root: PathBuf,
}

impl GoldenComparator {
    /// 创建 golden 比较器。
    ///
    /// `fixture_root` 是 golden 文件存储目录。
    pub fn new(fixture_root: impl Into<PathBuf>) -> Self {
        Self {
            ignore_fields: HashSet::new(),
            fixture_root: fixture_root.into(),
        }
    }

    /// 添加需要忽略的字段。
    ///
    /// `field` 是字段名，如 `"id"` 或 `"timestamp"`。
    pub fn ignore_field(mut self, field: impl Into<String>) -> Self {
        self.ignore_fields.insert(field.into());
        self
    }

    /// 对比实际 JSON 值与 fixture 文件。
    ///
    /// `actual` 是实际 JSON 值；`fixture_name` 是 fixture 文件名（不含路径前缀）。
    /// 返回 Ok(()) 表示一致，Err 包含 diff 描述。
    pub fn compare_json(
        &self,
        actual: &serde_json::Value,
        fixture_name: &str,
    ) -> Result<(), Vec<JsonDiffLine>> {
        let fixture_path = self.fixture_root.join(fixture_name);
        let expected_text = match std::fs::read_to_string(&fixture_path) {
            Ok(text) => text,
            Err(_) => {
                // 首次运行：保存实际值作为期望值
                let _ = std::fs::create_dir_all(&self.fixture_root);
                let content = serde_json::to_string_pretty(actual).unwrap_or_default();
                let _ = std::fs::write(&fixture_path, &content);
                return Ok(());
            }
        };
        let expected: serde_json::Value = match serde_json::from_str(&expected_text) {
            Ok(v) => v,
            Err(_) => {
                return Err(vec![JsonDiffLine {
                    kind: "~".to_string(),
                    path: "<root>".to_string(),
                    old_value: Some("invalid JSON".to_string()),
                    new_value: Some(serde_json::to_string(actual).unwrap_or_default()),
                }]);
            }
        };

        let mut diffs = Vec::new();
        self.compare_values(&expected, actual, "", &mut diffs);
        if diffs.is_empty() { Ok(()) } else { Err(diffs) }
    }

    /// 递归对比两个 JSON 值。
    fn compare_values(
        &self,
        expected: &serde_json::Value,
        actual: &serde_json::Value,
        path: &str,
        diffs: &mut Vec<JsonDiffLine>,
    ) {
        // 跳过被忽略的字段
        if let Some(field_name) = path.rsplit('.').next()
            && self.ignore_fields.contains(field_name)
        {
            return;
        }

        match (expected, actual) {
            (serde_json::Value::Object(expected_map), serde_json::Value::Object(actual_map)) => {
                // 检查期望中有的键
                for (key, expected_val) in expected_map {
                    if self.ignore_fields.contains(key.as_str()) {
                        continue;
                    }
                    let child_path = if path.is_empty() {
                        key.clone()
                    } else {
                        format!("{}.{}", path, key)
                    };
                    match actual_map.get(key) {
                        Some(actual_val) => {
                            self.compare_values(expected_val, actual_val, &child_path, diffs);
                        }
                        None => {
                            diffs.push(JsonDiffLine {
                                kind: "-".to_string(),
                                path: child_path,
                                old_value: Some(value_to_string(expected_val)),
                                new_value: None,
                            });
                        }
                    }
                }
                // 检查实际中多出的键
                for (key, actual_val) in actual_map {
                    if self.ignore_fields.contains(key.as_str()) {
                        continue;
                    }
                    if !expected_map.contains_key(key) {
                        let child_path = if path.is_empty() {
                            key.clone()
                        } else {
                            format!("{}.{}", path, key)
                        };
                        diffs.push(JsonDiffLine {
                            kind: "+".to_string(),
                            path: child_path,
                            old_value: None,
                            new_value: Some(value_to_string(actual_val)),
                        });
                    }
                }
            }
            (serde_json::Value::Array(expected_arr), serde_json::Value::Array(actual_arr)) => {
                let max_len = expected_arr.len().max(actual_arr.len());
                for i in 0..max_len {
                    let child_path = format!("{}[{}]", path, i);
                    match (expected_arr.get(i), actual_arr.get(i)) {
                        (Some(e), Some(a)) => {
                            self.compare_values(e, a, &child_path, diffs);
                        }
                        (Some(e), None) => {
                            diffs.push(JsonDiffLine {
                                kind: "-".to_string(),
                                path: child_path,
                                old_value: Some(value_to_string(e)),
                                new_value: None,
                            });
                        }
                        (None, Some(a)) => {
                            diffs.push(JsonDiffLine {
                                kind: "+".to_string(),
                                path: child_path,
                                old_value: None,
                                new_value: Some(value_to_string(a)),
                            });
                        }
                        (None, None) => {}
                    }
                }
            }
            _ => {
                if expected != actual {
                    diffs.push(JsonDiffLine {
                        kind: "~".to_string(),
                        path: path.to_string(),
                        old_value: Some(value_to_string(expected)),
                        new_value: Some(value_to_string(actual)),
                    });
                }
            }
        }
    }
}

/// 将 JSON 值转为字符串表示。
fn value_to_string(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(s) => format!("\"{}\"", s),
        serde_json::Value::Null => "null".to_string(),
        _ => serde_json::to_string(value).unwrap_or_else(|_| format!("{:?}", value)),
    }
}

// ── SnapshotTester ──

/// 快照测试器。
///
/// 首次运行时自动创建快照文件，后续运行时对比。
/// 快照存储在指定目录下，以 `.snapshot.txt` 为后缀。
#[derive(Debug, Clone)]
pub struct SnapshotTester {
    /// 快照存储目录。
    snapshot_dir: PathBuf,
    /// 是否更新已有快照。
    update_mode: bool,
}

impl SnapshotTester {
    /// 创建快照测试器。
    ///
    /// `snapshot_dir` 是快照文件存储目录。
    pub fn new(snapshot_dir: impl Into<PathBuf>) -> Self {
        Self {
            snapshot_dir: snapshot_dir.into(),
            update_mode: false,
        }
    }

    /// 启用更新模式（自动更新已有快照）。
    pub fn with_update_mode(mut self, update: bool) -> Self {
        self.update_mode = update;
        self
    }

    /// 获取快照文件路径。
    fn snapshot_path(&self, name: &str) -> PathBuf {
        self.snapshot_dir.join(format!("{}.snapshot.txt", name))
    }

    /// 断言快照一致。
    ///
    /// `actual` 是实际输出；`snapshot_name` 是快照名称。
    /// 首次运行时创建快照文件并返回 SnapshotCreated，后续运行时对比。
    pub fn assert_snapshot(&self, actual: &str, snapshot_name: &str) -> Result<(), TestkitError> {
        let path = self.snapshot_path(snapshot_name);
        let normalized_actual = normalize_golden_text(actual);
        let is_new = !path.exists();

        if self.update_mode || is_new {
            // 创建或更新快照
            let _ = std::fs::create_dir_all(&self.snapshot_dir);
            std::fs::write(&path, &normalized_actual).map_err(|e| TestkitError::FixtureRead {
                reason: t_with_params(
                    "testkit.snapshot.writeFailed",
                    &[("path", &path.display().to_string()), ("e", &e.to_string())],
                ),
            })?;
            if is_new {
                return Err(TestkitError::SnapshotCreated {
                    name: snapshot_name.to_string(),
                });
            }
            // update_mode 下更新已有快照，返回 Ok
            return Ok(());
        }

        // 对比已有快照
        let expected = std::fs::read_to_string(&path).map_err(|e| TestkitError::FixtureRead {
            reason: t_with_params(
                "testkit.snapshot.readFailed",
                &[("path", &path.display().to_string()), ("e", &e.to_string())],
            ),
        })?;
        let normalized_expected = normalize_golden_text(&expected);

        if normalized_expected != normalized_actual {
            return Err(TestkitError::GoldenMismatch {
                expected: normalized_expected,
                actual: normalized_actual,
            });
        }
        Ok(())
    }

    /// 列出所有已有快照名称。
    pub fn list_snapshots(&self) -> Result<Vec<String>, TestkitError> {
        if !self.snapshot_dir.exists() {
            return Ok(Vec::new());
        }
        let mut names = Vec::new();
        let entries =
            std::fs::read_dir(&self.snapshot_dir).map_err(|e| TestkitError::FixtureRead {
                reason: t_with_params("testkit.snapshot.readDirFailed", &[("e", &e.to_string())]),
            })?;
        for entry in entries {
            let entry = entry.map_err(|e| TestkitError::FixtureRead {
                reason: e.to_string(),
            })?;
            let file_name = entry.file_name();
            let name_str = file_name.to_string_lossy();
            if name_str.ends_with(".snapshot.txt") {
                let snapshot_name = name_str
                    .strip_suffix(".snapshot.txt")
                    .unwrap_or(&name_str)
                    .to_string();
                names.push(snapshot_name);
            }
        }
        names.sort();
        Ok(names)
    }

    /// 删除指定快照。
    pub fn delete_snapshot(&self, name: &str) -> Result<(), TestkitError> {
        let path = self.snapshot_path(name);
        if path.exists() {
            std::fs::remove_file(&path).map_err(|e| TestkitError::FixtureRead {
                reason: t_with_params(
                    "testkit.snapshot.deleteFailed",
                    &[("path", &path.display().to_string()), ("e", &e.to_string())],
                ),
            })?;
        }
        Ok(())
    }

    /// 获取快照目录。
    pub fn snapshot_dir(&self) -> &Path {
        &self.snapshot_dir
    }
}

/// 测试计时器。
#[derive(Debug)]
pub struct TestTimer {
    start: std::time::Instant,
    name: String,
}

impl TestTimer {
    /// 创建并启动测试计时器。
    pub fn start(name: impl Into<String>) -> Self {
        Self {
            start: std::time::Instant::now(),
            name: name.into(),
        }
    }

    /// 停止计时器并返回耗时。
    pub fn stop(self) -> Duration {
        self.start.elapsed()
    }

    /// 获取当前已耗时。
    pub fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }

    /// 断言在预算内完成。
    pub fn assert_within_budget(&self, budget: Duration) -> Result<(), TestkitError> {
        let elapsed = self.elapsed();
        if elapsed > budget {
            return Err(TestkitError::AssertionFailed {
                message: t_with_params(
                    "testkit.budgetExceeded",
                    &[
                        ("name", &self.name),
                        ("elapsed", &format!("{:?}", elapsed)),
                        ("budget", &format!("{:?}", budget)),
                    ],
                ),
            });
        }
        Ok(())
    }
}

/// 测试环境。
#[derive(Debug, Clone)]
pub struct TestEnvironment {
    /// 临时目录。
    pub temp_dir: PathBuf,
    /// 环境变量。
    pub env_vars: BTreeMap<String, String>,
}

impl TestEnvironment {
    /// 创建测试环境。
    ///
    /// `name` 是测试名称；返回值创建临时目录。
    pub fn new(name: &str) -> Self {
        let temp_dir = std::env::temp_dir().join(format!("poem-test-{}", name));
        let _ = std::fs::create_dir_all(&temp_dir);
        Self {
            temp_dir,
            env_vars: BTreeMap::new(),
        }
    }

    /// 设置环境变量。
    pub fn set_env(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.env_vars.insert(key.into(), value.into());
    }

    /// 获取环境变量。
    pub fn get_env(&self, key: &str) -> Option<&str> {
        self.env_vars.get(key).map(|s| s.as_str())
    }

    /// 创建子目录。
    pub fn create_subdir(&self, name: &str) -> Result<PathBuf, TestkitError> {
        let dir = self.temp_dir.join(name);
        std::fs::create_dir_all(&dir).map_err(|e| TestkitError::FixtureRead {
            reason: t_with_params("testkit.env.createDirFailed", &[("e", &e.to_string())]),
        })?;
        Ok(dir)
    }

    /// 写入测试文件。
    pub fn write_file(&self, name: &str, content: &str) -> Result<PathBuf, TestkitError> {
        let path = self.temp_dir.join(name);
        std::fs::write(&path, content).map_err(|e| TestkitError::FixtureRead {
            reason: t_with_params("testkit.env.writeFileFailed", &[("e", &e.to_string())]),
        })?;
        Ok(path)
    }

    /// 清理测试环境。
    pub fn cleanup(&self) {
        let _ = std::fs::remove_dir_all(&self.temp_dir);
    }
}

impl Drop for TestEnvironment {
    fn drop(&mut self) {
        self.cleanup();
    }
}

/// Mock 响应配置。
#[derive(Debug, Clone)]
pub struct MockResponse {
    /// 状态码。
    pub status: u16,
    /// 响应体。
    pub body: String,
    /// 响应头。
    pub headers: BTreeMap<String, String>,
    /// 延迟。
    pub delay: Duration,
}

impl MockResponse {
    /// 创建成功响应。
    pub fn ok(body: impl Into<String>) -> Self {
        Self {
            status: 200,
            body: body.into(),
            headers: BTreeMap::new(),
            delay: Duration::ZERO,
        }
    }

    /// 创建错误响应。
    pub fn error(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            body: message.into(),
            headers: BTreeMap::new(),
            delay: Duration::ZERO,
        }
    }

    /// 设置延迟。
    pub fn with_delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }
}

/// Mock 服务器。
#[derive(Debug, Clone)]
pub struct MockServer {
    /// 路由表。
    routes: BTreeMap<String, MockResponse>,
    /// 请求历史。
    request_log: Vec<String>,
}

impl MockServer {
    /// 创建 mock 服务器。
    pub fn new() -> Self {
        Self {
            routes: BTreeMap::new(),
            request_log: Vec::new(),
        }
    }

    /// 注册路由。
    pub fn route(&mut self, path: impl Into<String>, response: MockResponse) {
        self.routes.insert(path.into(), response);
    }

    /// 处理请求。
    pub fn handle(&mut self, path: &str) -> Option<MockResponse> {
        self.request_log.push(path.to_string());
        self.routes.get(path).cloned()
    }

    /// 获取请求历史。
    pub fn request_log(&self) -> &[String] {
        &self.request_log
    }

    /// 清空请求历史。
    pub fn clear_log(&mut self) {
        self.request_log.clear();
    }
}

impl Default for MockServer {
    fn default() -> Self {
        Self::new()
    }
}

/// 测试套件结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestSuiteResult {
    /// 测试名称。
    pub name: String,
    /// 是否通过。
    pub passed: bool,
    /// 错误信息。
    pub error: Option<String>,
    /// 耗时。
    pub duration_ms: u64,
}

/// 测试套件。
#[derive(Debug, Clone)]
pub struct TestSuite {
    /// 套件名称。
    pub name: String,
    /// 结果列表。
    pub results: Vec<TestSuiteResult>,
}

impl TestSuite {
    /// 创建测试套件。
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            results: Vec::new(),
        }
    }

    /// 添加结果。
    pub fn add_result(&mut self, result: TestSuiteResult) {
        self.results.push(result);
    }

    /// 获取通过数量。
    pub fn passed_count(&self) -> usize {
        self.results.iter().filter(|r| r.passed).count()
    }

    /// 获取失败数量。
    pub fn failed_count(&self) -> usize {
        self.results.iter().filter(|r| !r.passed).count()
    }

    /// 判断是否全部通过。
    pub fn all_passed(&self) -> bool {
        self.results.iter().all(|r| r.passed)
    }

    /// 渲染报告。
    pub fn render(&self) -> String {
        let mut lines = Vec::new();
        lines.push(format!(
            "{}: {} passed, {} failed",
            self.name,
            self.passed_count(),
            self.failed_count()
        ));
        for result in &self.results {
            let status = if result.passed { "ok" } else { "FAIL" };
            let mut line = format!("  {} {} ({}ms)", status, result.name, result.duration_ms);
            if let Some(error) = &result.error {
                line.push_str(&format!(" - {}", error));
            }
            lines.push(line);
        }
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── FixtureLoader 测试 ──

    /// 校验 fixture 加载器路径安全。
    #[test]
    fn fixture_loader_rejects_parent_dir() {
        let loader = FixtureLoader::new(PathBuf::from("fixtures"));
        assert!(loader.read_text("../Cargo.toml").is_err());
    }

    /// 校验从 workspace 创建加载器。
    #[test]
    fn fixture_loader_from_workspace() {
        let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let loader = FixtureLoader::from_workspace(&workspace);
        // fixtures 目录存在
        assert!(loader.root().exists());
    }

    /// 校验加载 JSON fixture。
    #[test]
    fn fixture_loader_load_json() {
        let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let loader = FixtureLoader::from_workspace(&workspace);
        // 加载 api/response_text_only.json
        let value: serde_json::Value = loader
            .load_json("api/response_text_only.json")
            .expect("应能加载 JSON fixture");
        assert!(value.is_object());
        assert_eq!(value["role"], "assistant");
    }

    /// 校验加载 JSONL fixture。
    #[test]
    fn fixture_loader_load_jsonl() {
        let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let loader = FixtureLoader::from_workspace(&workspace);
        // 加载 session/transcript_v1.jsonl
        let entries: Vec<serde_json::Value> = loader
            .load_jsonl("session/transcript_v1.jsonl")
            .expect("应能加载 JSONL fixture");
        assert_eq!(entries.len(), 5);
        assert_eq!(entries[0]["type"], "started");
        assert_eq!(entries[4]["type"], "finished");
    }

    /// 校验加载纯文本 fixture。
    #[test]
    fn fixture_loader_load_text() {
        let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let loader = FixtureLoader::from_workspace(&workspace);
        let text = loader
            .load_text("tui/repl-entry.snapshot.md")
            .expect("应能加载文本 fixture");
        assert!(text.contains("REPL Entry Snapshot"));
    }

    /// 校验列出所有 fixture 文件。
    #[test]
    fn fixture_loader_list_files() {
        let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let loader = FixtureLoader::from_workspace(&workspace);
        let files = loader.list_files().expect("应能列出文件");
        assert!(!files.is_empty());
        // 应包含关键 fixture
        assert!(files.iter().any(|f| f.contains("response_text_only.json")));
        assert!(files.iter().any(|f| f.contains("transcript_v1.jsonl")));
    }

    /// 校验 fixture 存在性检查。
    #[test]
    fn fixture_loader_exists() {
        let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let loader = FixtureLoader::from_workspace(&workspace);
        assert!(loader.exists("api/response_text_only.json"));
        assert!(!loader.exists("api/nonexistent.json"));
    }

    // ── GoldenComparator 测试 ──

    /// 校验 JSON 对比成功。
    #[test]
    fn golden_comparator_json_match() {
        let temp = TestEnvironment::new("golden-match");
        let comparator = GoldenComparator::new(&temp.temp_dir);
        let actual: serde_json::Value =
            serde_json::from_str(r#"{"name":"test","value":42}"#).unwrap();
        // 首次运行会创建文件
        let result = comparator.compare_json(&actual, "test_match.json");
        assert!(result.is_ok());
        // 再次对比应一致
        let result = comparator.compare_json(&actual, "test_match.json");
        assert!(result.is_ok());
    }

    /// 校验 JSON 对比失败输出 diff。
    #[test]
    fn golden_comparator_json_diff() {
        let temp = TestEnvironment::new("golden-diff");
        let comparator = GoldenComparator::new(&temp.temp_dir);
        let v1: serde_json::Value = serde_json::from_str(r#"{"name":"a","value":1}"#).unwrap();
        let v2: serde_json::Value = serde_json::from_str(r#"{"name":"b","value":1}"#).unwrap();
        // 先创建基准文件
        comparator.compare_json(&v1, "test_diff.json").unwrap();
        // 对比不同值
        let result = comparator.compare_json(&v2, "test_diff.json");
        assert!(result.is_err());
        let diffs = result.unwrap_err();
        assert!(diffs.iter().any(|d| d.path == "name"));
    }

    /// 校验忽略字段。
    #[test]
    fn golden_comparator_ignore_fields() {
        let temp = TestEnvironment::new("golden-ignore");
        let comparator = GoldenComparator::new(&temp.temp_dir).ignore_field("id");
        let v1: serde_json::Value = serde_json::from_str(r#"{"id":"abc","name":"test"}"#).unwrap();
        let v2: serde_json::Value = serde_json::from_str(r#"{"id":"xyz","name":"test"}"#).unwrap();
        comparator.compare_json(&v1, "test_ignore.json").unwrap();
        // id 不同但被忽略
        let result = comparator.compare_json(&v2, "test_ignore.json");
        assert!(result.is_ok());
    }

    // ── SnapshotTester 测试 ──

    /// 校验快照首次创建。
    #[test]
    fn snapshot_tester_create() {
        let temp = TestEnvironment::new("snapshot-create");
        let snapshot_dir = temp.temp_dir.join("snapshots");
        let tester = SnapshotTester::new(&snapshot_dir);
        let result = tester.assert_snapshot("Hello, World!", "hello");
        // 首次创建返回 SnapshotCreated
        assert!(matches!(result, Err(TestkitError::SnapshotCreated { .. })));
        assert!(snapshot_dir.join("hello.snapshot.txt").exists());
    }

    /// 校验快照对比成功。
    #[test]
    fn snapshot_tester_match() {
        let temp = TestEnvironment::new("snapshot-match");
        let snapshot_dir = temp.temp_dir.join("snapshots");
        let tester = SnapshotTester::new(&snapshot_dir);
        // 首次创建
        let _ = tester.assert_snapshot("test content", "match_test");
        // 再次对比应一致（注意：首次返回 SnapshotCreated，不返回 Ok）
        // 所以我们直接写文件再对比
        std::fs::create_dir_all(&snapshot_dir).unwrap();
        std::fs::write(
            snapshot_dir.join("match_test2.snapshot.txt"),
            "test content",
        )
        .unwrap();
        let result = tester.assert_snapshot("test content", "match_test2");
        assert!(result.is_ok());
    }

    /// 校验快照对比失败。
    #[test]
    fn snapshot_tester_mismatch() {
        let temp = TestEnvironment::new("snapshot-mismatch");
        let snapshot_dir = temp.temp_dir.join("snapshots");
        std::fs::create_dir_all(&snapshot_dir).unwrap();
        std::fs::write(
            snapshot_dir.join("mismatch.snapshot.txt"),
            "expected content",
        )
        .unwrap();
        let tester = SnapshotTester::new(&snapshot_dir);
        let result = tester.assert_snapshot("actual content", "mismatch");
        assert!(matches!(result, Err(TestkitError::GoldenMismatch { .. })));
    }

    /// 校验快照列表。
    #[test]
    fn snapshot_tester_list() {
        let temp = TestEnvironment::new("snapshot-list");
        let snapshot_dir = temp.temp_dir.join("snapshots");
        std::fs::create_dir_all(&snapshot_dir).unwrap();
        std::fs::write(snapshot_dir.join("a.snapshot.txt"), "a").unwrap();
        std::fs::write(snapshot_dir.join("b.snapshot.txt"), "b").unwrap();
        let tester = SnapshotTester::new(&snapshot_dir);
        let names = tester.list_snapshots().unwrap();
        assert_eq!(names, vec!["a", "b"]);
    }

    // ── 基础工具测试 ──

    /// 校验 golden 归一化。
    #[test]
    fn golden_normalization_is_stable() {
        assert_eq!(normalize_golden_text("a \r\nb  \r\n"), "a\nb");
    }

    /// 校验 golden 对照失败。
    #[test]
    fn golden_mismatch_is_reported() {
        assert!(assert_golden_equal("a", "b").is_err());
    }

    /// 校验包含断言。
    #[test]
    fn assert_contains_works() {
        assert!(assert_contains("hello world", "world").is_ok());
        assert!(assert_contains("hello world", "xyz").is_err());
    }

    /// 校验测试计时器。
    #[test]
    fn test_timer_budget() {
        let timer = TestTimer::start("test");
        std::thread::sleep(Duration::from_millis(10));
        assert!(timer.assert_within_budget(Duration::from_secs(1)).is_ok());
        assert!(timer.assert_within_budget(Duration::from_nanos(1)).is_err());
    }

    /// 校验测试环境。
    #[test]
    fn test_environment() {
        let env = TestEnvironment::new("test-env");
        env.write_file("test.txt", "hello").unwrap();
        let content = std::fs::read_to_string(env.temp_dir.join("test.txt")).unwrap();
        assert_eq!(content, "hello");
    }

    /// 校验 mock 服务器。
    #[test]
    fn mock_server_routing() {
        let mut server = MockServer::new();
        server.route("/api/test", MockResponse::ok("ok"));
        let response = server.handle("/api/test");
        assert!(response.is_some());
        assert_eq!(response.unwrap().body, "ok");
        assert_eq!(server.request_log().len(), 1);
    }

    /// 校验测试套件。
    #[test]
    fn test_suite_report() {
        let mut suite = TestSuite::new("test");
        suite.add_result(TestSuiteResult {
            name: "test1".to_string(),
            passed: true,
            error: None,
            duration_ms: 10,
        });
        suite.add_result(TestSuiteResult {
            name: "test2".to_string(),
            passed: false,
            error: Some("failed".to_string()),
            duration_ms: 20,
        });
        assert_eq!(suite.passed_count(), 1);
        assert_eq!(suite.failed_count(), 1);
        assert!(!suite.all_passed());
        assert!(suite.render().contains("FAIL"));
    }

    /// 校验 JSON diff 行渲染。
    #[test]
    fn json_diff_line_display() {
        let line = JsonDiffLine {
            kind: "~".to_string(),
            path: "name".to_string(),
            old_value: Some("\"old\"".to_string()),
            new_value: Some("\"new\"".to_string()),
        };
        let display = format!("{}", line);
        assert!(display.contains("name"));
        assert!(display.contains("old"));
        assert!(display.contains("new"));
    }
}
