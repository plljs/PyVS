//! 权限设置的来源感知持久化。
//!
//! 权限更新通常由合并后的运行时配置产生。本模块在写入时保留设置来源，
//! 使调用方不会意外地将项目规则写入用户设置（反之亦然）。

use crate::commands::{
    persist_additional_directories, persist_permission_default_mode,
    persist_permission_rule_for_behavior, remove_permission_rule_for_behavior,
    replace_permission_rule_sets, replace_permission_rules_for_behavior,
};
use crate::loader::{
    local_settings_file_path, project_settings_file_path, user_settings_file_path,
};
use crate::schema::{ConfigError, ResolvedConfig, ResolvedSettingSourceKind, SettingSource};
use std::path::{Path, PathBuf};

/// 单个设置来源的完整规范权限规则数组。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PermissionRuleSet {
    pub allow: Vec<String>,
    pub deny: Vec<String>,
    pub ask: Vec<String>,
}

impl PermissionRuleSet {
    pub fn new(allow: Vec<String>, deny: Vec<String>, ask: Vec<String>) -> Self {
        Self { allow, deny, ask }
    }

    /// 规范化空白、移除空值并稳定去重。
    pub fn normalized(mut self) -> Self {
        fn normalize(values: &mut Vec<String>) {
            let mut seen = std::collections::HashSet::new();
            values.retain_mut(|value| {
                *value = value.trim().to_string();
                !value.is_empty() && seen.insert(value.clone())
            });
        }
        normalize(&mut self.allow);
        normalize(&mut self.deny);
        normalize(&mut self.ask);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PermissionSettingsSource {
    UserSettings,
    ProjectSettings,
    LocalSettings,
}

impl PermissionSettingsSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UserSettings => "userSettings",
            Self::ProjectSettings => "projectSettings",
            Self::LocalSettings => "localSettings",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "userSettings" | "user" => Some(Self::UserSettings),
            "projectSettings" | "project" => Some(Self::ProjectSettings),
            "localSettings" | "local" => Some(Self::LocalSettings),
            _ => None,
        }
    }
}

impl From<PermissionSettingsSource> for ResolvedSettingSourceKind {
    fn from(source: PermissionSettingsSource) -> Self {
        match source {
            PermissionSettingsSource::UserSettings => Self::UserSettings,
            PermissionSettingsSource::ProjectSettings => Self::ProjectSettings,
            PermissionSettingsSource::LocalSettings => Self::LocalSettings,
        }
    }
}

/// 可写的权限设置来源及其磁盘位置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionSettingsTarget {
    pub source: PermissionSettingsSource,
    pub path: PathBuf,
}

impl PermissionSettingsTarget {
    pub fn new(source: PermissionSettingsSource, path: impl Into<PathBuf>) -> Self {
        Self {
            source,
            path: path.into(),
        }
    }
}

/// 来源感知权限持久化的中央入口。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionPersistence {
    target: PermissionSettingsTarget,
}

impl PermissionPersistence {
    pub fn new(target: PermissionSettingsTarget) -> Self {
        Self { target }
    }

    pub fn source(&self) -> PermissionSettingsSource {
        self.target.source
    }
    pub fn path(&self) -> &Path {
        &self.target.path
    }
    pub fn target(&self) -> &PermissionSettingsTarget {
        &self.target
    }

