//! PoemAI 1:1 验收体系。
//!
//! 本 crate 覆盖 UI snapshot/layout/color/shortcut/terminal 和功能
//! input/output/error/permission/persistence 的验收测试。

use std::time::Duration;

/// 验收类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcceptanceKind {
    /// UI 验收。
    Ui,
    /// 功能验收。
    Feature,
    /// 性能验收。
    Performance,
    /// 兼容性验收。
    Compatibility,
}

impl AcceptanceKind {
    /// 返回类型名称。
    pub fn name(&self) -> &'static str {
        match self {
            AcceptanceKind::Ui => "ui",
            AcceptanceKind::Feature => "feature",
            AcceptanceKind::Performance => "perf",
            AcceptanceKind::Compatibility => "compat",
        }
    }
}

/// 验收用例。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptanceCase {
    /// 名称。
    pub name: String,
    /// 类型。
    pub kind: AcceptanceKind,
    /// 期望文本。
    pub expected: String,
    /// 描述。
    pub description: String,
    /// 是否跳过。
    pub skip: bool,
}

/// 验收结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptanceResult {
    /// 用例名。
    pub name: String,
    /// 类型。
    pub kind: AcceptanceKind,
    /// 是否通过。
    pub passed: bool,
    /// 差异摘要。
    pub diff: String,
    /// 耗时。
    pub duration: Duration,
}

/// CLI 验收输出。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliRunSnapshot {
    /// 标准输出。
    pub stdout: String,
    /// 标准错误。
    pub stderr: String,
    /// 退出码。
    pub exit_code: i32,
}

/// CLI 1:1 对照用例。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliParityCase {
    /// 用例名称。
    pub name: String,
    /// 命令参数。
    pub args: Vec<String>,
    /// 期望快照。
    pub expected: CliRunSnapshot,
    /// 旧版期望快照（可选）。
    pub legacy_expected: Option<CliRunSnapshot>,
}

/// 验收套件。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AcceptanceSuite {
    /// 用例集合。
    pub cases: Vec<AcceptanceCase>,
    /// 套件名称。
    pub name: String,
}

/// 验收套件报告。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptanceReport {
    /// 通过数量。
    pub passed: usize,
    /// 失败数量。
    pub failed: usize,
    /// 跳过数量。
    pub skipped: usize,
    /// 差异集合。
    pub diffs: Vec<String>,
    /// 总耗时。
    pub total_duration: Duration,
}

impl AcceptanceCase {
    /// 创建验收用例。
    ///
    /// `name` 是名称；`kind` 是类型；`expected` 是期望文本。
    pub fn new(name: impl Into<String>, kind: AcceptanceKind, expected: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            kind,
            expected: expected.into(),
            description: String::new(),
            skip: false,
        }
    }

    /// 设置描述。
    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = desc.into();
        self
    }

    /// 标记为跳过。
    pub fn with_skip(mut self, skip: bool) -> Self {
        self.skip = skip;
        self
    }

    /// 比较实际输出。
    pub fn compare(&self, actual: &str) -> AcceptanceResult {
        if self.skip {
            return AcceptanceResult {
                name: self.name.clone(),
                kind: self.kind,
                passed: true,
                diff: String::new(),
                duration: Duration::ZERO,
            };
        }
        let start = std::time::Instant::now();
        let passed = actual == self.expected;
        let duration = start.elapsed();
        AcceptanceResult {
            name: self.name.clone(),
            kind: self.kind,
            passed,
            diff: if passed {
                String::new()
            } else {
                format!("expected=`{}` actual=`{actual}`", self.expected)
            },
            duration,
        }
    }

    /// 模糊比较（包含匹配）。
    pub fn compare_contains(&self, actual: &str) -> AcceptanceResult {
        if self.skip {
            return AcceptanceResult {
                name: self.name.clone(),
                kind: self.kind,
                passed: true,
                diff: String::new(),
                duration: Duration::ZERO,
            };
        }
        let start = std::time::Instant::now();
        let passed = actual.contains(&self.expected);
        let duration = start.elapsed();
        AcceptanceResult {
            name: self.name.clone(),
            kind: self.kind,
            passed,
            diff: if passed {
                String::new()
            } else {
                format!("expected to contain `{}`, actual=`{actual}`", self.expected)
            },
            duration,
        }
    }
}

