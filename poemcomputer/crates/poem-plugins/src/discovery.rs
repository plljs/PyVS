//! 插件发现模块。
//!
//! 扫描 Poem 插件目录，读取 `plugin.toml` 或 `plugin.json` 配置文件，
//! 验证插件完整性。

use crate::error::PluginError;
use crate::manifest::PluginManifest;
#[cfg(test)]
use poem_i18n::t_with_params;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// 返回默认配置主目录，兼容 `POEM_CONFIG_DIR` 与旧项目 `~/.poem` 约定。
fn default_config_home_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("POEM_CONFIG_DIR") {
        return PathBuf::from(expand_tilde(&dir));
    }
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".poem")
}

/// 展开路径开头的 `~`，用于环境变量提供的插件目录。
fn expand_tilde(path: &str) -> String {
    if path == "~" || path.starts_with("~/") || path.starts_with("~\\") {
        let home = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap_or_else(|_| ".".to_string());
        if path == "~" {
            return home;
        }
        return PathBuf::from(home)
            .join(path.trim_start_matches('~').trim_start_matches(['/', '\\']))
            .to_string_lossy()
            .to_string();
    }
    path.to_string()
}

/// 判断环境变量是否表示 true。
fn env_truthy(name: &str) -> bool {
    std::env::var(name)
        .map(|value| {
            matches!(
                value.to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

/// 返回默认插件目录名。
fn default_plugins_dir_name() -> &'static str {
    if env_truthy("POEM_CODE_USE_COWORK_PLUGINS") {
        "cowork_plugins"
    } else {
        "plugins"
    }
}

/// 插件配置文件格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigFormat {
    /// A standalone text skill, with no JSON or executable entry.
    Skill,
    /// TOML 格式。
    Toml,
    /// JSON 格式。
    Json,
}

/// 发现的插件条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredPlugin {
    /// 插件根目录。
    pub root_dir: PathBuf,
    /// 配置文件路径。
    pub config_path: PathBuf,
    /// 配置格式。
    pub config_format: ConfigFormat,
    /// 解析后的 manifest。
    pub manifest: PluginManifest,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PluginDiscoveryDiagnostic {
    pub path: PathBuf,
    pub message: String,
}

#[derive(Debug, Default)]
pub struct PluginDiscoveryReport {
    /// Selected scope rank (user=1, project=2, local=3), retained across roots.
    pub scopes: BTreeMap<String, u8>,
    pub plugins: Vec<DiscoveredPlugin>,
    pub diagnostics: Vec<PluginDiscoveryDiagnostic>,
}

/// 插件发现器。
///
/// 扫描指定目录下的插件配置文件，解析并返回可用插件列表。
#[derive(Debug, Clone)]
pub struct PluginDiscovery {
    /// 插件根目录。
    plugins_dir: PathBuf,
    workspace: Option<PathBuf>,
    snapshot_root: Option<PathBuf>,
}

impl PluginDiscovery {
    /// Fault-isolated discovery for application startup. Invalid packages remain
    /// visible as diagnostics and never prevent unrelated plugins from loading.
    pub fn discover_report(&self) -> Result<PluginDiscoveryReport, PluginError> {
        let mut report = PluginDiscoveryReport::default();
        if !self.plugins_dir.exists() {
            return Ok(report);
        }
        let entries =
            fs::read_dir(&self.plugins_dir).map_err(|e| crate::package::invalid(e.to_string()))?;
        for entry in entries {
            let entry = entry.map_err(|e| crate::package::invalid(e.to_string()))?;
            let path = entry.path();
            // Transaction/recovery directories are never live plugins.
            if entry.file_name().to_string_lossy().starts_with('.') || !path.is_dir() {
                continue;
            }
            match self.try_load_plugin_dir(&path) {
                Ok(Some(plugin)) => report.plugins.push(plugin),
                Ok(None) => {}
                Err(error) => report.diagnostics.push(PluginDiscoveryDiagnostic {
                    path,
                    message: error.to_string(),
                }),
            }
        }
        // Marketplace caches are indexed rather than flat. Only load paths
        // explicitly registered in the index; never recursively execute caches.
        let index_path = self.plugins_dir.join("installed_plugins.json");
        if index_path.is_file() {
            let indexed =
                (|| -> Result<Vec<(PathBuf, bool, String, u8, Option<String>)>, PluginError> {
                    let value: serde_json::Value = serde_json::from_str(
                        &fs::read_to_string(&index_path)
                            .map_err(|e| crate::package::invalid(e.to_string()))?,
                    )
                    .map_err(|e| crate::package::invalid(e.to_string()))?;
                    let records = value
                        .get("plugins")
                        .and_then(serde_json::Value::as_object)
                        .ok_or_else(|| {
                            crate::package::invalid(
                                "installed plugin index requires plugins object",
                            )
                        })?;
                    let mut paths = Vec::new();
                    for (id, entries) in records {
                        let Some(entries) = entries.as_array() else {
                            report.diagnostics.push(PluginDiscoveryDiagnostic {
                                path: index_path.clone(),
                                message: format!("invalid installed plugin records: {id}"),
                            });
                            continue;
                        };
                        for entry in entries {
                            // An indexed package must never escape its scope through the flat scan.
                            if let Some(path) =
                                entry.get("installPath").and_then(serde_json::Value::as_str)
                            {
                                let path = PathBuf::from(path);
                                let path = if path.is_absolute() {
                                    path
                                } else {
                                    self.plugins_dir.join(path)
                                };
                                if let Ok(canonical) = path.canonicalize() {
                                    report.plugins.retain(|plugin| {
                                        plugin.root_dir.canonicalize().ok().as_ref()
                                            != Some(&canonical)
                                    });
                                }
                            }
                            if matches!(
                                entry.get("scope").and_then(serde_json::Value::as_str),
                                Some("project" | "local")
                            ) {
                                let selected = self.workspace.as_deref();
                                let record = entry
                                    .get("projectPath")
                                    .and_then(serde_json::Value::as_str)
                                    .map(Path::new);
                                if !selected.zip(record).is_some_and(|(workspace, project)| {
                                    workspace
                                        .canonicalize()
                                        .unwrap_or_else(|_| workspace.to_path_buf())
                                        == project
                                            .canonicalize()
                                            .unwrap_or_else(|_| project.to_path_buf())
                                }) {
                                    continue;
                                }
                            }
                            let Some(path) = entry
                                .get("installPath")
                                .and_then(serde_json::Value::as_str)
                                .filter(|p| !p.trim().is_empty())
                            else {
                                report.diagnostics.push(PluginDiscoveryDiagnostic {
                                    path: index_path.clone(),
                                    message: format!(
                                        "installed plugin record requires installPath: {id}"
                                    ),
                                });
                                continue;
                            };
                            let path = PathBuf::from(path);
                            let absolute = path.is_absolute();
                            paths.push((
                                if absolute {
                                    path
                                } else {
                                    self.plugins_dir.join(path)
                                },
                                absolute,
                                id.clone(),
                                match entry.get("scope").and_then(serde_json::Value::as_str) {
                                    Some("local") => 3u8,
                                    Some("project") => 2,
                                    _ => 1,
                                },
                                entry
                                    .get("version")
                                    .and_then(serde_json::Value::as_str)
                                    .map(str::to_owned),
                            ));
                        }
                    }
                    Ok(paths)
                })();
            match indexed {
                Err(error) => report.diagnostics.push(PluginDiscoveryDiagnostic {
                    path: index_path,
                    message: error.to_string(),
                }),
                Ok(paths) => {
                    let root = self
                        .plugins_dir
                        .canonicalize()
                        .map_err(|e| crate::package::invalid(e.to_string()))?;
                    // Indexed identity takes precedence over a flat scan of the same path.
                    let mut seen = std::collections::BTreeSet::new();
                    let mut selected_scopes = BTreeMap::<String, u8>::new();
                    let mut paths = paths;
                    paths.sort_by(|a, b| b.3.cmp(&a.3));
                    for (path, absolute, id, scope, version) in paths {
                        if selected_scopes
                            .get(&id)
                            .is_some_and(|selected| *selected > scope)
                        {
                            continue;
                        }
                        let loaded = (|| {
                            let canonical = path
                                .canonicalize()
                                .map_err(|e| crate::package::invalid(e.to_string()))?;
                            if !absolute && !canonical.starts_with(&root) {
                                return Err(crate::package::invalid(
                                    "indexed plugin escapes plugin directory",
                                ));
                            }
                            if seen.contains(&canonical) {
                                return Ok(None);
                            }
                            report.plugins.retain(|plugin| {
                                plugin.root_dir.canonicalize().ok().as_ref() != Some(&canonical)
                            });
                            let plugin =
                                self.load_indexed_plugin_dir(&path, &id, version.as_deref())?;
                            seen.insert(canonical);
                            selected_scopes.insert(id.clone(), scope);
                            report.scopes.insert(id.clone(), scope);
                            Ok(Some(plugin))
                        })();
                        match loaded {
                            Ok(Some(plugin)) => report.plugins.push(plugin),
                            Ok(None) => {}
                            Err(error) => report.diagnostics.push(PluginDiscoveryDiagnostic {
                                path,
                                message: error.to_string(),
                            }),
                        }
                    }
                }
            }
        }
        report
            .plugins
            .sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
        let mut counts = BTreeMap::new();
        for plugin in &report.plugins {
            *counts.entry(plugin.manifest.id.clone()).or_insert(0usize) += 1;
        }
        report.plugins.retain(|plugin| {
            if counts[&plugin.manifest.id] > 1 {
                report.diagnostics.push(PluginDiscoveryDiagnostic {
                    path: plugin.root_dir.clone(),
                    message: format!("ambiguous duplicate plugin id: {}", plugin.manifest.id),
                });
                false
            } else {
                true
            }
        });
        for plugin in &report.plugins {
            report.scopes.entry(plugin.manifest.id.clone()).or_insert(1);
        }
        report.diagnostics.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(report)
    }
    /// 创建插件发现器。
    ///
    /// `plugins_dir` 是插件根目录路径。
    pub fn new(plugins_dir: impl Into<PathBuf>) -> Self {
        Self {
            plugins_dir: plugins_dir.into(),
            workspace: None,
            snapshot_root: None,
        }
    }

    pub fn for_workspace(mut self, workspace: impl Into<PathBuf>) -> Self {
        self.workspace = Some(workspace.into());
        self
    }

    pub fn with_snapshot_root(mut self, path: impl Into<PathBuf>) -> Self {
        self.snapshot_root = Some(path.into());
        self
    }

    /// 使用默认路径创建发现器。
    ///
    /// 默认路径为 `POEM_CODE_PLUGIN_CACHE_DIR` 或 `POEM_CONFIG_DIR/plugins` 或 `~/.poem/plugins`。
    pub fn with_default_path() -> Self {
        if let Ok(dir) = std::env::var("POEM_CODE_PLUGIN_CACHE_DIR") {
            let path = PathBuf::from(expand_tilde(&dir));
            return Self::new(
                poem_config::cache_migration::redirected_directory(&path).unwrap_or(path),
            );
        }
        let source = default_config_home_dir().join(default_plugins_dir_name());
        Self::new(poem_config::cache_migration::redirected_directory(&source).unwrap_or(source))
    }

    /// 扫描目录并发现所有插件。
    ///
    /// 遍历 `plugins_dir` 下的子目录，查找 TS 标准 `.poem-plugin/plugin.json`
    /// 以及兼容格式。
    pub fn discover(&self) -> Result<Vec<DiscoveredPlugin>, PluginError> {
        let report = self.discover_report()?;
        for diagnostic in report.diagnostics {
            tracing::warn!(path = %diagnostic.path.display(), message = %diagnostic.message, "plugin discovery failed");
        }
        Ok(report.plugins)
    }

    /// Load and validate a plugin rooted at one explicit directory.
    ///
    /// Install and update flows use this entry point before copying files so
    /// they apply exactly the same manifest precedence as runtime discovery.
    pub fn discover_plugin_dir(dir: impl AsRef<Path>) -> Result<DiscoveredPlugin, PluginError> {
        let dir = dir.as_ref();
        if !dir.is_dir() {
            return Err(PluginError::InvalidInput {
                reason: format!("plugin source is not a directory: {}", dir.display()),
            });
        }
        Self::new(
            dir.parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from(".")),
        )
        .try_load_plugin_dir(dir)?
        .ok_or_else(|| PluginError::InvalidInput {
            reason: format!("plugin manifest not found in {}", dir.display()),
        })
    }

    /// A non-strict marketplace entry can be the sole manifest. LSP-only
    /// packages commonly contain just README/LICENSE plus this catalog record.
    fn load_indexed_plugin_dir(
        &self,
        dir: &Path,
        id: &str,
        version: Option<&str>,
    ) -> Result<DiscoveredPlugin, PluginError> {
        use serde_json::Value;
        let identity = crate::parse_plugin_identifier(id);
        let mut existing = self.try_load_plugin_dir(dir)?;
        let mut catalog = None;
        if let Some(version) = version {
            crate::validate_plugin_name(id)?;
            if !crate::manifest::is_valid_version(version) {
                return Err(crate::package::invalid("invalid indexed version"));
            }
            let path = self
                .snapshot_root
                .clone()
                .unwrap_or_else(|| self.plugins_dir.join(".manifest-snapshots"))
                .join(id)
                .join(format!("{version}.json"));
            if path.is_file() {
                let entry: Value =
                    serde_json::from_str(&crate::manifest::read_manifest_text(&path)?)
                        .map_err(|e| crate::package::invalid(e.to_string()))?;
                if entry.get("name").and_then(Value::as_str) != Some(identity.name.as_str())
                    || entry.get("version").and_then(Value::as_str) != Some(version)
                {
                    return Err(crate::package::invalid(
                        "installed manifest snapshot identity mismatch",
                    ));
                }
                catalog = Some((path, entry));
            }
        }
        if catalog.is_none()
            && let Some(marketplace) = identity.marketplace.as_deref()
        {
            crate::validate_marketplace_name(marketplace)?;
            let default = self
                .plugins_dir
                .join("marketplaces")
                .join(marketplace)
                .join(".claude-plugin/marketplace.json");
            let path = if default.is_file() {
                Some(default)
            } else {
                let known = self.plugins_dir.join("known_marketplaces.json");
                fs::read_to_string(known)
                    .ok()
                    .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                    .and_then(|value| {
                        value
                            .get(marketplace)?
                            .get("installLocation")?
                            .as_str()
                            .map(PathBuf::from)
                    })
                    .map(|root| root.join(".claude-plugin/marketplace.json"))
                    .filter(|path| path.is_file())
            };
            if let Some(path) = path {
                let value: Value = serde_json::from_str(
                    &fs::read_to_string(&path)
                        .map_err(|e| crate::package::invalid(e.to_string()))?,
                )
                .map_err(|e| {
                    crate::package::invalid(format!("invalid marketplace catalog: {e}"))
                })?;
                let matches = value
                    .get("plugins")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|entry| {
                        entry.get("name").and_then(Value::as_str) == Some(identity.name.as_str())
                    })
                    .collect::<Vec<_>>();
                if matches.len() > 1 {
                    return Err(crate::package::invalid(
                        "ambiguous marketplace plugin entry",
                    ));
                }
                if let Some(entry) = matches.first() {
                    catalog = Some((path, (*entry).clone()));
                }
            }
        }
        if let Some((path, entry)) = catalog {
            if existing
                .as_ref()
                .is_some_and(|plugin| plugin.config_format == ConfigFormat::Skill)
            {
                // SKILL.md is a contribution, not a competing plugin.json.
                existing = None;
            }
            let strict = entry.get("strict").and_then(Value::as_bool).unwrap_or(true);
            let same_version = version.is_none()
                || entry.get("version").and_then(Value::as_str).is_none()
                || entry.get("version").and_then(Value::as_str) == version;
            if !same_version && existing.is_none() {
                return Err(crate::package::invalid(
                    "installed version does not match marketplace-only manifest; the original declaration is unavailable: reinstall the exact installed version or restore its manifest snapshot",
                ));
            }
            if same_version {
                let mut supplemental = PluginManifest::parse_manifest_text(&entry.to_string())?;
                if entry.get("version").is_none() {
                    if let Some(version) = version {
                        supplemental.version = version.to_owned();
                    }
                }
                if supplemental.skills.is_empty() && dir.join("SKILL.md").is_file() {
                    supplemental.skills.push("./SKILL.md".into());
                }
                if entry.get("entry").is_none() && supplemental.tools.is_empty() {
                    supplemental.runtime = crate::package::PluginRuntime::Declarative;
                    supplemental.entry.clear();
                }
                if let Some(plugin) = &mut existing {
                    plugin
                        .manifest
                        .supplement_from_marketplace_manifest_checked(&supplemental, strict)?;
                    if plugin.manifest.mcp_servers.is_none() {
                        plugin.manifest.mcp_servers = supplemental.mcp_servers;
                    }
                    if plugin.manifest.lsp_servers.is_none() {
                        plugin.manifest.lsp_servers = supplemental.lsp_servers;
                    }
                } else if !strict {
                    existing = Some(DiscoveredPlugin {
                        root_dir: dir.to_path_buf(),
                        config_path: path,
                        config_format: ConfigFormat::Json,
                        manifest: supplemental,
                    });
                }
            }
        }
        let mut plugin = existing.ok_or_else(|| {
            crate::package::invalid(
                "indexed plugin manifest not found (or marketplace requires a standalone manifest)",
            )
        })?;
        if plugin.config_format == ConfigFormat::Skill {
            plugin.manifest.id = identity.name.clone();
            if let Some(version) = version {
                plugin.manifest.version = version.to_owned();
            }
        }
        if plugin.manifest.id != identity.name && plugin.manifest.id != id {
            return Err(crate::package::invalid(
                "indexed plugin id does not match manifest",
            ));
        }
        if version.is_some_and(|version| version != plugin.manifest.version) {
            return Err(crate::package::invalid(
                "indexed plugin version does not match manifest",
            ));
        }
        plugin.manifest.id = id.to_owned();
        plugin.manifest.validate()?;
        Ok(plugin)
    }

    /// 尝试从单个目录加载插件配置。
    fn try_load_plugin_dir(&self, dir: &Path) -> Result<Option<DiscoveredPlugin>, PluginError> {
        // The portable root is canonical; legacy overlay files never replace it.
        let portable_path = dir.join("plugin.json");
        if portable_path.is_file() {
            let source = crate::manifest::read_manifest_text(&portable_path)?;
            let value: serde_json::Value = serde_json::from_str(&source)
                .map_err(|e| crate::package::invalid(e.to_string()))?;
            let portable = match value.as_object() {
                Some(object) => PluginManifest::uses_portable_manifest(object)?,
                None => false,
            };
            if portable {
                let mut manifest = PluginManifest::parse_manifest_text(&source)?;
                if value.pointer("/extensions/com.openai").is_none() {
                    let overlay = dir.join(".codex-plugin/plugin.json");
                    if overlay.is_file() {
                        let overlay = crate::package::resolve_package_asset(
                            dir,
                            ".codex-plugin/plugin.json",
                        )?;
                        let overlay = PluginManifest::parse_manifest_text(
                            &crate::manifest::read_manifest_text(overlay)?,
                        )?;
                        manifest.commands = overlay.commands;
                        manifest.agents = overlay.agents;
                        manifest.skills.extend(overlay.skills);
                        manifest.hooks = overlay.hooks;
                    }
                }
                if dir.join("mcp.json").is_file() {
                    crate::package::resolve_package_asset(dir, "mcp.json")?;
                    manifest.mcp_servers = Some(serde_json::Value::String("./mcp.json".into()));
                }
                return Ok(Some(DiscoveredPlugin {
                    root_dir: dir.into(),
                    config_path: portable_path,
                    config_format: ConfigFormat::Json,
                    manifest,
                }));
            }
        }
        for candidate in manifest_candidates(dir) {
            if !candidate.path.exists() {
                continue;
            }
            let content = crate::manifest::read_manifest_text(&candidate.path)?;
            let mut manifest = match candidate.format {
                ConfigFormat::Skill => unreachable!(),
                ConfigFormat::Toml => parse_toml_manifest(&content)?,
                ConfigFormat::Json => PluginManifest::parse_manifest_text(&content)?,
            };
            if candidate.format == ConfigFormat::Json {
                let raw: serde_json::Value = serde_json::from_str(&content)
                    .map_err(|e| crate::package::invalid(e.to_string()))?;
                if raw.get("entry").is_none() && manifest.tools.is_empty() {
                    manifest.runtime = crate::package::PluginRuntime::Declarative;
                }
                if manifest.mcp_servers.is_none() {
                    for filename in ["mcp.json", ".mcp.json"] {
                        if dir.join(filename).is_file() {
                            crate::package::resolve_package_asset(dir, filename)?;
                            manifest.mcp_servers =
                                Some(serde_json::Value::String(format!("./{filename}")));
                            break;
                        }
                    }
                }
            }
            return Ok(Some(DiscoveredPlugin {
                root_dir: dir.to_path_buf(),
                config_path: candidate.path,
                config_format: candidate.format,
                manifest,
            }));
        }

        if dir.join("SKILL.md").is_file() {
            crate::package::resolve_package_asset(dir, "SKILL.md")?;
            return Ok(Some(DiscoveredPlugin {
                root_dir: dir.into(),
                config_path: dir.join("SKILL.md"),
                config_format: ConfigFormat::Skill,
                manifest: crate::package::standalone_skill_manifest(dir)?,
            }));
        }
        Ok(None)
    }

    /// 获取插件目录路径。
    pub fn plugins_dir(&self) -> &Path {
        &self.plugins_dir
    }
}

