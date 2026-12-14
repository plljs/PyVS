//! PoemAI 行为冻结与基线管理。
//!
//! 本 crate 覆盖 fixture 收集、schema 固定、行为基线、
//! 旧 Node 路径映射冻结和 golden 快照生成。

use std::collections::BTreeMap;

/// 冻结状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FreezeState {
    /// 活跃（可修改）。
    Active,
    /// 冻结（不可修改）。
    Frozen,
    /// 已弃用。
    Deprecated,
}

/// 行为快照条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BehaviorEntry {
    /// 行为名称。
    pub name: String,
    /// 行为描述。
    pub description: String,
    /// 冻结状态。
    pub state: FreezeState,
    /// 期望输出（golden 值）。
    pub expected: String,
}

impl BehaviorEntry {
    /// 创建行为条目。
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        state: FreezeState,
        expected: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            state,
            expected: expected.into(),
        }
    }
}

/// 行为快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BehaviorSnapshot {
    /// 快照版本。
    pub version: String,
    /// 条目集合。
    pub entries: Vec<BehaviorEntry>,
}

impl BehaviorSnapshot {
    /// 创建行为快照。
    ///
    /// `version` 是快照版本号。
    pub fn new(version: impl Into<String>) -> Self {
        Self {
            version: version.into(),
            entries: Vec::new(),
        }
    }

    /// 添加条目。
    pub fn add_entry(&mut self, entry: BehaviorEntry) {
        self.entries.push(entry);
    }

    /// 获取冻结条目。
    pub fn frozen_entries(&self) -> Vec<&BehaviorEntry> {
        self.entries
            .iter()
            .filter(|e| e.state == FreezeState::Frozen)
            .collect()
    }

    /// 渲染快照。
    pub fn render(&self) -> String {
        let mut lines = Vec::new();
        lines.push(format!("Behavior Snapshot v{}", self.version));
        lines.push(format!("Entries: {}", self.entries.len()));
        lines.push(String::new());
        for entry in &self.entries {
            lines.push(format!(
                "  [{:?}] {}: {}",
                entry.state, entry.name, entry.expected,
            ));
        }
        lines.join("\n")
    }
}

/// 旧路径映射。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyPathMapping {
    /// 旧路径。
    pub legacy: String,
    /// Rust 替代模块。
    pub rust_module: String,
    /// 冻结状态。
    pub state: FreezeState,
}

impl LegacyPathMapping {
    /// 创建旧路径映射。
    pub fn new(
        legacy: impl Into<String>,
        rust_module: impl Into<String>,
        state: FreezeState,
    ) -> Self {
        Self {
            legacy: legacy.into(),
            rust_module: rust_module.into(),
            state,
        }
    }
}

/// 冻结清单。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreezeManifest {
    /// 映射集合。
    pub mappings: Vec<LegacyPathMapping>,
    /// 是否允许旧路径执行。
    pub legacy_allowed: bool,
    /// fixture 收集路径。
    pub fixture_dir: String,
}

impl FreezeManifest {
    /// 创建默认冻结清单。
    pub fn default_manifest() -> Self {
        Self {
            legacy_allowed: false,
            fixture_dir: "fixtures".to_string(),
            mappings: vec![
                LegacyPathMapping::new("query.ts", "poem-core", FreezeState::Frozen),
                LegacyPathMapping::new("ink", "poem-tui", FreezeState::Frozen),
                LegacyPathMapping::new("tools", "poem-tools", FreezeState::Frozen),
                LegacyPathMapping::new("services", "poem-api", FreezeState::Frozen),
                LegacyPathMapping::new("package", "poem-build", FreezeState::Frozen),
                LegacyPathMapping::new("src/Tool.ts", "poem-tools::Tool", FreezeState::Frozen),
                LegacyPathMapping::new("src/tools.ts", "poem-tools::registry", FreezeState::Frozen),
                LegacyPathMapping::new("src/query.ts", "poem-core::real_loop", FreezeState::Frozen),
            ],
        }
    }

    /// 判断旧路径是否冻结。
    pub fn is_frozen(&self, legacy: &str) -> bool {
        self.mappings
            .iter()
            .any(|m| m.legacy == legacy && m.state == FreezeState::Frozen)
    }

    /// 获取旧路径对应的 Rust 模块。
    pub fn rust_module_for(&self, legacy: &str) -> Option<&str> {
        self.mappings
            .iter()
            .find(|m| m.legacy == legacy)
            .map(|m| m.rust_module.as_str())
    }

    /// 决策旧路径权限。
    ///
    /// `legacy` 是旧路径；返回值是 allow、deny 或 ask。
    pub fn permission_decision(&self, legacy: &str) -> &'static str {
        if self.legacy_allowed {
            "allow"
        } else if self.is_frozen(legacy) {
            "deny"
        } else {
            "ask"
        }
    }

    /// 渲染冻结摘要。
    pub fn render(&self) -> String {
        let mut lines = Vec::new();
        lines.push(format!(
            "Freeze Manifest (legacy_allowed={}, {} mappings)",
            self.legacy_allowed,
            self.mappings.len()
        ));
        for mapping in &self.mappings {
            lines.push(format!(
                "  {} -> {} [{:?}]",
                mapping.legacy, mapping.rust_module, mapping.state,
            ));
        }
        lines.join("\n")
    }

    /// 渲染 golden 对照摘要。
    pub fn golden_snapshot(&self) -> String {
        format!(
            "legacy_allowed={}\nfixture_dir={}\n{}",
            self.legacy_allowed,
            self.fixture_dir,
            self.render()
        )
    }
}

