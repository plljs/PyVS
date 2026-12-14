//! Live disabledSkills membership checks; no configuration writes or context cycle.
use poem_i18n::t;
use std::{
    collections::BTreeSet,
    io::Read,
    path::{Path, PathBuf},
    sync::Mutex,
};

pub(super) struct SkillEnableGuard {
    files: Vec<(
        PathBuf,
        BTreeSet<String>,
        Vec<BTreeSet<String>>,
        poem_config::commands::ActivationRevisionSnapshot,
    )>,
    initially_disabled: BTreeSet<String>,
    invalidated: Mutex<BTreeSet<String>>,
}
fn names(value: Option<&serde_json::Value>) -> Result<BTreeSet<String>, String> {
    let Some(value) = value else {
        return Ok(BTreeSet::new());
    };
    let items = value
        .as_array()
        .ok_or_else(|| t("cli.skillEnableGuard.disabledSkillsNotArray"))?;
    if items.len() > 4096 {
        return Err(t("cli.skillEnableGuard.membershipBudget"));
    }
    items
        .iter()
        .map(|item| {
            let name = item
                .as_str()
                .ok_or_else(|| t("cli.skillEnableGuard.disabledSkillsNotStrings"))?;
            if name.len() > 2048 {
                return Err(t("cli.skillEnableGuard.nameBudget"));
            }
            Ok(name.trim().to_ascii_lowercase())
        })
        .filter(|name| !matches!(name, Ok(name) if name.is_empty()))
        .collect()
}
fn read(path: &Path) -> Result<BTreeSet<String>, String> {
    let bytes = || -> Result<Vec<u8>, String> {
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(b"{}".to_vec()),
            Err(_) => return Err(t("cli.skillEnableGuard.unableToRead")),
        };
        let mut result = Vec::new();
        file.take(4 * 1024 * 1024 + 1)
            .read_to_end(&mut result)
            .map_err(|_| t("cli.skillEnableGuard.unableToRead"))?;
        if result.len() > 4 * 1024 * 1024 {
            return Err(t("cli.skillEnableGuard.readBudget"));
        }
        Ok(result)
    };
    for _ in 0..3 {
        let first = bytes()?;
        let root: serde_json::Value =
            serde_json::from_slice(&first).map_err(|_| t("cli.skillEnableGuard.invalidJson"))?;
        if !root.is_object() {
            return Err(t("cli.skillEnableGuard.mustBeObject"));
        }
        let membership = names(root.get("disabledSkills"))?;
        if first == bytes()? {
            return Ok(membership);
        }
    }
    Err(t("cli.skillEnableGuard.changedDuringAuthorization"))
}
fn read_binding(
    path: &Path,
) -> Result<
    (
        BTreeSet<String>,
        poem_config::commands::ActivationRevisionSnapshot,
    ),
    String,