impl AcceptanceSuite {
    /// 创建验收套件。
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            cases: Vec::new(),
            name: name.into(),
        }
    }

    /// 添加验收用例。
    pub fn add(&mut self, case: AcceptanceCase) {
        self.cases.push(case);
    }

    /// 运行验收套件。
    ///
    /// `actuals` 是与用例顺序对应的实际输出。
    pub fn run(&self, actuals: &[&str]) -> AcceptanceReport {
        let start = std::time::Instant::now();
        let mut passed = 0;
        let mut failed = 0;
        let mut skipped = 0;
        let mut diffs = Vec::new();
        for (index, case) in self.cases.iter().enumerate() {
            if case.skip {
                skipped += 1;
                continue;
            }
            let actual = actuals.get(index).copied().unwrap_or_default();
            let result = case.compare(actual);
            if result.passed {
                passed += 1;
            } else {
                failed += 1;
                diffs.push(format!("{}:{}", result.name, result.diff));
            }
        }
        AcceptanceReport {
            passed,
            failed,
            skipped,
            diffs,
            total_duration: start.elapsed(),
        }
    }

    /// 运行验收套件（包含匹配模式）。
    pub fn run_contains(&self, actuals: &[&str]) -> AcceptanceReport {
        let start = std::time::Instant::now();
        let mut passed = 0;
        let mut failed = 0;
        let mut skipped = 0;
        let mut diffs = Vec::new();
        for (index, case) in self.cases.iter().enumerate() {
            if case.skip {
                skipped += 1;
                continue;
            }
            let actual = actuals.get(index).copied().unwrap_or_default();
            let result = case.compare_contains(actual);
            if result.passed {
                passed += 1;
            } else {
                failed += 1;
                diffs.push(format!("{}:{}", result.name, result.diff));
            }
        }
        AcceptanceReport {
            passed,
            failed,
            skipped,
            diffs,
            total_duration: start.elapsed(),
        }
    }

    /// 渲染报告。
    pub fn render_report(&self, report: &AcceptanceReport) -> String {
        let mut lines = Vec::new();
        lines.push(format!(
            "Acceptance Suite: {} ({} passed, {} failed, {} skipped, {:?})",
            self.name, report.passed, report.failed, report.skipped, report.total_duration,
        ));
        for diff in &report.diffs {
            lines.push(format!("  FAIL: {}", diff));
        }
        lines.join("\n")
    }
}

impl CliRunSnapshot {
    /// 创建 CLI 快照。
    pub fn new(stdout: impl Into<String>, stderr: impl Into<String>, exit_code: i32) -> Self {
        Self {
            stdout: stdout.into(),
            stderr: stderr.into(),
            exit_code,
        }
    }

    /// 归一化 CLI 输出。
    pub fn normalized(&self) -> Self {
        Self {
            stdout: normalize_cli_text(&self.stdout),
            stderr: normalize_cli_text(&self.stderr),
            exit_code: self.exit_code,
        }
    }
}

impl CliParityCase {
    /// 创建 CLI 1:1 对照用例。
    pub fn new<I, S>(name: impl Into<String>, args: I, expected: CliRunSnapshot) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            name: name.into(),
            args: args.into_iter().map(Into::into).collect(),
            expected,
            legacy_expected: None,
        }
    }

    /// 设置旧版期望快照。
    pub fn with_legacy(mut self, legacy: CliRunSnapshot) -> Self {
        self.legacy_expected = Some(legacy);
        self
    }

    /// 比较实际 CLI 输出。
    pub fn compare(&self, actual: &CliRunSnapshot) -> AcceptanceResult {
        let expected = self.expected.normalized();
        let actual = actual.normalized();
        let passed = expected == actual;
        AcceptanceResult {
            name: self.name.clone(),
            kind: AcceptanceKind::Compatibility,
            passed,
            diff: if passed {
                String::new()
            } else {
                format!(
                    "args={:?} expected_stdout=`{}` actual_stdout=`{}` expected_exit={} actual_exit={}",
                    self.args, expected.stdout, actual.stdout, expected.exit_code, actual.exit_code
                )
            },
            duration: Duration::ZERO,
        }
    }
}

/// 归一化 CLI 文本。
fn normalize_cli_text(text: &str) -> String {
    let normalized_lines = text.replace("\r\n", "\n").replace('\\', "/");
    normalized_lines
        .lines()
        .map(normalize_cli_line)
        .collect::<Vec<_>>()
        .join("\n")
}

/// 归一化单行 CLI 文本。
fn normalize_cli_line(line: &str) -> String {
    if line.starts_with("PoemAI ") && line.ends_with(" rust-cli") {
        return "PoemAI <version> rust-cli".to_string();
    }
    line.to_string()
}

/// UI 验收维度。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiDimension {
    /// 布局。
    Layout,
    /// 颜色。
    Color,
    /// 快捷键。
    Shortcut,
    /// 终端兼容性。
    Terminal,
}

/// UI 验收用例。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiAcceptanceCase {
    /// 名称。
    pub name: String,
    /// 维度。
    pub dimension: UiDimension,
    /// 期望快照。
    pub expected_snapshot: String,
    /// 实际快照。
    pub actual_snapshot: Option<String>,
}