struct ManifestCandidate {
    path: PathBuf,
    format: ConfigFormat,
}

fn manifest_candidates(dir: &Path) -> [ManifestCandidate; 5] {
    [
        ManifestCandidate {
            path: dir.join(".poem-plugin").join("plugin.json"),
            format: ConfigFormat::Json,
        },
        ManifestCandidate {
            path: dir.join(".codex-plugin").join("plugin.json"),
            format: ConfigFormat::Json,
        },
        ManifestCandidate {
            path: dir.join(".claude-plugin").join("plugin.json"),
            format: ConfigFormat::Json,
        },
        ManifestCandidate {
            path: dir.join("plugin.toml"),
            format: ConfigFormat::Toml,
        },
        ManifestCandidate {
            path: dir.join("plugin.json"),
            format: ConfigFormat::Json,
        },
    ]
}

/// 从 TOML 文本解析 manifest。
///
/// 支持简单的 `[plugin]` 段落格式。
pub(crate) fn parse_toml_manifest(source: &str) -> Result<PluginManifest, PluginError> {
    crate::manifest::validate_manifest_source_size(source.len())?;
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let invalid = |reason: String| PluginError::InvalidInput { reason };
    let mut root: toml::Table =
        toml::from_str(source).map_err(|error| invalid(format!("Invalid plugin TOML: {error}")))?;
    let mut table = if let Some(plugin) = root.remove("plugin") {
        let mut plugin = plugin
            .as_table()
            .cloned()
            .ok_or_else(|| invalid("plugin must be a TOML table".into()))?;
        if let Some(dependencies) = root.remove("dependencies") {
            if plugin.insert("dependencies".into(), dependencies).is_some() {
                return Err(invalid("dependencies declared twice".into()));
            }
        }
        if let Some(optional) = root.remove("optionalDependencies") {
            if plugin
                .insert("optionalDependencies".into(), optional)
                .is_some()
            {
                return Err(invalid("optionalDependencies declared twice".into()));
            }
        }
        if !root.is_empty() {
            return Err(invalid("Do not mix [plugin] and root plugin fields".into()));
        }
        plugin
    } else {
        root
    };
    for key in ["id", "version", "entry"] {
        if !table.get(key).is_some_and(toml::Value::is_str) {
            return Err(invalid(format!("plugin TOML requires string {key}")));
        }
    }
    let dependencies = table
        .remove("dependencies")
        .map(|value| {
            let entries = value
                .as_table()
                .ok_or_else(|| invalid("TOML dependencies must be a table".into()))?;
            entries
                .iter()
                .map(|(id, value)| {
                    value
                        .as_str()
                        .map(|range| (id.clone(), range.to_string()))
                        .ok_or_else(|| invalid(format!("dependency {id} version must be a string")))
                })
                .collect::<Result<BTreeMap<_, _>, _>>()
        })
        .transpose()?
        .unwrap_or_default();
    let value = serde_json::to_value(table).map_err(|error| invalid(error.to_string()))?;
    let mut manifest = PluginManifest::parse_manifest_text(&value.to_string())?;
    manifest.dependencies = dependencies;
    manifest.validate()?;
    Ok(manifest)
}

