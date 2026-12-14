//! LOCAL skill archive lifecycle. Storage descriptors require a host download route.
use poem_i18n::{t, t_with_params};
use poem_memory::memos_skill_archive as archive;
use poem_memory::{
    memos::TextualMemoryItem, memos_media_fine::Embed, memos_scheduler::UserContext,
};
use serde_json::Value;
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
};
#[derive(Debug, Clone)]
pub struct StoredSkill {
    pub normalized_name: String,
    pub zip_path: PathBuf,
    pub download_path: String,
}
fn encoded_filename(value: &str) -> String {
    value
        .as_bytes()
        .iter()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"-_.~".contains(byte) {
                (*byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}
/// Mutable legacy name.zip objects cannot be safely fenced by an immutable
/// journal. Only UUID-suffixed archives can enter the recovered protocol.
pub(crate) fn immutable_legacy_filename(locator: &Value) -> bool {
    locator["filename"]
        .as_str()
        .and_then(|name| name.strip_suffix(".zip"))
        .and_then(|name| name.rsplit('.').next())
        .is_some_and(|suffix| suffix.len() == 32 && suffix.bytes().all(|b| b.is_ascii_hexdigit()))
}
impl StoredSkill {
    /// The caller must have installed a download route backed by this repository.
    pub fn url_for_serving_origin(&self, origin: &str) -> Result<String, String> {
        let base = reqwest::Url::parse(origin).map_err(|e| e.to_string())?;
        if !matches!(base.scheme(), "http" | "https")
            || base.host_str().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(t("cli.memosSkillFiles.invalidServingOrigin"));
        }
        Ok(format!(
            "{}{}",
            origin.trim_end_matches('/'),
            self.download_path
        ))
    }
}
#[derive(Debug, Clone)]
pub struct LocalRepository {
    temporary_root: PathBuf,
    local_root: PathBuf,
    scope: Option<(String, String)>,
}
pub fn scope_component(value: &str) -> Result<String, String> {
    if value.is_empty()
        || value.len() > 4096
        || value.trim().is_empty()
        || value.chars().any(char::is_control)
    {
        return Err(t("cli.memosSkillFiles.invalidNamespace"));
    }
    Ok(value
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}
pub fn decode_scope_component(value: &str) -> Result<String, String> {
    if value.is_empty()
        || value.len() > 8192
        || value.len() % 2 != 0
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(t("cli.memosSkillFiles.invalidNamespaceEncoding"));
    }
    let bytes = (0..value.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&value[i..i + 2], 16)
                .map_err(|_| t("cli.memosSkillFiles.invalidNamespace"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let decoded =
        String::from_utf8(bytes).map_err(|_| t("cli.memosSkillFiles.namespaceNotUtf8"))?;
    scope_component(&decoded)?;
    Ok(decoded)
}
fn reject_links(path: &Path) -> Result<(), String> {
    let mut part = PathBuf::new();
    for component in path.components() {
        if matches!(component, std::path::Component::ParentDir) {
            return Err(t("cli.memosSkillFiles.parentTraversal"));
        }
        part.push(component);
        if let Ok(meta) = std::fs::symlink_metadata(&part) {
            if meta.file_type().is_symlink() {
                return Err(t("cli.memosSkillFiles.storageSymlinks"));
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    return Err(t("cli.memosSkillFiles.storageReparsePoints"));
                }
            }
        }
    }
    Ok(())
}
fn root(path: &Path) -> Result<PathBuf, String> {
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(path)
    };
    reject_links(&absolute)?;
    std::fs::create_dir_all(&absolute).map_err(|e| e.to_string())?;
    absolute.canonicalize().map_err(|e| e.to_string())
}
fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    reject_links(path)?;
    let parent = path.parent().ok_or(t("cli.memosSkillFiles.fileNoParent"))?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    reject_links(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    file.write_all(bytes).map_err(|e| e.to_string())?;
    file.as_file().sync_all().map_err(|e| e.to_string())?;
    file.persist(path).map_err(|e| e.error.to_string())?;
    Ok(())
}
impl LocalRepository {
    /// Remove abandoned upload staging entries older than `older_than`.
    ///
    /// Uploads are published under `local_root`; staging is intentionally
    /// separate, so this sweep can never remove a published archive.  Only
    /// direct children of the configured staging root (or its user namespace)
    /// are considered and symlinks are rejected before any removal.
    pub fn cleanup_orphaned_temporary(
        &self,
        older_than: std::time::SystemTime,
    ) -> Result<usize, String> {
        fn sweep(root: &Path, older_than: std::time::SystemTime) -> Result<usize, String> {
            reject_links(root)?;
            if !root.exists() {
                return Ok(0);
            }
            let mut removed = 0;
            for entry in std::fs::read_dir(root).map_err(|e| e.to_string())? {
                let entry = entry.map_err(|e| e.to_string())?;
                let path = entry.path();
                reject_links(&path)?;
                let metadata = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
                if metadata.file_type().is_symlink() {
                    return Err(t("cli.memosSkillFiles.storageSymlinks"));
                }
                let modified = metadata.modified().unwrap_or(std::time::SystemTime::now());
                if modified >= older_than {
                    continue;
                }
                if metadata.is_dir() {
                    std::fs::remove_dir_all(&path).map_err(|e| e.to_string())?;
                } else {
                    std::fs::remove_file(&path).map_err(|e| e.to_string())?;
                }
                removed += 1;
            }
            Ok(removed)
        }

        if self.scope.is_some() {
            sweep(&self.temporary_root, older_than)
        } else {
            // Unscoped repositories have one directory per user.  Sweep each
            // namespace, but retain the namespace directories themselves.
            reject_links(&self.temporary_root)?;
            let mut removed = 0;
            if !self.temporary_root.exists() {
                return Ok(0);
            }
            for entry in std::fs::read_dir(&self.temporary_root).map_err(|e| e.to_string())? {
                let entry = entry.map_err(|e| e.to_string())?;
                let path = entry.path();
                reject_links(&path)?;
                if std::fs::symlink_metadata(&path)
                    .map_err(|e| e.to_string())?
                    .is_dir()
                {
                    removed += sweep(&path, older_than)?;
                }
            }
            Ok(removed)
        }
    }

    fn recovery_filename(&self, locator: &Value) -> Result<String, String> {
        let filename = locator["filename"]
            .as_str()
            .ok_or(t("cli.memosSkillFiles.recoveryFilenameMissing"))?;
        archive::safe_component(filename)?;
        if !filename.ends_with(".zip") || locator["publish_protocol"] != "sqlite-fenced-v1" {
            return Err(t("cli.memosSkillFiles.unsupportedRecoveryDescriptor"));
        }
        let path: PathBuf =
            serde_json::from_value(locator["zip_path"].clone()).map_err(|e| e.to_string())?;
        let expected_download = self
            .scope
            .as_ref()
            .map(|(_, suffix)| format!("/download/{suffix}/{}", encoded_filename(filename)))
            .unwrap_or_else(|| format!("/download/{}", encoded_filename(filename)));
        if path != self.local_root.join(filename)
            || locator["download_path"].as_str() != Some(expected_download.as_str())
        {
            return Err(t("cli.memosSkillFiles.recoveryOutsideRepository"));
        }
        reject_links(&path)?;
        Ok(filename.to_owned())
    }

    /// Retry immutable LOCAL orphan cleanup. Scope and references are checked
    /// again in the transaction before touching the filesystem.
    pub async fn recover_publications(
        &self,
        store: &poem_db::sqlite_async::SqliteMemoryStore,
        access: &poem_db::MemoryAccessContext,
        cube: &str,
        cutoff: i64,
    ) -> Result<usize, String> {
        let candidates = store
            .stale_skill_publications(access, cube, cutoff)
            .await
            .map_err(|e| e.to_string())?;
        let mut completed = 0;
        for (publication, mut locator) in candidates {
            if locator["publish_protocol"].is_null() {
                let previous = locator.clone();
                locator["publish_protocol"] = "sqlite-fenced-v1".into();
                // No filesystem operation is allowed before the complete old
                // path/download descriptor has been checked against this repo.
                if !immutable_legacy_filename(&locator) || self.recovery_filename(&locator).is_err()
                {
                    store
                        .defer_skill_publication_recovery(access, cube, &publication)
                        .await
                        .map_err(|e| e.to_string())?;
                    continue;
                }
                if !store
                    .upgrade_legacy_skill_publication(
                        access,
                        cube,
                        &publication,
                        "LOCAL",
                        &previous,
                    )
                    .await
                    .map_err(|e| e.to_string())?
                {
                    continue;
                }
            }
            let filename = match self.recovery_filename(&locator) {
                Ok(filename) => filename,
                Err(error) => {
                    tracing::warn!(%error,%publication,"{}", t("cli.log.skillRecoverySkippedDescriptor"));
                    store
                        .defer_skill_publication_recovery(access, cube, &publication)
                        .await
                        .map_err(|e| e.to_string())?;
                    continue;
                }
            };
            if !store
                .claim_stale_skill_publication_cleanup(access, cube, &publication, cutoff)
                .await
                .map_err(|e| e.to_string())?
            {
                store
                    .defer_skill_publication_recovery(access, cube, &publication)
                    .await
                    .map_err(|e| e.to_string())?;
                continue;
            }
            let repository = self.clone();
            match tokio::task::spawn_blocking(move || repository.delete(&filename)).await {
                Ok(Ok(_)) => {
                    if store
                        .finish_skill_publication(access, cube, &publication, false)
                        .await
                        .map_err(|e| e.to_string())?
                    {
                        completed += 1;
                    }
                }
                result => {
                    tracing::warn!(?result,%publication,"{}", t("cli.log.skillRecoveryDeletionDeferred"));
                    store
                        .defer_skill_publication_recovery(access, cube, &publication)
                        .await
                        .map_err(|e| e.to_string())?;
                }
            }
        }
        Ok(completed)
    }
    pub fn from_config(config: &Value) -> Result<Self, String> {
        let get = |key: &str| {
            config[key]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .ok_or_else(|| t_with_params("cli.memosSkillFiles.dirMissing", &[("key", key)]))
        };
        Ok(Self {
            temporary_root: root(&get("skills_local_tmp_dir")?)?,
            local_root: root(&get("skills_local_dir")?)?,
            scope: None,
        })
    }
    pub fn from_binding(
        binding: &crate::memos_reader_factory::ReaderBinding,
    ) -> Result<Self, String> {
        let value = binding
            .config
            .as_ref()
            .ok_or(t("cli.memosSkillFiles.readerConfigRequired"))?
            .to_value();
        Self::from_config(&value["config"]["skills_dir_config"])
    }
    /// Production namespaces are fixed by the authorized caller, never by skill metadata.
    pub fn scoped(
        binding: &crate::memos_reader_factory::ReaderBinding,
        workspace: &str,
        cube: &str,
        user: &str,
    ) -> Result<Self, String> {
        Self::scope_repository(Self::from_binding(binding)?, workspace, cube, user)
    }
    fn scope_repository(
        mut repository: Self,
        workspace: &str,
        cube: &str,
        user: &str,
    ) -> Result<Self, String> {
        let suffix = format!(
            "{}/{}/{}",
            scope_component(workspace)?,
            scope_component(cube)?,
            scope_component(user)?
        );
        repository.temporary_root = root(&repository.temporary_root.join(&suffix))?;
        repository.local_root = root(&repository.local_root.join(&suffix))?;
        repository.scope = Some((user.into(), suffix));
        Ok(repository)
    }
    /// Production publication never replaces a file referenced by older memory.
    /// Build privately and publish with no-clobber semantics on the same volume.
    pub fn publish_immutable(&self, skill: &Value, info: &Value) -> Result<StoredSkill, String> {
        self.publish_immutable_with_intent(skill, info, |_| Ok(()))
    }
    /// Persist a trusted descriptor before making the immutable ZIP visible.
    pub(crate) fn publish_immutable_with_intent(
        &self,
        skill: &Value,
        info: &Value,
        before_publish: impl FnOnce(&StoredSkill) -> Result<(), String>,
    ) -> Result<StoredSkill, String> {
        self.publish_immutable_with_commit(skill, info, before_publish, |file, stored| {
            file.persist_noclobber(&stored.zip_path)
                .map_err(|e| e.error.to_string())?;
            Ok(())
        })
    }
    pub(crate) fn publish_immutable_with_commit(
        &self,
        skill: &Value,
        info: &Value,
        before_publish: impl FnOnce(&StoredSkill) -> Result<(), String>,
        publish: impl FnOnce(tempfile::NamedTempFile, &StoredSkill) -> Result<(), String>,
    ) -> Result<StoredSkill, String> {
        let user = info["user_id"]
            .as_str()
            .ok_or(t("cli.memosSkillFiles.userMustBeText"))?;
        if self
            .scope
            .as_ref()
            .is_some_and(|(expected, _)| expected != user)
        {
            return Err(t("cli.memosSkillFiles.userNamespaceMismatch"));
        }
        if self.scope.is_none() {
            archive::safe_component(user)?;
        }
        let (name, files) = archive::render_files(skill)?;
        let bytes = archive::encode_zip(&name, &files)?;
        reject_links(&self.local_root)?;
        let filename = format!("{name}.{}.zip", uuid::Uuid::new_v4().simple());
        let zip_path = self.local_root.join(&filename);
        let mut file =
            tempfile::NamedTempFile::new_in(&self.local_root).map_err(|e| e.to_string())?;
        file.write_all(&bytes).map_err(|e| e.to_string())?;
        file.as_file().sync_all().map_err(|e| e.to_string())?;
        let download_filename = encoded_filename(&filename);
        let stored = StoredSkill {
            normalized_name: name,
            zip_path,
            download_path: self
                .scope
                .as_ref()
                .map(|(_, suffix)| format!("/download/{suffix}/{download_filename}"))
                .unwrap_or_else(|| format!("/download/{download_filename}")),
        };
        before_publish(&stored)?;
        publish(file, &stored)?;
        Ok(stored)
    }
    pub fn write_upload(&self, skill: &Value, info: &Value) -> Result<StoredSkill, String> {
        let user = info
            .get("user_id")
            .unwrap_or(&serde_json::json!("unknown"))
            .as_str()
            .ok_or(t("cli.memosSkillFiles.userMustBeText"))?
            .to_owned();
        if self
            .scope
            .as_ref()
            .is_some_and(|(expected, _)| expected != &user)
        {
            return Err(t("cli.memosSkillFiles.userNamespaceMismatch"));
        }
        if self.scope.is_none() {
            archive::safe_component(&user)?;
        }
        let (name, mut files) = archive::render_files(skill)?;
        let directory = if self.scope.is_some() {
            self.temporary_root.join(&name)
        } else {
            self.temporary_root.join(user).join(&name)
        };
        reject_links(&directory)?;
        std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
        for (path, text) in &files {
            write(&directory.join(path), text.as_bytes())?;
        }
        // Upstream reuses the skill directory, including prior files not overwritten.
        fn collect(
            root: &Path,
            path: &Path,
            files: &mut std::collections::BTreeMap<String, String>,
        ) -> Result<(), String> {
            for entry in std::fs::read_dir(path).map_err(|e| e.to_string())? {
                let entry = entry.map_err(|e| e.to_string())?;
                reject_links(&entry.path())?;
                if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
                    collect(root, &entry.path(), files)?;
                } else {
                    if files.len() >= archive::MAX_FILES {
                        return Err(t("cli.memosSkillFiles.tooManyFiles"));
                    }
                    let bytes = std::fs::read(entry.path()).map_err(|e| e.to_string())?;
                    if bytes.len() > archive::MAX_ARCHIVE {
                        return Err(t("cli.memosSkillFiles.fileTooLarge"));
                    }
                    let text = String::from_utf8(bytes)
                        .map_err(|_| t("cli.memosSkillFiles.fileNotUtf8"))?;
                    files.insert(
                        entry
                            .path()
                            .strip_prefix(root)
                            .map_err(|_| t("cli.memosSkillFiles.fileOutsideRoot"))?
                            .to_string_lossy()
                            .replace('\\', "/"),
                        text,
                    );
                }
            }
            Ok(())
        }
        collect(&directory, &directory, &mut files)?;
        let bytes = archive::encode_zip(&name, &files)?;
        let tmp_zip = directory.parent().unwrap().join(format!("{name}.zip"));
        write(&tmp_zip, &bytes)?;
        let filename = format!("{name}.zip");
        let zip_path = self.local_root.join(&filename);
        write(&zip_path, &bytes)?;
        let download_filename = encoded_filename(&filename);
        Ok(StoredSkill {
            normalized_name: name,
            zip_path,
            download_path: self
                .scope
                .as_ref()
                .map(|(_, suffix)| format!("/download/{suffix}/{download_filename}"))
                .unwrap_or_else(|| format!("/download/{download_filename}")),
        })
    }
    pub fn read_download(&self, filename: &str) -> Result<Vec<u8>, String> {
        archive::safe_component(filename)?;
        if !filename.ends_with(".zip") {
            return Err(t("cli.memosSkillFiles.downloadRequiresZip"));
        }
        let path = self.local_root.join(filename);
        reject_links(&path)?;
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        file.take(archive::MAX_ARCHIVE as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() > archive::MAX_ARCHIVE {
            return Err(t("cli.memosSkillFiles.archiveExceedsLimit"));
        }
        Ok(bytes)
    }
    /// Remove only this upload's staging directory/archive. Published ZIPs are
    /// retained. Resolve and check the exact targets before recursive removal.
    pub fn cleanup_temporary(&self, stored: &StoredSkill, info: &Value) -> Result<(), String> {
        archive::safe_component(&stored.normalized_name)?;
        let user = info
            .get("user_id")
            .unwrap_or(&serde_json::json!("unknown"))
            .as_str()
            .ok_or(t("cli.memosSkillFiles.userMustBeText"))?
            .to_owned();
        if self
            .scope
            .as_ref()
            .is_some_and(|(expected, _)| expected != &user)
        {
            return Err(t("cli.memosSkillFiles.cleanupUserMismatch"));
        }
        let parent = if self.scope.is_some() {
            self.temporary_root.clone()
        } else {
            archive::safe_component(&user)?;
            self.temporary_root.join(user)
        };
        reject_links(&parent)?;
        if !parent.exists() {
            return Ok(());
        }
        let parent = parent.canonicalize().map_err(|error| error.to_string())?;
        if !parent.starts_with(&self.temporary_root) {
            return Err(t("cli.memosSkillFiles.cleanupOutsideTemp"));
        }
        let directory = parent.join(&stored.normalized_name);
        let zip = parent.join(format!("{}.zip", stored.normalized_name));
        for path in [&directory, &zip] {
            reject_links(path)?;
            if path.exists() {
                let resolved = path.canonicalize().map_err(|error| error.to_string())?;
                if resolved.parent() != Some(parent.as_path()) {
                    return Err(t("cli.memosSkillFiles.cleanupEscapedStaging"));
                }
            }
        }
        if zip.exists() {
            std::fs::remove_file(&zip).map_err(|error| error.to_string())?;
        }
        if directory.exists() {
            std::fs::remove_dir_all(&directory).map_err(|error| error.to_string())?;
        }
        Ok(())
    }
    pub fn delete(&self, filename: &str) -> Result<bool, String> {
        archive::safe_component(filename)?;
        if !filename.ends_with(".zip") {
            return Err(t("cli.memosSkillFiles.deletionRequiresZip"));
        }
        let path = self.local_root.join(filename);
        reject_links(&path)?;
        match std::fs::remove_file(path) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.to_string()),
        }
    }
    pub fn update(
        &self,
        old_filename: &str,
        skill: &Value,
        info: &Value,
    ) -> Result<StoredSkill, String> {
        archive::safe_component(old_filename)?;
        if !old_filename.ends_with(".zip") {
            return Err(t("cli.memosSkillFiles.updateRequiresOldZip"));
        }
        let result = self.write_upload(skill, info)?;
        if result.zip_path.file_name().and_then(|v| v.to_str()) != Some(old_filename) {
            self.delete(old_filename)?;
        }
        Ok(result)
    }
}