/// Fixture 条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixtureEntry {
    /// fixture 名称。
    pub name: String,
    /// fixture 类型。
    pub kind: FixtureKind,
    /// 内容。
    pub content: String,
}

/// Fixture 类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixtureKind {
    /// 输入 fixture。
    Input,
    /// 期望输出 fixture。
    Expected,
    /// 配置 fixture。
    Config,
}

/// Fixture 收集器。
#[derive(Debug, Clone)]
pub struct FixtureCollector {
    /// fixture 目录。
    pub dir: String,
    /// 已收集的 fixture。
    pub entries: Vec<FixtureEntry>,
}

impl FixtureCollector {
    /// 创建 fixture 收集器。
    ///
    /// `dir` 是 fixture 目录。
    pub fn new(dir: impl Into<String>) -> Self {
        Self {
            dir: dir.into(),
            entries: Vec::new(),
        }
    }

    /// 添加 fixture。
    pub fn add(&mut self, entry: FixtureEntry) {
        self.entries.push(entry);
    }

    /// 获取指定类型的 fixture。
    pub fn fixtures_with_kind(&self, kind: FixtureKind) -> Vec<&FixtureEntry> {
        self.entries.iter().filter(|e| e.kind == kind).collect()
    }

    /// 渲染 fixture 列表。
    pub fn render(&self) -> String {
        let mut lines = Vec::new();
        lines.push(format!(
            "Fixtures (dir={}, {} entries)",
            self.dir,
            self.entries.len()
        ));
        for entry in &self.entries {
            lines.push(format!("  [{:?}] {}", entry.kind, entry.name));
        }
        lines.join("\n")
    }
}

/// Schema 固定条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaEntry {
    /// schema 名称。
    pub name: String,
    /// schema 版本。
    pub version: String,
    /// schema 内容（JSON）。
    pub schema_json: String,
}

/// Schema 固定器。
#[derive(Debug, Clone)]
pub struct SchemaFreezer {
    /// 已固定的 schema。
    pub entries: BTreeMap<String, SchemaEntry>,
}

impl SchemaFreezer {
    /// 创建 schema 固定器。
    pub fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    /// 固定 schema。
    pub fn freeze(&mut self, entry: SchemaEntry) {
        self.entries.insert(entry.name.clone(), entry);
    }

    /// 检查 schema 是否已固定。
    pub fn is_frozen(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    /// 渲染固定列表。
    pub fn render(&self) -> String {
        let mut lines = Vec::new();
        lines.push(format!("Frozen Schemas: {}", self.entries.len()));
        for (name, entry) in &self.entries {
            lines.push(format!("  {} v{}", name, entry.version));
        }
        lines.join("\n")
    }
}

impl Default for SchemaFreezer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验行为快照。
    #[test]
    fn behavior_snapshot() {
        let mut snapshot = BehaviorSnapshot::new("1.0");
        snapshot.add_entry(BehaviorEntry::new(
            "tool_result_format",
            "工具结果格式",
            FreezeState::Frozen,
            "{\"tool\":\"name\",\"output\":\"...\"}",
        ));
        assert_eq!(snapshot.frozen_entries().len(), 1);
        assert!(snapshot.render().contains("tool_result_format"));
    }

    /// 校验冻结清单。
    #[test]
    fn freeze_manifest() {
        let manifest = FreezeManifest::default_manifest();
        assert!(manifest.is_frozen("query.ts"));
        assert_eq!(manifest.permission_decision("query.ts"), "deny");
        assert_eq!(manifest.permission_decision("unknown.ts"), "ask");
        assert!(manifest.render().contains("ink -> poem-tui"));
        assert!(manifest.golden_snapshot().contains("legacy_allowed=false"));
    }

    /// 校验旧路径映射。
    #[test]
    fn legacy_path_mapping() {
        let manifest = FreezeManifest::default_manifest();
        assert_eq!(manifest.rust_module_for("query.ts"), Some("poem-core"));
        assert_eq!(manifest.rust_module_for("unknown"), None);
    }

    /// 校验 fixture 收集器。
    #[test]
    fn fixture_collector() {
        let mut collector = FixtureCollector::new("/fixtures");
        collector.add(FixtureEntry {
            name: "test_input".to_string(),
            kind: FixtureKind::Input,
            content: "hello".to_string(),
        });
        assert_eq!(collector.fixtures_with_kind(FixtureKind::Input).len(), 1);
        assert!(collector.render().contains("test_input"));
    }

    /// 校验 schema 固定器。
    #[test]
    fn schema_freezer() {
        let mut freezer = SchemaFreezer::new();
        freezer.freeze(SchemaEntry {
            name: "message".to_string(),
            version: "1.0".to_string(),
            schema_json: "{}".to_string(),
        });
        assert!(freezer.is_frozen("message"));
        assert!(!freezer.is_frozen("other"));
        assert!(freezer.render().contains("message v1.0"));
    }

    /// 校验行为状态。
    #[test]
    fn freeze_state_order() {
        assert_ne!(FreezeState::Active, FreezeState::Frozen);
        assert_ne!(FreezeState::Frozen, FreezeState::Deprecated);
    }
}