/// 验证插件完整性。
///
/// 检查入口文件是否存在，返回是否通过验证。
pub fn verify_integrity(plugin: &DiscoveredPlugin) -> Result<bool, PluginError> {
    if plugin.manifest.runtime == crate::package::PluginRuntime::Declarative {
        return Ok(plugin.config_path.is_file() && plugin.manifest.tools.is_empty());
    }
    if !plugin.root_dir.join(&plugin.manifest.entry).exists() {
        return Ok(false);
    }
    Ok(crate::package::resolve_package_asset(&plugin.root_dir, &plugin.manifest.entry)?.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::{Mutex, OnceLock};

    static ENV_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    #[test]
    fn manifest_budget_rejects_json_toml_and_overlay_without_hiding_healthy_plugins() {
        let temp = tempfile::tempdir().unwrap();
        let oversized = " ".repeat(crate::manifest::MAX_PLUGIN_MANIFEST_BYTES + 1);
        for (name, file) in [("json", "plugin.json"), ("toml", "plugin.toml")] {
            let root = temp.path().join(name);
            fs::create_dir(&root).unwrap();
            fs::write(root.join(file), &oversized).unwrap();
            assert!(
                PluginDiscovery::discover_plugin_dir(root)
                    .unwrap_err()
                    .to_string()
                    .contains("exceeds 8 MiB")
            );
        }
        let overlay = temp.path().join("overlay");
        fs::create_dir_all(overlay.join(".codex-plugin")).unwrap();
        fs::write(
            overlay.join("plugin.json"),
            format!(
                r#"{{"$schema":"{}","name":"overlay"}}"#,
                crate::package::AGENT_PLUGIN_SCHEMA
            ),
        )
        .unwrap();
        fs::write(overlay.join(".codex-plugin/plugin.json"), oversized).unwrap();
        assert!(
            PluginDiscovery::discover_plugin_dir(overlay)
                .unwrap_err()
                .to_string()
                .contains("exceeds 8 MiB")
        );
        let healthy = temp.path().join("healthy");
        fs::create_dir(&healthy).unwrap();
        fs::write(healthy.join("plugin.json"), r#"{"name":"healthy"}"#).unwrap();
        let report = PluginDiscovery::new(temp.path()).discover_report().unwrap();
        assert_eq!(report.plugins.len(), 1);
        assert_eq!(report.plugins[0].manifest.id, "healthy");
        assert_eq!(report.diagnostics.len(), 3);
    }

    struct EnvGuard {
        key: &'static str,
        original: Option<String>,
    }

    impl EnvGuard {
        fn set(key: &'static str, value: &Path) -> Self {
            Self::set_str(key, &value.to_string_lossy())
        }

        fn set_str(key: &'static str, value: &str) -> Self {
            let original = std::env::var(key).ok();
            // 测试持有 ENV_LOCK 时才修改进程环境，避免并发读写。
            unsafe {
                std::env::set_var(key, value);
            }
            Self { key, original }
        }

        fn remove(key: &'static str) -> Self {
            let original = std::env::var(key).ok();
            // 测试持有 ENV_LOCK 时才修改进程环境，避免并发读写。
            unsafe {
                std::env::remove_var(key);
            }
            Self { key, original }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            if let Some(value) = &self.original {
                // 测试持有 ENV_LOCK 时才恢复进程环境，避免并发读写。
                unsafe {
                    std::env::set_var(self.key, value);
                }
            } else {
                // 测试持有 ENV_LOCK 时才恢复进程环境，避免并发读写。
                unsafe {
                    std::env::remove_var(self.key);
                }
            }
        }
    }

    fn create_temp_plugin(
        dir: &Path,
        name: &str,
        config: &str,
        format: &str,
    ) -> Result<(), String> {
        let plugin_dir = dir.join(name);
        fs::create_dir_all(&plugin_dir).map_err(|e| {
            t_with_params(
                "plugins.discovery.createDirFailed",
                &[("error", &e.to_string())],
            )
        })?;
        let filename = match format {
            "toml" => "plugin.toml",
            "json" => "plugin.json",
            other => {
                return Err(t_with_params(
                    "plugins.discovery.unsupportedFormat",
                    &[("format", other)],
                ));
            }
        };
        fs::write(plugin_dir.join(filename), config).map_err(|e| {
            t_with_params(
                "plugins.discovery.writeConfigFailed",
                &[("error", &e.to_string())],
            )
        })?;
        // 创建入口文件
        fs::write(plugin_dir.join("index.js"), "// plugin entry").map_err(|e| {
            t_with_params(
                "plugins.discovery.writeEntryFailed",
                &[("error", &e.to_string())],
            )
        })?;
        Ok(())
    }

    #[test]
    fn discover_finds_toml_plugins() {
        let dir = tempfile::tempdir().unwrap();
        create_temp_plugin(
            dir.path(),
            "my-plugin",
            r#"id = "my-plugin"
version = "1.0.0"
entry = "index.js"
description = "A test plugin"
author = "Test"
"#,
            "toml",
        )
        .unwrap();

        let discovery = PluginDiscovery::new(dir.path());
        let plugins = discovery.discover().unwrap();
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].manifest.id, "my-plugin");
        assert_eq!(plugins[0].config_format, ConfigFormat::Toml);
    }

    #[test]
    fn discover_finds_json_plugins() {
        let dir = tempfile::tempdir().unwrap();
        create_temp_plugin(
            dir.path(),
            "json-plugin",
            r#"{"id":"json-plugin","version":"2.0.0","entry":"index.js","permissions":[]}"#,
            "json",
        )
        .unwrap();

        let discovery = PluginDiscovery::new(dir.path());
        let plugins = discovery.discover().unwrap();
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].manifest.id, "json-plugin");
        assert_eq!(plugins[0].config_format, ConfigFormat::Json);
    }

    #[test]
    fn discover_plugin_dir_uses_runtime_manifest_precedence() {
        let temp = tempfile::tempdir().unwrap();
        let plugin_dir = temp.path().join("explicit");
        fs::create_dir_all(plugin_dir.join(".poem-plugin")).unwrap();
        fs::write(
            plugin_dir.join(".poem-plugin").join("plugin.json"),
            r#"{"name":"preferred","version":"2.0.0","entry":"index.js"}"#,
        )
        .unwrap();
        fs::write(
            plugin_dir.join("plugin.json"),
            r#"{"id":"legacy","version":"1.0.0","entry":"index.js"}"#,
        )
        .unwrap();
        fs::write(plugin_dir.join("index.js"), "entry").unwrap();

        let plugin = PluginDiscovery::discover_plugin_dir(&plugin_dir).unwrap();
        assert_eq!(plugin.manifest.id, "preferred");
        assert_eq!(
            plugin.config_path,
            plugin_dir.join(".poem-plugin").join("plugin.json")
        );
    }

    #[test]
    fn portable_extensions_require_schema_even_with_legacy_overlay() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("bad");
        fs::create_dir_all(root.join(".poem-plugin")).unwrap();
        fs::write(
            root.join(".poem-plugin/plugin.json"),
            r#"{"name":"legacy"}"#,
        )
        .unwrap();
        fs::write(root.join("plugin.json"), r#"{"name":"portable","extensions":{"com.poem":{"commands":{"office":{"content":"Office"}}}}}"#).unwrap();
        let error = PluginDiscovery::discover_plugin_dir(&root)
            .unwrap_err()
            .to_string();
        assert!(error.contains("missing $schema"));
        let healthy = temp.path().join("healthy");
        fs::create_dir_all(&healthy).unwrap();
        fs::write(healthy.join("plugin.json"), r#"{"name":"healthy"}"#).unwrap();
        let report = PluginDiscovery::new(temp.path()).discover_report().unwrap();
        assert_eq!(report.plugins.len(), 1);
        assert_eq!(report.plugins[0].manifest.id, "healthy");
        assert!(
            report
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("missing $schema"))
        );
    }

    #[test]
    fn discover_finds_ts_poem_plugin_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join("ts-plugin");
        fs::create_dir_all(plugin_dir.join(".poem-plugin")).unwrap();
        fs::write(
            plugin_dir.join(".poem-plugin").join("plugin.json"),
            r#"{"name":"ts-plugin","description":"TS layout","version":"1.2.3"}"#,
        )
        .unwrap();
        fs::write(plugin_dir.join("index.js"), "// plugin entry").unwrap();

        let discovery = PluginDiscovery::new(dir.path());
        let plugins = discovery.discover().unwrap();
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].manifest.id, "ts-plugin");
        assert_eq!(plugins[0].manifest.entry, "index.js");
        assert_eq!(
            plugins[0].config_path,
            plugin_dir.join(".poem-plugin").join("plugin.json")
        );
        assert_eq!(plugins[0].config_format, ConfigFormat::Json);
    }

    #[test]
    fn discover_prefers_poem_manifest_over_legacy_root_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join("dual-plugin");
        fs::create_dir_all(plugin_dir.join(".poem-plugin")).unwrap();
        fs::write(
            plugin_dir.join(".poem-plugin").join("plugin.json"),
            r#"{"name":"poem-plugin","version":"1.0.0"}"#,
        )
        .unwrap();
        fs::write(
            plugin_dir.join("plugin.json"),
            r#"{"id":"legacy-plugin","version":"1.0.0","entry":"legacy.js"}"#,
        )
        .unwrap();
        fs::write(plugin_dir.join("index.js"), "// plugin entry").unwrap();

        let discovery = PluginDiscovery::new(dir.path());
        let plugins = discovery.discover().unwrap();
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].manifest.id, "poem-plugin");
        assert_eq!(
            plugins[0].config_path,
            plugin_dir.join(".poem-plugin").join("plugin.json")
        );
    }

    #[test]
    fn discover_falls_back_to_legacy_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join("claude-plugin");
        fs::create_dir_all(plugin_dir.join(".claude-plugin")).unwrap();
        fs::write(
            plugin_dir.join(".claude-plugin").join("plugin.json"),
            r#"{"name":"claude-plugin","version":"1.0.0"}"#,
        )
        .unwrap();
        fs::write(plugin_dir.join("index.js"), "// plugin entry").unwrap();

        let discovery = PluginDiscovery::new(dir.path());
        let plugins = discovery.discover().unwrap();
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].manifest.id, "claude-plugin");
        assert_eq!(
            plugins[0].config_path,
            plugin_dir.join(".claude-plugin").join("plugin.json")
        );
    }

    #[test]
    fn discover_returns_empty_for_missing_dir() {
        let discovery = PluginDiscovery::new("/nonexistent/path");
        let plugins = discovery.discover().unwrap();
        assert!(plugins.is_empty());
    }

    #[test]
    fn default_path_uses_poem_config_dir_plugins() {
        let _lock = ENV_LOCK.get_or_init(|| Mutex::new(())).lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _config = EnvGuard::set("POEM_CONFIG_DIR", dir.path());
        let _override = EnvGuard::remove("POEM_CODE_PLUGIN_CACHE_DIR");
        let _cowork = EnvGuard::remove("POEM_CODE_USE_COWORK_PLUGINS");

        let discovery = PluginDiscovery::with_default_path();
        assert_eq!(discovery.plugins_dir(), &dir.path().join("plugins"));
    }

    #[test]
    fn default_path_honors_plugin_cache_override() {
        let _lock = ENV_LOCK.get_or_init(|| Mutex::new(())).lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let override_dir = dir.path().join("custom-cache");
        let _config = EnvGuard::set("POEM_CONFIG_DIR", dir.path());
        let _override = EnvGuard::set("POEM_CODE_PLUGIN_CACHE_DIR", &override_dir);

        let discovery = PluginDiscovery::with_default_path();
        assert_eq!(discovery.plugins_dir(), &override_dir);
    }

    #[test]
    fn default_path_honors_cowork_plugins_flag() {
        let _lock = ENV_LOCK.get_or_init(|| Mutex::new(())).lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _config = EnvGuard::set("POEM_CONFIG_DIR", dir.path());
        let _override = EnvGuard::remove("POEM_CODE_PLUGIN_CACHE_DIR");
        let _cowork = EnvGuard::set_str("POEM_CODE_USE_COWORK_PLUGINS", "true");

        let discovery = PluginDiscovery::with_default_path();
        assert_eq!(discovery.plugins_dir(), &dir.path().join("cowork_plugins"));
    }

    #[test]
    fn discover_skips_dirs_without_config() {
        let dir = tempfile::tempdir().unwrap();
        let empty_dir = dir.path().join("empty-plugin");
        fs::create_dir_all(&empty_dir).unwrap();
        fs::write(empty_dir.join("readme.txt"), "no config").unwrap();

        let discovery = PluginDiscovery::new(dir.path());
        let plugins = discovery.discover().unwrap();
        assert!(plugins.is_empty());
    }

    #[test]
    fn discover_multiple_plugins_sorted() {
        let dir = tempfile::tempdir().unwrap();
        create_temp_plugin(
            dir.path(),
            "z-plugin",
            r#"id = "z-plugin"
version = "1.0.0"
entry = "index.js"
"#,
            "toml",
        )
        .unwrap();
        create_temp_plugin(
            dir.path(),
            "a-plugin",
            r#"id = "a-plugin"
version = "1.0.0"
entry = "index.js"
"#,
            "toml",
        )
        .unwrap();

        let discovery = PluginDiscovery::new(dir.path());
        let plugins = discovery.discover().unwrap();
        assert_eq!(plugins.len(), 2);
        assert_eq!(plugins[0].manifest.id, "a-plugin");
        assert_eq!(plugins[1].manifest.id, "z-plugin");
    }

    #[test]
    fn toml_manifest_with_dependencies() {
        let dir = tempfile::tempdir().unwrap();
        create_temp_plugin(
            dir.path(),
            "ext-plugin",
            r#"id = "ext-plugin"
version = "1.0.0"
entry = "index.js"
permissions = ["fs", "net"]

[dependencies]
core = "1.0.0"
"#,
            "toml",
        )
        .unwrap();

        let discovery = PluginDiscovery::new(dir.path());
        let plugins = discovery.discover().unwrap();
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].manifest.permissions, vec!["fs", "net"]);
        assert!(plugins[0].manifest.dependencies.contains_key("core"));
    }

    #[test]
    fn verify_integrity_entry_exists() {
        let dir = tempfile::tempdir().unwrap();
        create_temp_plugin(
            dir.path(),
            "valid-plugin",
            r#"id = "valid-plugin"
version = "1.0.0"
entry = "index.js"
"#,
            "toml",
        )
        .unwrap();

        let discovery = PluginDiscovery::new(dir.path());
        let plugins = discovery.discover().unwrap();
        assert!(verify_integrity(&plugins[0]).unwrap());
    }

    #[test]
    fn verify_integrity_entry_missing() {
        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join("bad-plugin");
        fs::create_dir_all(&plugin_dir).unwrap();
        fs::write(
            plugin_dir.join("plugin.toml"),
            r#"id = "bad-plugin"
version = "1.0.0"
entry = "missing.js"
"#,
        )
        .unwrap();
        // 不创建入口文件

        let discovery = PluginDiscovery::new(dir.path());
        let plugins = discovery.discover().unwrap();
        assert!(!verify_integrity(&plugins[0]).unwrap());
    }

    /// 校验不支持的配置格式返回错误。
    #[test]
    fn create_temp_plugin_rejects_unknown_format() {
        let dir = tempfile::tempdir().unwrap();
        let result = create_temp_plugin(dir.path(), "bad", "content", "yaml");
        assert_eq!(
            result.unwrap_err(),
            t_with_params("plugins.discovery.unsupportedFormat", &[("format", "yaml")])
        );
    }
}