/// Server/CLI maintenance uses a one-hour grace period for unfinished batches.
/// Expiry fences a delayed submitter rather than permitting a dangling URL.
pub const PUBLICATION_RECOVERY_GRACE_SECONDS: i64 = 3600;

pub async fn recover_publications_for_context(
    store: &poem_db::sqlite_async::SqliteMemoryStore,
    context: crate::CliContext,
    access: poem_db::MemoryAccessContext,
    cube: String,
    cutoff: i64,
) -> Result<usize, String> {
    if !context.allow_write {
        return Ok(0);
    }
    if access.workspace_id != crate::memory::memory_workspace_id(&context.workspace_root) {
        return Err(t("cli.memosSkillFiles.workspaceDiffers"));
    }
    if !store
        .memos_cube_access(&access, &cube)
        .await
        .map_err(|e| e.to_string())?
    {
        return Ok(0);
    }
    let mut completed = match recover_local_publications_for_context(
        store,
        context.clone(),
        access.clone(),
        cube.clone(),
        cutoff,
    )
    .await
    {
        Ok(count) => count,
        Err(error) => {
            tracing::warn!(%error,"{}", t("cli.log.localPublicationRecoveryDeferred"));
            0
        }
    };
    if store
        .stale_skill_publications_for_backend(&access, &cube, cutoff, "OSS")
        .await
        .map_err(|e| e.to_string())?
        .is_empty()
    {
        return Ok(completed);
    }
    let workspace = access.workspace_id.clone();
    let user = access
        .user_id
        .clone()
        .ok_or(t("cli.memosSkillFiles.ossRecoveryRequiresUser"))?;
    let repo_cube = cube.clone();
    let repository = tokio::task::spawn_blocking(move || {
        crate::memos_skill_oss::OssRepository::from_context_with_environment(
            &context,
            &workspace,
            &repo_cube,
            &user,
            &std::env::vars().collect(),
        )
        .map(std::sync::Arc::new)
    })
    .await
    .map_err(|e| e.to_string())??;
    completed += repository
        .recover_publications(store, &access, &cube, cutoff)
        .await?;
    Ok(completed)
}