    /// 从已解析的配置中选择可写来源。
    pub fn from_resolved(
        config: &ResolvedConfig,
        source: PermissionSettingsSource,
    ) -> Option<Self> {
        let setting_source = match source {
            PermissionSettingsSource::UserSettings => SettingSource::User,
            PermissionSettingsSource::ProjectSettings => SettingSource::Project,
            PermissionSettingsSource::LocalSettings => SettingSource::Local,
        };
        if !SettingSource::is_allowed(config.setting_source_filter.as_deref(), setting_source) {
            return None;
        }
        let workspace_root = config.workspace_root.as_deref();
        let canonical_project_path = workspace_root.map(project_settings_file_path);
        let canonical_local_path = workspace_root.map(local_settings_file_path);
        let kind: ResolvedSettingSourceKind = source.into();
        if let Some(path) = config
            .settings_sources
            .iter()
            .filter(|entry| entry.source == kind)
            .filter_map(|entry| entry.path.as_ref())
            .find(|path| is_json_settings_path(path))
            .filter(|path| match source {
                PermissionSettingsSource::UserSettings => true,
                PermissionSettingsSource::ProjectSettings => canonical_project_path
                    .as_deref()
                    .is_none_or(|expected| paths_equivalent(path, expected)),
                PermissionSettingsSource::LocalSettings => canonical_local_path
                    .as_deref()
                    .is_none_or(|expected| paths_equivalent(path, expected)),
            })
            .cloned()
        {
            return Some(Self::new(PermissionSettingsTarget::new(source, path)));
        }

        // `.poemrc.json` is the legacy project configuration and remains a
        // supported project permission destination when no dedicated
        // `.poem/settings.json` source was loaded. Restrict this compatibility
        // path to the exact legacy filename so unrelated loaded JSON files
        // cannot become accidental permission stores.
        if source == PermissionSettingsSource::ProjectSettings
            && let Some(path) = config.loaded_files.iter().find(|path| {
                if path.file_name().and_then(|name| name.to_str()) != Some(".poemrc.json") {
                    return false;
                }
                canonical_project_path
                    .as_deref()
                    .is_none_or(|settings_path| {
                        settings_path
                            .parent()
                            .and_then(Path::parent)
                            .is_some_and(|root| paths_equivalent(path, &root.join(".poemrc.json")))
                    })
            })
        {
            return Some(Self::new(PermissionSettingsTarget::new(
                source,
                path.clone(),
            )));
        }

        // A settings source is optional at read time but writable at update time.
        // Resolve its canonical destination even before the file exists so the first
        // GUI/TUI permission save creates the correct layer instead of failing or
        // falling back to an unrelated loaded file.
        let path = match source {
            PermissionSettingsSource::UserSettings => user_settings_file_path(),
            PermissionSettingsSource::ProjectSettings => canonical_project_path?,
            PermissionSettingsSource::LocalSettings => canonical_local_path?,
        };
        Some(Self::new(PermissionSettingsTarget::new(source, path)))
    }

    pub fn persist_rule(&self, rule: &str, behavior: &str) -> Result<(), ConfigError> {
        self.validate_json_target()?;
        persist_permission_rule_for_behavior(&self.target.path, rule, behavior).map(|_| ())
    }

    pub fn remove_rule(&self, rule: &str, behavior: &str) -> Result<(), ConfigError> {
        self.validate_json_target()?;
        remove_permission_rule_for_behavior(&self.target.path, rule, behavior).map(|_| ())
    }

    pub fn replace_rules(&self, rules: &[String], behavior: &str) -> Result<(), ConfigError> {
        self.validate_json_target()?;
        replace_permission_rules_for_behavior(&self.target.path, rules, behavior).map(|_| ())
    }

    pub fn replace_rule_set(&self, rules: PermissionRuleSet) -> Result<(), ConfigError> {
        self.validate_json_target()?;
        let rules = rules.normalized();
        replace_permission_rule_sets(&self.target.path, &rules.allow, &rules.deny, &rules.ask)
            .map(|_| ())
    }

    pub fn persist_default_mode(&self, mode: &str) -> Result<(), ConfigError> {
        self.validate_json_target()?;
        persist_permission_default_mode(&self.target.path, mode).map(|_| ())
    }

    pub fn update_directories(&self, directories: &[String], add: bool) -> Result<(), ConfigError> {
        self.validate_json_target()?;
        persist_additional_directories(&self.target.path, directories, add).map(|_| ())
    }

    fn validate_json_target(&self) -> Result<(), ConfigError> {
        if is_json_settings_path(&self.target.path) {
            return Ok(());
        }
        Err(ConfigError::InvalidField {
            field: "permission settings source".to_string(),
            reason: format!(
                "{} is not a writable JSON settings file",
                self.target.path.display()
            ),
        })
    }
}

fn is_json_settings_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
}

fn paths_equivalent(left: &Path, right: &Path) -> bool {
    let absolutize = |path: &Path| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(path))
                .unwrap_or_else(|_| path.to_path_buf())
        }
    };
    let left = std::fs::canonicalize(left).unwrap_or_else(|_| absolutize(left));
    let right = std::fs::canonicalize(right).unwrap_or_else(|_| absolutize(right));
    if cfg!(windows) {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    } else {
        left == right
    }
}