> {
    for _ in 0..3 {
        let revisions = poem_config::commands::read_activation_revision_snapshot(path)
            .map_err(|error| error.to_string())?;
        let membership = read(path)?;
        if revisions
            == poem_config::commands::read_activation_revision_snapshot(path)
                .map_err(|error| error.to_string())?
        {
            return Ok((membership, revisions));
        }
    }
    Err(t("cli.skillEnableGuard.revisionsChangedWhileReading"))
}
impl SkillEnableGuard {
    #[cfg(test)]
    pub(super) fn empty_fixture() -> Self {
        Self {
            files: vec![],
            initially_disabled: BTreeSet::new(),
            invalidated: Mutex::new(BTreeSet::new()),
        }
    }
    pub(super) fn capture(context: &crate::CliContext) -> Result<Self, String> {
        let mut paths: BTreeSet<_> = context
            .runtime_config
            .loaded_files
            .iter()
            .cloned()
            .collect();
        paths.extend(
            context
                .runtime_config
                .settings_sources
                .iter()
                .filter_map(|source| source.path.clone()),
        );
        for source in ["user", "project", "local"] {
            if let Ok(path) = crate::config::get_config_path_for_source(context, Some(source)) {
                paths.insert(path);
            }
        }
        paths.retain(|path| {
            !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
        });
        if paths.len() > 64 {
            return Err(t("cli.skillEnableGuard.tooManyFiles"));
        }
        let mut files = Vec::new();
        for path in paths {
            let (captured, revisions) = read_binding(&path)?;
            let loaded = context
                .runtime_config
                .settings_sources
                .iter()
                .filter(|source| source.path.as_ref() == Some(&path))
                .map(|source| names(source.config.legacy_extra.get("disabledSkills")))
                .collect::<Result<Vec<_>, _>>()?;
            files.push((path, captured, loaded, revisions));
        }
        Ok(Self {
            files,
            initially_disabled: names(
                context
                    .runtime_config
                    .project
                    .legacy_extra
                    .get("disabledSkills"),
            )?,
            invalidated: Mutex::new(BTreeSet::new()),
        })
    }
    pub(super) fn check(&self, name: &str) -> Result<(), String> {
        let name = name.trim().to_ascii_lowercase();
        let mut invalidated = self
            .invalidated
            .lock()
            .map_err(|_| t("cli.skillEnableGuard.authorityUnavailable"))?;
        if invalidated.contains(&name) {
            return Err(t("cli.skillEnableGuard.revoked"));
        }
        let result = (|| {
            if self.initially_disabled.contains(&name) {
                return Err(t("cli.skillEnableGuard.disabledInSession"));
            }
            for (path, captured, loaded, revisions) in &self.files {
                let expected = captured.contains(&name);
                if expected {
                    return Err(t("cli.skillEnableGuard.disabledInSettings"));
                }
                if loaded
                    .iter()
                    .any(|loaded| loaded.contains(&name) != expected)
                {
                    return Err(t("cli.skillEnableGuard.changedSinceLoad"));
                }
                let (membership, current) = read_binding(path)?;
                if membership.contains(&name) != expected
                    || revisions.token("disabledSkills", &name)
                        != current.token("disabledSkills", &name)
                {
                    return Err(t("cli.skillEnableGuard.changed"));
                }
            }
            Ok(())
        })();
        if result.is_err() {
            invalidated.insert(name);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(path: PathBuf) -> SkillEnableGuard {
        SkillEnableGuard {
            files: vec![(
                path.clone(),
                read(&path).unwrap(),
                vec![],
                poem_config::commands::read_activation_revision_snapshot(&path).unwrap(),
            )],
            initially_disabled: BTreeSet::new(),
            invalidated: Mutex::new(BTreeSet::new()),
        }
    }
    #[test]
    fn skill_disable_is_sticky_and_other_memberships_are_independent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, r#"{"disabledSkills":[]}"#).unwrap();
        let guard = fixture(path.clone());
        std::fs::write(&path, r#"{"disabledSkills":[" OTHER "]}"#).unwrap();
        guard.check("review").unwrap();
        std::fs::write(&path, r#"{"disabledSkills":[" REVIEW "]}"#).unwrap();
        assert!(guard.check("Review").is_err());
        assert!(
            fixture(path.clone()).check("Review").is_err(),
            "a newly captured disabled file cannot authorize a stale enabled context"
        );
        std::fs::write(&path, r#"{"disabledSkills":[]}"#).unwrap();
        assert!(guard.check("review").is_err());
        guard.check("another").unwrap();
    }
    #[test]
    fn missing_settings_are_read_only_and_new_overlay_revokes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing").join("settings.json");
        let guard = fixture(path.clone());
        guard.check("review").unwrap();
        assert!(!path.parent().unwrap().exists());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"disabledSkills":["review"]}"#).unwrap();
        assert!(guard.check("review").is_err());
    }
    #[test]
    fn unobserved_cooperative_disable_enable_aba_revokes_only_that_skill() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let write = |names| {
            poem_config::commands::mutate_json_config_atomic(&path, |root| {
                root.insert("disabledSkills".into(), names);
                Ok(())
            })
            .unwrap()
        };
        write(serde_json::json!([]));
        let guard = fixture(path.clone());
        write(serde_json::json!([" REVIEW "]));
        write(serde_json::json!([]));
        assert!(guard.check("review").is_err());
        guard.check("other").unwrap();
    }
}