pub async fn recover_local_publications_for_context(
    store: &poem_db::sqlite_async::SqliteMemoryStore,
    context: crate::CliContext,
    access: poem_db::MemoryAccessContext,
    cube: String,
    cutoff: i64,
) -> Result<usize, String> {
    if !context.allow_write {
        return Ok(0);
    }
    if access.workspace_id != crate::memory::memory_workspace_id(&context.workspace_root) {
        return Err(t("cli.memosSkillFiles.workspaceDiffers"));
    }
    if !store
        .memos_cube_access(&access, &cube)
        .await
        .map_err(|e| e.to_string())?
    {
        return Ok(0);
    }
    let reader_config = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryReader")
        .ok_or(t("cli.memosSkillFiles.readerConfigMissing"))?;
    let reader_value = reader_config["config"]["skills_dir_config"].clone();
    let workspace = access.workspace_id.clone();
    let user = access
        .user_id
        .clone()
        .ok_or(t("cli.memosSkillFiles.recoveryRequiresUser"))?;
    let repository_user = user.clone();
    let repo_cube = cube.clone();
    let repository = tokio::task::spawn_blocking(move || {
        let repository = LocalRepository::from_config(&reader_value)?;
        LocalRepository::scope_repository(repository, &workspace, &repo_cube, &repository_user)
    })
    .await
    .map_err(|e| e.to_string())??;
    let removed = tokio::task::spawn_blocking({
        let repository = repository.clone();
        move || {
            repository.cleanup_orphaned_temporary(
                std::time::SystemTime::now()
                    - std::time::Duration::from_secs(PUBLICATION_RECOVERY_GRACE_SECONDS as u64),
            )
        }
    })
    .await
    .map_err(|e| e.to_string())??;
    if removed != 0 {
        tracing::info!(removed, %cube, %user, "{}", t("cli.log.skillStagingRemoved"));
    }
    // Avoid constructing repositories or model bindings when no work exists.
    if store
        .stale_skill_publications(&access, &cube, cutoff)
        .await
        .map_err(|e| e.to_string())?
        .is_empty()
    {
        return Ok(0);
    }
    repository
        .recover_publications(store, &access, &cube, cutoff)
        .await
}
pub fn require_backend(backend: &str) -> Result<(), String> {
    match backend {
        "LOCAL" | "OSS" => Ok(()),
        _ => Err(t("cli.memosSkillFiles.unsupportedBackend")),
    }
}
pub fn uploaded_zip_url(items: &[TextualMemoryItem]) -> Option<String> {
    for item in items {
        for source in item.metadata["sources"].as_array().into_iter().flatten() {
            if let Some(url) = source["file_info"]["file_data"]
                .as_str()
                .filter(|v| v.starts_with("http://") || v.starts_with("https://"))
            {
                // Python's upload reader accepts signed/object-store URLs where
                // the archive suffix is followed by a query or fragment.  Use
                // the parsed path (rather than the raw URL) so those URLs are
                // treated exactly like a plain `skill.zip` URL.
                if reqwest::Url::parse(url).ok().is_some_and(|v| {
                    v.path_segments()
                        .and_then(|mut segments| segments.next_back())
                        .is_some_and(|name| name.to_ascii_lowercase().ends_with(".zip"))
                }) {
                    return Some(url.into());
                }
            }
        }
    }
    None
}
pub fn uploaded_file_ids(items: &[TextualMemoryItem]) -> Vec<String> {
    let mut ids = Vec::new();
    for item in items {
        for id in item.metadata["file_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .chain(
                item.metadata["sources"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|s| s["file_info"]["file_id"].as_str()),
            )
        {
            if !id.is_empty() && !ids.iter().any(|old| old == id) {
                ids.push(id.to_owned());
            }
        }
    }
    ids
}
pub fn process_upload_with_embedding(
    binding: &crate::memos_reader_factory::ReaderBinding,
    items: &[TextualMemoryItem],
    info: &Value,
    context: Option<&UserContext>,
    embed: &Embed<'_>,
) -> Result<Vec<TextualMemoryItem>, String> {
    let Some(url) = uploaded_zip_url(items) else {
        return Ok(Vec::new());
    };
    let guard = crate::runtime::model_api_network_guard(&binding.context);
    guard.check_url(&url).map_err(|e| e.to_string())?;
    let mut builder = reqwest::blocking::Client::builder()
        .timeout(binding.context.timeout)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy();
    if let Some(proxy) = guard.proxy_for(&url) {
        builder = builder.proxy(reqwest::Proxy::all(proxy).map_err(|e| e.to_string())?);
    }
    let response = builder
        .build()
        .map_err(|e| e.to_string())?
        .get(&url)
        .send()
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?;
    if response
        .content_length()
        .is_some_and(|s| s > archive::MAX_ARCHIVE as u64)
    {
        return Err(t("cli.memosSkillFiles.downloadExceedsLimit"));
    }
    let mut bytes = Vec::new();
    response
        .take(archive::MAX_ARCHIVE as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let mut skill = archive::parse_zip(&bytes, &uuid::Uuid::new_v4().to_string())?;
    skill["url"] = serde_json::json!(url);
    skill["skill_source"] = serde_json::json!("user_upload");
    let mut item = poem_memory::memos_skill_reader::create_item(
        &skill,
        info.as_object()
            .ok_or(t("cli.memosSkillFiles.uploadInfoNotObject"))?,
        &[],
        context,
        Some(embed),
    )?;
    let ids = uploaded_file_ids(items);
    if !ids.is_empty() {
        item.metadata["file_ids"] = serde_json::json!(ids);
        item.metadata["info"]
            .as_object_mut()
            .ok_or(t("cli.memosSkillFiles.itemInfoNotObject"))?
            .entry("file_id")
            .or_insert_with(|| serde_json::json!(ids[0]));
    }
    Ok(vec![item])
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[tokio::test]
    async fn recovery_reopens_orphans_retries_failed_deletion_and_preserves_owned_archives() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("recovery.sqlite");
        let store = poem_db::sqlite_async::SqliteMemoryStore::new(&path)
            .await
            .unwrap();
        let session = poem_protocol::SessionId::new("skill-recovery").unwrap();
        let access = poem_db::MemoryAccessContext::for_session(
            "workspace",
            &session,
            Some("alice".into()),
            None,
        );
        store.ensure_session(&session, temp.path()).await.unwrap();
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let repo = LocalRepository::from_config(&json!({"skills_local_tmp_dir":temp.path().join("tmp"),"skills_local_dir":temp.path().join("published")})).unwrap();
        let mut archives = Vec::new();
        let mut committed_memory = None;
        for mode in [
            "orphan",
            "retained",
            "committed",
            "retry",
            "legacy",
            "forged",
        ] {
            let stored = repo
                .publish_immutable(
                    &json!({"name":mode,"description":"test"}),
                    &json!({"user_id":"alice"}),
                )
                .unwrap();
            let mut entry = poem_db::MemoryEntry::new(
                session.clone(),
                poem_db::MemoryScope::Project,
                mode.into(),
                "generated".into(),
            )
            .with_ownership("workspace", Some("alice".into()), None);
            entry.metadata = json!({"memory_type":"SkillMemory","mem_cube_id":"cube","url":stored.download_path});
            let mut locator = json!({"zip_path":stored.zip_path,"download_path":stored.download_path,"filename":stored.zip_path.file_name().unwrap().to_str().unwrap(),"publish_protocol":"sqlite-fenced-v1"});
            if mode == "legacy" {
                locator.as_object_mut().unwrap().remove("publish_protocol");
            }
            if mode == "forged" {
                locator["zip_path"] = json!(temp.path().join("outside.zip"));
            }
            store
                .register_skill_publication(&access, "cube", &entry.id, mode, &locator)
                .await
                .unwrap();
            store
                .publish_skill_publication(&access, "cube", mode, || Ok(()))
                .await
                .unwrap();
            if mode == "retained" {
                store
                    .finish_skill_publication(&access, "cube", mode, true)
                    .await
                    .unwrap();
            }
            if mode == "committed" {
                committed_memory = Some(
                    store
                        .save_memories_in_cube(&access, "cube", vec![entry])
                        .await
                        .unwrap()
                        .remove(0),
                );
            }
            if mode == "retry" {
                std::fs::remove_file(&stored.zip_path).unwrap();
                std::fs::create_dir(&stored.zip_path).unwrap();
            }
            archives.push((mode, stored));
        }
        drop(store);
        let store = poem_db::sqlite_async::SqliteMemoryStore::new(&path)
            .await
            .unwrap();
        // Recent uncommitted archives are untouched by a normal grace cutoff.
        assert_eq!(
            repo.recover_publications(&store, &access, "cube", 0)
                .await
                .unwrap(),
            0
        );
        assert_eq!(
            repo.recover_publications(&store, &access, "cube", i64::MAX)
                .await
                .unwrap(),
            2
        );
        for (mode, stored) in &archives {
            assert_eq!(
                stored.zip_path.exists(),
                !matches!(*mode, "orphan" | "legacy")
            );
        }
        let retry = &archives
            .iter()
            .find(|(mode, _)| *mode == "retry")
            .unwrap()
            .1;
        std::fs::remove_dir(&retry.zip_path).unwrap();
        std::fs::write(&retry.zip_path, b"retry deletion").unwrap();
        // A cleaning record retries immediately, without another grace period.
        assert_eq!(
            repo.recover_publications(&store, &access, "cube", 0)
                .await
                .unwrap(),
            1
        );
        assert!(!retry.zip_path.exists());
        assert_eq!(
            repo.recover_publications(&store, &access, "cube", i64::MAX)
                .await
                .unwrap(),
            0
        );
        assert!(
            archives
                .iter()
                .filter(|(mode, _)| matches!(*mode, "retained" | "committed" | "forged"))
                .all(|(_, stored)| stored.zip_path.is_file())
        );
        let mut replacement = committed_memory.unwrap();
        replacement.metadata["url"] = "/download/replacement.zip".into();
        store
            .save_memories_in_cube(&access, "cube", vec![replacement.clone()])
            .await
            .unwrap();
        assert_eq!(
            repo.recover_publications(&store, &access, "cube", i64::MAX)
                .await
                .unwrap(),
            1
        );
        assert!(
            !archives
                .iter()
                .find(|(mode, _)| *mode == "committed")
                .unwrap()
                .1
                .zip_path
                .exists()
        );
        replacement.value = "replacement remains editable".into();
        store
            .save_memories_in_cube(&access, "cube", vec![replacement])
            .await
            .unwrap();
    }
    #[test]
    fn rejected_publication_intent_never_exposes_archive() {
        let temp = tempfile::tempdir().unwrap();
        let repo = LocalRepository::from_config(&json!({"skills_local_tmp_dir":temp.path().join("tmp"),"skills_local_dir":temp.path().join("published")})).unwrap();
        let result = repo.publish_immutable_with_intent(
            &json!({"name":"Tea","description":"new"}),
            &json!({"user_id":"alice"}),
            |stored| {
                assert!(!stored.zip_path.exists());
                Err("journal unavailable".into())
            },
        );
        assert_eq!(result.unwrap_err(), "journal unavailable");
        assert_eq!(std::fs::read_dir(&repo.local_root).unwrap().count(), 0);
    }
    #[test]
    fn immutable_publication_preserves_old_archive_and_isolates_replacements() {
        let temp = tempfile::tempdir().unwrap();
        let repo = LocalRepository::from_config(&json!({"skills_local_tmp_dir":temp.path().join("tmp"),"skills_local_dir":temp.path().join("published")})).unwrap();
        let info = json!({"user_id":"alice"});
        let first = repo
            .publish_immutable(&json!({"name":"Tea","description":"old"}), &info)
            .unwrap();
        let filename = |stored: &StoredSkill| {
            stored
                .zip_path
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned()
        };
        let old_bytes = repo.read_download(&filename(&first)).unwrap();
        let second = repo
            .publish_immutable(&json!({"name":"Tea","description":"new"}), &info)
            .unwrap();
        assert_ne!(first.zip_path, second.zip_path);
        assert_eq!(repo.read_download(&filename(&first)).unwrap(), old_bytes);
        assert_eq!(
            archive::parse_zip(&repo.read_download(&filename(&second)).unwrap(), "fallback")
                .unwrap()["description"],
            "new"
        );
        // Compensation for a failed new-memory commit cannot delete the old ZIP.
        repo.delete(&filename(&second)).unwrap();
        assert_eq!(repo.read_download(&filename(&first)).unwrap(), old_bytes);
        assert_eq!(std::fs::read_dir(&repo.local_root).unwrap().count(), 1);
    }
    #[test]
    fn cleanup_removes_only_the_uploaded_staging_files_and_keeps_published_zip() {
        let temp = tempfile::tempdir().unwrap();
        let repo=LocalRepository::from_config(&json!({"skills_local_tmp_dir":temp.path().join("tmp"),"skills_local_dir":temp.path().join("published")})).unwrap();
        let info = json!({"user_id":"alice"});
        let stored = repo
            .write_upload(&json!({"name":"Test Skill","description":"test"}), &info)
            .unwrap();
        let published = repo.read_download("test_skill.zip").unwrap();
        let sibling = repo.temporary_root.join("alice").join("sibling");
        std::fs::create_dir_all(&sibling).unwrap();
        std::fs::write(sibling.join("keep.txt"), b"keep").unwrap();
        repo.cleanup_temporary(&stored, &info).unwrap();
        assert!(!repo.temporary_root.join("alice/test_skill").exists());
        assert!(!repo.temporary_root.join("alice/test_skill.zip").exists());
        assert!(sibling.join("keep.txt").exists());
        assert_eq!(repo.read_download("test_skill.zip").unwrap(), published);
        let mut forged = stored.clone();
        forged.normalized_name = "../sibling".into();
        assert!(repo.cleanup_temporary(&forged, &info).is_err());
        assert!(sibling.join("keep.txt").exists());
        repo.cleanup_temporary(&stored, &info).unwrap();
    }

    #[test]
    fn orphaned_staging_sweep_never_removes_published_archives() {
        let temp = tempfile::tempdir().unwrap();
        let repo = LocalRepository::from_config(&json!({
            "skills_local_tmp_dir": temp.path().join("tmp"),
            "skills_local_dir": temp.path().join("published")
        }))
        .unwrap();
        let info = json!({"user_id":"alice"});
        let published = repo
            .publish_immutable(&json!({"name":"Kept","description":"ok"}), &info)
            .unwrap();
        let stale = repo.temporary_root.join("alice").join("abandoned");
        std::fs::create_dir_all(&stale).unwrap();
        std::fs::write(stale.join("partial.zip"), b"partial").unwrap();
        let old = std::time::SystemTime::now() + std::time::Duration::from_secs(1);
        assert_eq!(repo.cleanup_orphaned_temporary(old).unwrap(), 1);
        assert!(!stale.exists());
        assert!(published.zip_path.exists());
    }
    #[test]
    fn local_real_zip_create_replace_rename_read_delete() {
        let temp = tempfile::tempdir().unwrap();
        let repo=LocalRepository::from_config(&json!({"skills_local_tmp_dir":temp.path().join("tmp"),"skills_local_dir":temp.path().join("published")})).unwrap();
        let info = json!({"user_id":"alice"});
        let skill = json!({"name":"Tea Plan","description":"first description","trigger":"brew","scripts":{"prepare":"print('tea')"},"others":{"guide.md":"guide"}});
        let stored = repo.write_upload(&skill, &info).unwrap();
        assert!(stored.zip_path.is_file());
        assert_eq!(stored.download_path, "/download/tea_plan.zip");
        assert_eq!(
            stored
                .url_for_serving_origin("http://localhost:8000")
                .unwrap(),
            "http://localhost:8000/download/tea_plan.zip"
        );
        let bytes = repo.read_download("tea_plan.zip").unwrap();
        let entries = archive::read_entries(&bytes).unwrap();
        assert!(
            entries
                .iter()
                .any(|(name, _)| name == "tea_plan/scripts/prepare.py")
        );
        assert!(
            entries
                .iter()
                .any(|(name, _)| name == "tea_plan/reference/guide.md")
        );
        assert_eq!(
            archive::parse_zip(&bytes, "fallback").unwrap()["description"],
            "first description"
        );
        let replaced = repo
            .update(
                "tea_plan.zip",
                &json!({"name":"Tea Plan","description":"second description"}),
                &info,
            )
            .unwrap();
        assert_eq!(replaced.zip_path, stored.zip_path);
        let parsed =
            archive::parse_zip(&repo.read_download("tea_plan.zip").unwrap(), "fallback").unwrap();
        assert_eq!(parsed["description"], "second description");
        assert_eq!(parsed["scripts"]["prepare.py"], "print('tea')");
        repo.update(
            "tea_plan.zip",
            &json!({"name":"New Name","description":"renamed"}),
            &info,
        )
        .unwrap();
        assert!(!stored.zip_path.exists());
        assert!(repo.read_download("new_name.zip").is_ok());
        assert!(repo.delete("new_name.zip").unwrap());
        assert!(!repo.delete("new_name.zip").unwrap());
        assert!(repo.read_download("../escape.zip").is_err());
        assert!(repo.delete("../escape.zip").is_err());
        assert!(
            repo.write_upload(&skill, &json!({"user_id":"../outside"}))
                .is_err()
        );
        assert!(require_backend("OSS").is_ok());
        assert!(require_backend("UNKNOWN").is_err());
    }
    #[test]
    fn unsafe_config_parent_path_is_rejected_before_creation() {
        let temp = tempfile::tempdir().unwrap();
        assert!(LocalRepository::from_config(&json!({"skills_local_tmp_dir":temp.path().join("../escape"),"skills_local_dir":temp.path().join("safe")})).is_err());
    }
    #[test]
    fn actual_http_uploaded_zip_preserves_file_ids_and_embedding_identity() {
        use std::net::TcpListener;
        let(name,files)=archive::render_files(&json!({"name":"Upload Test","description":"description to embed","trigger":"use this skill"})).unwrap();
        let bytes = archive::encode_zip(&name, &files).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut chunk = [0; 1024];
            while !request.windows(4).any(|s| s == b"\r\n\r\n") {
                let size = socket.read(&mut chunk).unwrap();
                if size == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..size]);
            }
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",bytes.len()).unwrap();
            socket.write_all(&bytes).unwrap();
            String::from_utf8(request).unwrap()
        });
        let url = format!("http://{address}/upload.ZIP?sig=fixture");
        let mut context =
            crate::CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        context.runtime_config.project.sandbox = None;
        context.timeout = std::time::Duration::from_secs(3);
        let binding = crate::memos_reader_factory::bind_fast_multimodal(&context).unwrap();
        let mut raw = TextualMemoryItem::new("file");
        raw.metadata = json!({"file_ids":["file-a","file-a",""],"sources":[{"type":"file","file_info":{"file_data":url,"file_id":"file-b"}}]});
        let result = process_upload_with_embedding(
            &binding,
            &[raw],
            &json!({"user_id":"alice","session_id":"s","file_id":"trusted"}),
            None,
            &|text| {
                assert_eq!(text, "description to embed");
                Ok((
                    vec![1., 2.],
                    Some(json!({"model":"actual-model","version":"v1"})),
                ))
            },
        )
        .unwrap();
        assert!(
            server
                .join()
                .unwrap()
                .starts_with("GET /upload.ZIP?sig=fixture")
        );
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].metadata["skill_source"], "user_upload");
        assert_eq!(result[0].metadata["file_ids"], json!(["file-a", "file-b"]));
        assert_eq!(result[0].metadata["info"]["file_id"], "trusted");
        assert_eq!(
            result[0].metadata["embedding_identity"]["model"],
            "actual-model"
        );
        assert_eq!(result[0].metadata["url"], url);
    }
}