/// 从已解析的配置中解析来源目标。
pub fn permission_persistence_for_source(
    config: &ResolvedConfig,
    source: PermissionSettingsSource,
) -> Option<PermissionPersistence> {
    PermissionPersistence::from_resolved(config, source)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{ProjectConfig, ResolvedSettingsSource};

    #[test]
    fn source_round_trip_and_aliases() {
        for source in [
            PermissionSettingsSource::UserSettings,
            PermissionSettingsSource::ProjectSettings,
            PermissionSettingsSource::LocalSettings,
        ] {
            assert_eq!(
                PermissionSettingsSource::parse(source.as_str()),
                Some(source)
            );
        }
        assert_eq!(
            PermissionSettingsSource::parse("local"),
            Some(PermissionSettingsSource::LocalSettings)
        );
        assert_eq!(PermissionSettingsSource::parse("managed"), None);
    }

    #[test]
    fn resolves_existing_json_source_and_creates_missing_source_from_workspace() {
        let workspace = PathBuf::from("workspace");
        let project_path = workspace.join(".poem").join("settings.json");
        let config = ResolvedConfig::new_with_sources(
            ProjectConfig::default(),
            vec![],
            vec![
                ResolvedSettingsSource::new(
                    ResolvedSettingSourceKind::ProjectSettings,
                    ProjectConfig::default(),
                    Some(project_path.clone()),
                ),
                ResolvedSettingsSource::new(
                    ResolvedSettingSourceKind::LocalSettings,
                    ProjectConfig::default(),
                    None,
                ),
            ],
        )
        .with_workspace_root(&workspace);
        let target = PermissionPersistence::from_resolved(
            &config,
            PermissionSettingsSource::ProjectSettings,
        )
        .unwrap();
        assert_eq!(target.path(), project_path);
        let local =
            PermissionPersistence::from_resolved(&config, PermissionSettingsSource::LocalSettings);
        assert_eq!(
            local.unwrap().path(),
            workspace.join(".poem").join("settings.local.json")
        );
    }

    #[test]
    fn stale_project_and_local_sources_never_escape_the_resolved_workspace() {
        let workspace = PathBuf::from("active-workspace");
        let stale_workspace = PathBuf::from("stale-workspace");
        let config = ResolvedConfig::new_with_sources(
            ProjectConfig::default(),
            vec![stale_workspace.join(".poemrc.json")],
            vec![
                ResolvedSettingsSource::new(
                    ResolvedSettingSourceKind::ProjectSettings,
                    ProjectConfig::default(),
                    Some(stale_workspace.join(".poem").join("settings.json")),
                ),
                ResolvedSettingsSource::new(
                    ResolvedSettingSourceKind::LocalSettings,
                    ProjectConfig::default(),
                    Some(stale_workspace.join(".poem").join("settings.local.json")),
                ),
            ],
        )
        .with_workspace_root(&workspace);

        let project = PermissionPersistence::from_resolved(
            &config,
            PermissionSettingsSource::ProjectSettings,
        )
        .unwrap();
        let local =
            PermissionPersistence::from_resolved(&config, PermissionSettingsSource::LocalSettings)
                .unwrap();

        assert_eq!(
            project.path(),
            workspace.join(".poem").join("settings.json")
        );
        assert_eq!(
            local.path(),
            workspace.join(".poem").join("settings.local.json")
        );
    }

    #[test]
    fn missing_workspace_fails_closed_for_new_project_and_local_targets() {
        let config = ResolvedConfig::new_with_sources(ProjectConfig::default(), vec![], vec![]);

        assert!(
            PermissionPersistence::from_resolved(
                &config,
                PermissionSettingsSource::ProjectSettings
            )
            .is_none()
        );
        assert!(
            PermissionPersistence::from_resolved(&config, PermissionSettingsSource::LocalSettings)
                .is_none()
        );
    }

    #[test]
    fn project_security_toml_is_read_only_for_json_permission_persistence() {
        let workspace = PathBuf::from("workspace");
        let security_path = workspace.join(".poem").join("security.config.toml");
        let config = ResolvedConfig::new_with_sources(
            ProjectConfig::default(),
            vec![security_path.clone()],
            vec![ResolvedSettingsSource::new(
                ResolvedSettingSourceKind::ProjectSettings,
                ProjectConfig::default(),
                Some(security_path),
            )],
        )
        .with_workspace_root(&workspace);

        let target = PermissionPersistence::from_resolved(
            &config,
            PermissionSettingsSource::ProjectSettings,
        )
        .unwrap();

        assert_eq!(target.path(), workspace.join(".poem").join("settings.json"));
    }

    #[test]
    fn explicit_non_json_target_fails_before_writing() {
        let persistence = PermissionPersistence::new(PermissionSettingsTarget::new(
            PermissionSettingsSource::ProjectSettings,
            "security.config.toml",
        ));

        let error = persistence.persist_rule("Read", "allow").unwrap_err();
        assert!(
            error
                .to_string()
                .contains("not a writable JSON settings file")
        );
    }
}