impl UiAcceptanceCase {
    /// 创建 UI 验收用例。
    pub fn new(
        name: impl Into<String>,
        dimension: UiDimension,
        expected: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            dimension,
            expected_snapshot: expected.into(),
            actual_snapshot: None,
        }
    }

    /// 设置实际快照。
    pub fn with_actual(mut self, actual: impl Into<String>) -> Self {
        self.actual_snapshot = Some(actual.into());
        self
    }

    /// 验证。
    pub fn verify(&self) -> AcceptanceResult {
        let actual = self.actual_snapshot.as_deref().unwrap_or("");
        let passed = actual == self.expected_snapshot;
        AcceptanceResult {
            name: self.name.clone(),
            kind: AcceptanceKind::Ui,
            passed,
            diff: if passed {
                String::new()
            } else {
                format!(
                    "UI {:?}: expected=`{}` actual=`{}`",
                    self.dimension, self.expected_snapshot, actual
                )
            },
            duration: Duration::ZERO,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验 UI 和功能验收比较。
    #[test]
    fn acceptance_case_compares_text() {
        let case = AcceptanceCase::new("snapshot", AcceptanceKind::Ui, "PoemAI");
        assert!(case.compare("PoemAI").passed);
        assert!(!case.compare("Other").passed);
    }

    /// 校验包含匹配。
    #[test]
    fn acceptance_case_contains() {
        let case = AcceptanceCase::new("test", AcceptanceKind::Feature, "expected");
        assert!(case.compare_contains("this is expected text").passed);
        assert!(!case.compare_contains("no match").passed);
    }

    /// 校验收用例跳过。
    #[test]
    fn acceptance_case_skip() {
        let case = AcceptanceCase::new("test", AcceptanceKind::Ui, "expected").with_skip(true);
        let result = case.compare("anything");
        assert!(result.passed);
    }

    /// 校验验收套件汇总。
    #[test]
    fn acceptance_suite_reports_failures() {
        let mut suite = AcceptanceSuite::new("test");
        suite.add(AcceptanceCase::new("a", AcceptanceKind::Feature, "one"));
        suite.add(AcceptanceCase::new("b", AcceptanceKind::Ui, "two"));
        let report = suite.run(&["one", "bad"]);
        assert_eq!(report.passed, 1);
        assert_eq!(report.failed, 1);
    }

    /// 校验验收套件包含匹配。
    #[test]
    fn acceptance_suite_contains() {
        let mut suite = AcceptanceSuite::new("test");
        suite.add(AcceptanceCase::new(
            "a",
            AcceptanceKind::Feature,
            "expected",
        ));
        let report = suite.run_contains(&["this is expected text"]);
        assert_eq!(report.passed, 1);
    }

    /// 校验 CLI parity 会归一化版本号和路径分隔符。
    #[test]
    fn cli_parity_case_normalizes_dynamic_output() {
        let case = CliParityCase::new(
            "version",
            ["poem", "--version"],
            CliRunSnapshot::new("PoemAI <version> rust-cli", "", 0),
        );
        assert!(
            case.compare(&CliRunSnapshot::new("PoemAI 0.1.0 rust-cli", "", 0))
                .passed
        );
        let path_case = CliParityCase::new(
            "path",
            ["poem", "session", "resume", "s"],
            CliRunSnapshot::new("transcript=a/b/c", "", 0),
        );
        assert!(
            path_case
                .compare(&CliRunSnapshot::new("transcript=a\\b\\c", "", 0))
                .passed
        );
    }

    /// 校验 CLI parity 会报告退出码差异。
    #[test]
    fn cli_parity_case_reports_exit_code_mismatch() {
        let case = CliParityCase::new(
            "unsupported",
            ["poem", "login"],
            CliRunSnapshot::new("", "not implemented", 2),
        );
        let result = case.compare(&CliRunSnapshot::new("", "not implemented", 1));
        assert!(!result.passed);
        assert!(result.diff.contains("expected_exit=2"));
    }

    /// 校验 UI 验收用例。
    #[test]
    fn ui_acceptance_case() {
        let case = UiAcceptanceCase::new("layout", UiDimension::Layout, "header\nbody\nfooter")
            .with_actual("header\nbody\nfooter");
        let result = case.verify();
        assert!(result.passed);
    }

    /// 校验验收类型名称。
    #[test]
    fn acceptance_kind_names() {
        assert_eq!(AcceptanceKind::Ui.name(), "ui");
        assert_eq!(AcceptanceKind::Feature.name(), "feature");
        assert_eq!(AcceptanceKind::Performance.name(), "perf");
    }

    /// 校验旧版快照对照。
    #[test]
    fn cli_parity_with_legacy() {
        let case = CliParityCase::new(
            "test",
            ["poem", "test"],
            CliRunSnapshot::new("output", "", 0),
        )
        .with_legacy(CliRunSnapshot::new("old_output", "", 0));
        assert!(case.legacy_expected.is_some());
    }
}
