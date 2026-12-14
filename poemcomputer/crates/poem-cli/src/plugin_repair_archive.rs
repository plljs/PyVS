//! Private evidence staging and explicit keep-current handoff. Staging changes
//! no original state. Completion retains verified original bytes privately,
//! removes transaction names and releases only the matching completed fence;
//! package files, installed index and settings are never rolled back here.
#[path = "plugin_repair_approvals.rs"]
mod approvals;
#[cfg(test)]
#[path = "plugin_repair_schema_tests.rs"]
mod schema_tests;
use crate::{
    plugin::index_revision,
    plugin_legacy_repair as preview,
    plugin_repair_fence::{self, Fence},
};
use poem_i18n::t;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};
type Result<T> = std::result::Result<T, String>;
const MAX_STAGE: u64 = 40 * 1024 * 1024;
const MAX_ARCHIVES: u64 = 256 * 1024 * 1024;
const MAX_METADATA: u64 = 64 * 1024;
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn encode(value: &impl Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|_| "repair_evidence_serialization_failed".into())
}
fn write_json_bounded(
    value: &impl Serialize,
    limit: usize,
    destination: &mut impl Write,
) -> Result<()> {
    struct Budget<'a, W> {
        destination: &'a mut W,
        remaining: usize,
    }
    impl<W: Write> Write for Budget<'_, W> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > self.remaining {
                return Err(std::io::Error::other(t(
                    "cli.pluginRepairArchive.budgetExceeded",
                )));
            }
            self.destination.write_all(bytes)?;
            self.remaining -= bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.destination.flush()
        }
    }
    serde_json::to_writer(
        Budget {
            destination,
            remaining: limit,
        },
        value,
    )
    .map_err(|_| "repair_evidence_encoding_budget_exceeded".into())
}
fn encode_bounded(value: &impl Serialize, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    write_json_bounded(value, limit, &mut bytes)?;
    Ok(bytes)
}
fn encoded_hash_bounded(value: &impl Serialize, limit: usize) -> Result<String> {
    struct HashWriter(Sha256);
    impl Write for HashWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = HashWriter(Sha256::new());
    write_json_bounded(value, limit, &mut writer)?;
    Ok(format!("{:x}", writer.0.finalize()))
}
fn checked(path: &Path) -> Result<PathBuf> {
    preview::checked(path).map_err(str::to_owned)
}
fn read(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let path = checked(path)?;
    if !fs::metadata(&path)
        .map_err(|_| "repair_evidence_unavailable")?
        .is_file()
    {
        return Err("repair_evidence_not_regular".into());
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|_| "repair_evidence_unavailable")?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "repair_evidence_read_failed")?;
    if bytes.len() as u64 > limit {
        return Err("repair_evidence_budget_exceeded".into());
    }
    Ok(bytes)
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct ArchiveManifest {
    version: u32,
    repair_id: String,
    store_id: String,
    workspace_id: String,
    review_token: String,
    pub index_snapshot: index_revision::Snapshot,
    settings_present: bool,
    files: BTreeMap<String, FileEvidence>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileEvidence {
    sha256: String,
    bytes: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsEvidence {
    path: PathBuf,
    snapshots: BTreeMap<String, poem_config::commands::PluginSettingSnapshot>,
}

/// Logical retained bytes, not allocated disk space. No symlinks are followed
/// and interrupted stages count against the same quota as finished archives.
fn archive_usage(directory: &Path) -> Result<u64> {
    checked(directory)?;
    if !directory.exists() {
        return Ok(0);
    }
    let mut pending = vec![(directory.to_path_buf(), 0)];
    let mut count = 0usize;
    let mut bytes = 0u64;
    while let Some((directory, depth)) = pending.pop() {
        if depth > 4 {
            return Err("repair_archive_depth_exceeded".into());
        }
        for item in fs::read_dir(&directory).map_err(|_| "repair_archive_unreadable")? {
            count += 1;
            if count > 8192 {
                return Err("repair_archive_entry_budget_exceeded".into());
            }
            let path = checked(&item.map_err(|_| "repair_archive_unreadable")?.path())?;
            let metadata = fs::metadata(&path).map_err(|_| "repair_archive_unreadable")?;
            if metadata.is_dir() {
                pending.push((path, depth + 1));
            } else if metadata.is_file() {
                bytes = bytes
                    .checked_add(metadata.len())
                    .ok_or("repair_archive_budget_exceeded")?;
            } else {
                return Err("repair_archive_not_regular".into());
            }
            if bytes > MAX_ARCHIVES {
                return Err("repair_archive_budget_exceeded".into());
            }
        }
    }
    Ok(bytes)
}
fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    checked(path)?;
    let mut file =
        poem_config::private_file::create_new(path).map_err(|_| "repair_archive_create_failed")?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|_| "repair_archive_flush_failed".into())
}

/// Caller owns the store lock throughout staging and subsequent fence handoff.
/// A stale review fails before creating a directory. Later failures preserve the
/// partial private archive and all original journals for explicit inspection.
pub(crate) fn stage_with_held_lock(
    root: &Path,
    workspace: &Path,
    settings_path: Option<&Path>,
    review_token: &str,
    held_lock: &File,
) -> Result<Fence> {
    let root = checked(root)?;
    plugin_repair_fence::ensure_clear(&root)?;
    let report = preview::preview_with_held_lock(&root, workspace, settings_path, held_lock);
    if !report.current_state_consistent || report.review_token.as_deref() != Some(review_token) {
        return Err("repair_preview_changed_or_not_ready".into());
    }
    let mut files = BTreeMap::<String, Vec<u8>>::new();
    let mut journals = BTreeMap::new();
    let mut remaining = 32 * 1024 * 1024u64;
    for record in &report.records {
        let bytes = read(
            &root.join(".transactions").join(&record.journal_id),
            remaining,
        )?;
        remaining -= bytes.len() as u64;
        if hash(&bytes) != record.journal_sha256 {
            return Err("repair_journal_changed".into());
        }
        journals.insert(record.journal_id.clone(), record.journal_sha256.clone());
        files.insert(format!("journals/{}", record.journal_id), bytes);
    }
    let index = index_revision::capture(&root)?;
    if Some(hash(&encode(&index.state)?)) != report.index_revision {
        return Err("repair_index_changed".into());
    }
    if let Some(bytes) = index.bytes {
        files.insert("index.json".into(), bytes);
    }
    let ids = report
        .records
        .iter()
        .flat_map(|record| record.settings_revisions.keys().cloned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    if ids.len() > 128 {
        return Err("repair_settings_budget_exceeded".into());
    }
    if !ids.is_empty() {
        let path = checked(settings_path.ok_or("repair_settings_context_missing")?)?;
        let values = poem_config::commands::read_plugin_setting_snapshots(&path, &ids)
            .map_err(|_| "repair_settings_unavailable")?;
        let snapshots = ids.into_iter().zip(values).collect::<BTreeMap<_, _>>();
        for record in &report.records {
            for (id, expected) in &record.settings_revisions {
                if hash(&encode(
                    snapshots.get(id).ok_or("repair_settings_changed")?,
                )?) != *expected
                {
                    return Err("repair_settings_changed".into());
                }
            }
        }
        let bytes = encode(&SettingsEvidence { path, snapshots })?;
        if bytes.len() > 4 * 1024 * 1024 {
            return Err("repair_settings_budget_exceeded".into());
        }
        files.insert("settings.json".into(), bytes);
    }
    files.insert("preview.json".into(), encode(&report)?);
    let mut fence = Fence::prepare(
        &root,
        workspace,
        review_token.into(),
        "0".repeat(64),
        journals,
    )?;
    let manifest = ArchiveManifest {
        version: 1,
        repair_id: fence.repair_id.clone(),
        store_id: fence.store_id.clone(),
        workspace_id: fence.workspace_id.clone(),
        review_token: fence.review_token.clone(),
        index_snapshot: index.state,
        settings_present: files.contains_key("settings.json"),
        files: files
            .iter()
            .map(|(name, bytes)| {
                (
                    name.clone(),
                    FileEvidence {
                        sha256: hash(bytes),
                        bytes: bytes.len() as u64,
                    },
                )
            })
            .collect(),
    };
    let manifest_bytes = encode(&manifest)?;
    if manifest_bytes.len() as u64 > MAX_METADATA {
        return Err("repair_archive_manifest_budget_exceeded".into());
    }
    let total = files
        .values()
        .try_fold(manifest_bytes.len() as u64, |total, bytes| {
            total.checked_add(bytes.len() as u64)
        })
        .ok_or("repair_archive_budget_exceeded")?;
    if total > MAX_STAGE {
        return Err("repair_stage_budget_exceeded".into());
    }
    let archives = root.join(".repair-evidence");
    if archive_usage(&archives)?
        .checked_add(total)
        .is_none_or(|total| total > MAX_ARCHIVES)
    {
        return Err("repair_archive_budget_exceeded".into());
    }
    if !archives.exists() {
        fs::create_dir(&archives).map_err(|_| "repair_archive_create_failed")?;
    }
    checked(&archives)?;
    let destination = fence.evidence_directory(&root);
    fs::create_dir(&destination).map_err(|_| "repair_archive_create_failed")?;
    checked(&destination)?;
    fs::create_dir(destination.join("journals")).map_err(|_| "repair_archive_create_failed")?;
    for (name, bytes) in &files {
        write_new(&destination.join(name), bytes)?;
    }
    write_new(&destination.join("manifest.json"), &manifest_bytes)?;
    fence.evidence_manifest_sha256 = hash(&manifest_bytes);
    verify(&root, workspace, settings_path, &fence)?;
    let after = preview::preview_with_held_lock(&root, workspace, settings_path, held_lock);
    if !after.current_state_consistent || after.review_token.as_deref() != Some(review_token) {
        return Err("repair_context_changed_while_archiving".into());
    }
    Ok(fence)
}

/// Revalidate fixed filenames, identities, contents and the stored review
/// digest. This is evidence verification, not permission to finalize repair.
pub(crate) fn verify(
    root: &Path,
    workspace: &Path,
    settings_path: Option<&Path>,
    fence: &Fence,
) -> Result<ArchiveManifest> {
    fence.validate(root, workspace)?;
    let directory = checked(&fence.evidence_directory(root))?;
    // Approval generations never replace original evidence or release a fence.
    approvals::verify_chain(&directory, fence)?;
    let bytes = read(&directory.join("manifest.json"), MAX_METADATA)?;
    if hash(&bytes) != fence.evidence_manifest_sha256 {
        return Err("repair_archive_manifest_changed".into());
    }
    let manifest: ArchiveManifest =
        serde_json::from_slice(&bytes).map_err(|_| "repair_archive_manifest_invalid")?;
    if manifest.version != 1
        || manifest.repair_id != fence.repair_id
        || manifest.store_id != fence.store_id
        || manifest.workspace_id != fence.workspace_id
        || manifest.review_token != fence.review_token
        || !index_revision::valid(&manifest.index_snapshot, true)
    {
        return Err("repair_archive_binding_invalid".into());
    }
    let mut allowed = fence
        .journals
        .keys()
        .map(|name| format!("journals/{name}"))
        .collect::<BTreeSet<_>>();
    allowed.insert("preview.json".into());
    if manifest.index_snapshot.digest.is_some() {
        allowed.insert("index.json".into());
    }
    if manifest.settings_present {
        allowed.insert("settings.json".into());
    }
    if manifest.files.keys().cloned().collect::<BTreeSet<_>>() != allowed {
        return Err("repair_archive_inventory_invalid".into());
    }
    let mut total = bytes.len() as u64;
    for (name, evidence) in &manifest.files {
        total = total
            .checked_add(evidence.bytes)
            .ok_or("repair_archive_budget_exceeded")?;
        if total > MAX_STAGE {
            return Err("repair_archive_budget_exceeded".into());
        }
        let bytes = read(&directory.join(name), evidence.bytes)?;
        if bytes.len() as u64 != evidence.bytes || hash(&bytes) != evidence.sha256 {
            return Err("repair_archive_file_changed".into());
        }
        if let Some(journal) = name.strip_prefix("journals/") {
            if fence.journals.get(journal) != Some(&evidence.sha256) {
                return Err("repair_archive_journal_binding_invalid".into());
            }
        }
    }
    if manifest.index_snapshot.digest.as_ref()
        != manifest.files.get("index.json").map(|file| &file.sha256)
    {
        return Err("repair_archive_index_binding_invalid".into());
    }
    let mut report: preview::RepairPreview =
        serde_json::from_slice(&read(&directory.join("preview.json"), MAX_STAGE)?)
            .map_err(|_| "repair_archive_preview_invalid")?;
    if !report.current_state_consistent
        || report.review_token.take().as_deref() != Some(fence.review_token.as_str())
        || hash(&encode(&report)?) != fence.review_token
        || report.store_id.as_ref() != Some(&fence.store_id)
        || report.workspace_id.as_ref() != Some(&fence.workspace_id)
        || report.index_revision != Some(hash(&encode(&manifest.index_snapshot)?))
    {
        return Err("repair_archive_review_binding_invalid".into());
    }
    let expected_context = settings_path
        .map(|path| checked(path).map(|path| hash(path.as_os_str().as_encoded_bytes())))
        .transpose()?;
    if report.settings_context_id != expected_context {
        return Err("repair_archive_settings_context_changed".into());
    }
    if report
        .records
        .iter()
        .map(|record| (record.journal_id.clone(), record.journal_sha256.clone()))
        .collect::<BTreeMap<_, _>>()
        != fence.journals
    {
        return Err("repair_archive_journal_binding_invalid".into());
    }
    if manifest.settings_present {
        let evidence: SettingsEvidence =
            serde_json::from_slice(&read(&directory.join("settings.json"), 4 * 1024 * 1024)?)
                .map_err(|_| "repair_archive_settings_invalid")?;
        let expected = checked(settings_path.ok_or("repair_settings_context_missing")?)?;
        if !preview::lexically_same(&evidence.path, &expected).map_err(str::to_owned)?
            || checked(&evidence.path)? != expected
            || report.settings_context_id != Some(hash(expected.as_os_str().as_encoded_bytes()))
            || evidence.snapshots.len() > 128
        {
            return Err("repair_archive_settings_binding_invalid".into());
        }
        let ids = report
            .records
            .iter()
            .flat_map(|r| r.settings_revisions.keys().cloned())
            .collect::<BTreeSet<_>>();
        if evidence.snapshots.keys().cloned().collect::<BTreeSet<_>>() != ids {
            return Err("repair_archive_settings_binding_invalid".into());
        }
        for record in &report.records {
            for (id, expected) in &record.settings_revisions {
                if hash(&encode(
                    evidence
                        .snapshots
                        .get(id)
                        .ok_or("repair_archive_settings_binding_invalid")?,
                )?) != *expected
                {
                    return Err("repair_archive_settings_binding_invalid".into());
                }
            }
        }
    } else if report
        .records
        .iter()
        .any(|record| !record.settings_revisions.is_empty())
    {
        return Err("repair_archive_settings_missing".into());
    }
    Ok(manifest)
}

/// Read-only resume gate. Archived journals are inputs to the same validator;
/// they are never restored to .transactions or treated as index ownership.
pub(crate) fn verify_current_with_held_lock(
    root: &Path,
    workspace: &Path,
    settings_path: Option<&Path>,
    fence: &Fence,
    held_lock: &File,
) -> Result<preview::RepairPreview> {
    if approvals::head(&fence.evidence_directory(root), fence)?.0 != 0 {
        return Err("repair_requires_latest_approval".into());
    }
    let report = preview_current_with_held_lock(root, workspace, settings_path, fence, held_lock)?;
    if report.review_token.as_ref() != Some(&fence.review_token) {
        return Err("repair_current_state_changed".into());
    }
    Ok(report)
}

/// A fresh consistent state may be reviewed without adopting it as approved.
/// Original evidence, journal membership and fence identity remain mandatory.
fn preview_current_with_held_lock(
    root: &Path,
    workspace: &Path,
    settings_path: Option<&Path>,
    fence: &Fence,
    held_lock: &File,
) -> Result<preview::RepairPreview> {
    if plugin_repair_fence::inspect(root, workspace)?.as_ref() != Some(fence) {
        return Err("repair_fence_changed".into());
    }
    let manifest = verify(root, workspace, settings_path, fence)?;
    let mut records = BTreeMap::new();
    let mut remaining = 32 * 1024 * 1024u64;
    for name in fence.journals.keys() {
        let bytes = read(
            &fence.evidence_directory(root).join("journals").join(name),
            remaining,
        )?;
        remaining -= bytes.len() as u64;
        records.insert(name.clone(), bytes);
    }
    let directory = checked(&root.join(".transactions"))?;
    if directory.exists() {
        for (count, item) in fs::read_dir(directory)
            .map_err(|_| "repair_journal_directory_unreadable")?
            .enumerate()
        {
            if count >= 256 {
                return Err("repair_journal_scan_budget_exceeded".into());
            }
            let path = checked(
                &item
                    .map_err(|_| "repair_journal_directory_unreadable")?
                    .path(),
            )?;
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or("repair_journal_name_invalid")?;
            let expected = fence
                .journals
                .get(name)
                .ok_or("unexpected_repair_journal")?;
            let length = manifest
                .files
                .get(&format!("journals/{name}"))
                .ok_or("repair_archive_inventory_invalid")?
                .bytes;
            if hash(&read(&path, length)?) != *expected {
                return Err("repair_original_journal_changed".into());
            }
        }
    }
    let report = preview::preview_archived_with_held_lock(
        root,
        workspace,
        settings_path,
        held_lock,
        fence,
        &records,
    );
    if !report.current_state_consistent || report.review_token.is_none() {
        return Err("repair_current_state_inconsistent".into());
    }
    verify(root, workspace, settings_path, fence)?;
    if plugin_repair_fence::inspect(root, workspace)?.as_ref() != Some(fence) {
        return Err("repair_fence_changed".into());
    }
    Ok(report)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReapprovalReview {
    pub generation: u32,
    pub management_token: String,
    pub previous_review_token: String,
    pub changed_areas: Vec<String>,
    pub resuming_approved: bool,
    pub preview: preview::RepairPreview,
}

fn changed_areas(
    previous: &preview::RepairPreview,
    current: &preview::RepairPreview,
) -> Result<Vec<String>> {
    let mut changes = Vec::new();
    if previous.index_revision != current.index_revision {
        changes.push("installed_index".into());
    }
    if previous.dependency_revision != current.dependency_revision {
        changes.push("dependencies".into());
    }
    let settings = |report: &preview::RepairPreview| {
        encode(
            &report
                .records
                .iter()
                .map(|r| (&r.journal_id, &r.settings_revisions, &r.settings_membership))
                .collect::<Vec<_>>(),
        )
    };
    if settings(previous)? != settings(current)? {
        changes.push("plugin_settings".into());
    }
    let packages = |report: &preview::RepairPreview| {
        encode(
            &report
                .records
                .iter()
                .map(|r| (&r.journal_id, &r.packages))
                .collect::<Vec<_>>(),
        )
    };
    if packages(previous)? != packages(current)? {
        changes.push("plugin_files".into());
    }
    Ok(changes)
}

/// Native management review. A fresh state gets a token bound to its parent;
/// an unchanged approved state resumes that generation. Neither token grants
/// completion under v1; management submits it with explicit renewed confirmation.
pub(crate) fn reapproval_review_with_held_lock(
    root: &Path,
    workspace: &Path,
    settings_path: Option<&Path>,
    fence: &Fence,
    held_lock: &File,
) -> Result<ReapprovalReview> {
    let report = preview_current_with_held_lock(root, workspace, settings_path, fence, held_lock)?;
    let (generation, parent) = approvals::head(&fence.evidence_directory(root), fence)?;
    let current_value =
        serde_json::to_value(&report).map_err(|_| "repair_evidence_serialization_failed")?;
    let chain = approvals::verify_chain(&fence.evidence_directory(root), fence)?;
    if let Some(latest) = chain.last() {
        if latest.preview == current_value {
            return Ok(ReapprovalReview {
                generation: latest.generation,
                management_token: latest.management_token(fence)?,
                previous_review_token: fence.review_token.clone(),
                changed_areas: Vec::new(),
                resuming_approved: true,
                preview: report,
            });
        }
    }
    let previous: preview::RepairPreview = if let Some(latest) = chain.last() {
        serde_json::from_value(latest.preview.clone())
            .map_err(|_| "repair_approval_preview_invalid")?
    } else {
        serde_json::from_slice(&read(
            &fence.evidence_directory(root).join("preview.json"),
            MAX_STAGE,
        )?)
        .map_err(|_| "repair_archive_preview_invalid")?
    };
    let changes = changed_areas(&previous, &report)?;
    if generation >= 32 {
        return Err("repair_approval_generation_limit".into());
    }
    let management_token = approvals::management_token(
        fence,
        generation + 1,
        &parent,
        &serde_json::to_value(&report).map_err(|_| "repair_evidence_serialization_failed")?,
    )?;
    Ok(ReapprovalReview {
        generation: generation + 1,
        management_token,
        previous_review_token: previous
            .review_token
            .unwrap_or_else(|| fence.review_token.clone()),
        changed_areas: changes,
        resuming_approved: false,
        preview: report,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Completion {
    version: u32,
    pub repair_id: String,
    review_token: String,
    evidence_manifest_sha256: String,
    fence_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    approval_generation: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    approval_sha256: Option<String>,
}
fn completion_for(fence: &Fence) -> Result<Completion> {
    Ok(Completion {
        version: 1,
        repair_id: fence.repair_id.clone(),
        review_token: fence.review_token.clone(),
        evidence_manifest_sha256: fence.evidence_manifest_sha256.clone(),
        fence_sha256: hash(&encode(fence)?),
        approval_generation: None,
        approval_sha256: None,
    })
}
fn existing_completion(path: &Path, expected: &Completion) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err("repair_completion_unavailable".into()),
        Ok(_) => {}
    }
    let record: Completion = serde_json::from_slice(&read(path, MAX_METADATA)?)
        .map_err(|_| "repair_completion_invalid")?;
    if &record != expected {
        return Err("repair_completion_binding_invalid".into());
    }
    Ok(true)
}
/// Historical acknowledgement under the caller's store lock. It never clears
/// current journals or a fence and never adopts an archive as current state.
pub(crate) fn completed_for_review_with_held_lock(
    root: &Path,
    workspace: &Path,
    settings_path: Option<&Path>,
    review_token: &str,
    held_lock: &File,
) -> Result<Option<Fence>> {
    plugin_repair_fence::ensure_clear(root)?;
    let archives = checked(&root.join(".repair-evidence"))?;
    if !archives.exists() {
        return Ok(None);
    }
    let mut found = None;
    for (count, item) in fs::read_dir(&archives)
        .map_err(|_| "repair_history_unreadable")?
        .enumerate()
    {
        if count >= 128 {
            return Err("repair_history_scan_budget_exceeded".into());
        }
        let item = item.map_err(|_| "repair_history_unreadable")?;
        let name = item.file_name().to_string_lossy().into_owned();
        if uuid::Uuid::parse_str(&name).is_err() {
            continue;
        }
        let directory = checked(&item.path())?;
        if !directory.is_dir() {
            continue;
        }
        let completion_path = directory.join("completed.json");
        let completion = match fs::symlink_metadata(&completion_path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return Err("repair_history_unreadable".into()),
            Ok(_) => Some(
                serde_json::from_slice::<Completion>(&read(&completion_path, MAX_METADATA)?)
                    .map_err(|_| "repair_completion_invalid")?,
            ),
        };
        if completion.is_none() && !checked(&directory.join("approvals"))?.exists() {
            continue;
        }
        let bytes = read(&directory.join("manifest.json"), MAX_METADATA)?;
        let manifest: ArchiveManifest =
            serde_json::from_slice(&bytes).map_err(|_| "repair_archive_manifest_invalid")?;
        if manifest.repair_id != name {
            return Err("repair_archive_binding_invalid".into());
        }
        let fence = Fence {
            version: 1,
            repair_id: manifest.repair_id.clone(),
            store_id: manifest.store_id.clone(),
            workspace_id: manifest.workspace_id.clone(),
            review_token: manifest.review_token.clone(),
            evidence_manifest_sha256: hash(&bytes),
            journals: manifest
                .files
                .iter()
                .filter_map(|(name, file)| {
                    name.strip_prefix("journals/")
                        .map(|name| (name.to_owned(), file.sha256.clone()))
                })
                .collect(),
        };
        let chain = approvals::verify_chain(&directory, &fence)?;
        let matches = if let Some(latest) = chain.last() {
            latest.management_token(&fence)? == review_token
        } else {
            completion
                .as_ref()
                .is_some_and(|c| c.review_token == review_token)
        };
        if !matches {
            continue;
        }
        fence.validate(root, workspace)?;
        verify(root, workspace, settings_path, &fence)?;
        if let Some(latest) = chain.last() {
            if latest.management_token(&fence)? != review_token {
                continue;
            }
            let path = directory.join(format!("completed-{:04}.json", latest.generation));
            match fs::symlink_metadata(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return Err("repair_history_unreadable".into()),
                Ok(_) => {}
            }
            complete_reapproved_with_guards(
                root,
                workspace,
                settings_path,
                &fence,
                review_token,
                held_lock,
                None,
            )?;
        } else {
            let Some(completion) = completion else {
                continue;
            };
            if completion.review_token != review_token {
                continue;
            }
            if completion_for(&fence)? != completion {
                return Err("repair_completion_binding_invalid".into());
            }
        }
        if found.is_some() {
            return Err("repair_history_review_ambiguous".into());
        }
        found = Some(fence);
    }
    plugin_repair_fence::ensure_clear(root)?;
    Ok(found)
}
fn publish_completion(root: &Path, path: &Path, record: &Completion) -> Result<()> {
    if existing_completion(path, record)? {
        return Ok(());
    }
    let bytes = encode(record)?;
    if bytes.len() as u64 > MAX_METADATA
        || archive_usage(&root.join(".repair-evidence"))?
            .checked_add(bytes.len() as u64)
            .is_none_or(|bytes| bytes > MAX_ARCHIVES)
    {
        return Err("repair_archive_budget_exceeded".into());
    }
    let stage = path.with_file_name(format!(".completion-stage-{}", uuid::Uuid::new_v4()));
    write_new(&stage, &bytes)?;
    fs::hard_link(&stage, path).map_err(|_| "repair_completion_publish_failed")?;
    let _ = fs::remove_file(stage);
    Ok(())
}
#[cfg(test)]
fn checkpoint(root: &Path, point: &str) {
    if std::env::var("POEM_REPAIR_TEST_POINT").ok().as_deref() == Some(point)
        && std::env::var_os("POEM_REPAIR_TEST_ROOT")
            .and_then(|root| checked(Path::new(&root)).ok())
            .as_deref()
            == Some(root)
    {
        std::process::exit(86);
    }
}
#[cfg(not(test))]
fn checkpoint(_: &Path, _: &str) {}

/// Explicit keep-current handoff. Original bytes remain in the verified private
/// archive; no package, index or setting is rolled back. There is no automatic
/// caller. Native management must check write authority and user confirmation.
pub(crate) fn complete_with_held_lock(
    root: &Path,
    workspace: &Path,
    settings_path: Option<&Path>,
    fence: &Fence,
    review_token: &str,
    held_lock: &File,
) -> Result<Completion> {
    complete_with_guards(
        root,
        workspace,
        settings_path,
        fence,
        review_token,
        held_lock,
        None,
    )
}
pub(crate) fn complete_with_guards(
    root: &Path,
    workspace: &Path,
    settings_path: Option<&Path>,
    fence: &Fence,
    review_token: &str,
    held_lock: &File,
    settings_guard: Option<&poem_config::commands::PluginSettingsBatchGuard>,
) -> Result<Completion> {
    let root = checked(root)?;
    fence.validate(&root, workspace)?;
    if approvals::head(&fence.evidence_directory(&root), fence)?.0 != 0 {
        return Err("repair_requires_latest_approval".into());
    }
    if review_token != fence.review_token {
        return Err("repair_confirmation_changed".into());
    }
    let expected = completion_for(fence)?;
    let completion_path = fence.evidence_directory(&root).join("completed.json");
    match plugin_repair_fence::inspect(&root, workspace)? {
        None => {
            // Historical acknowledgement only: never touch a later store state.
            verify(&root, workspace, settings_path, fence)?;
            if existing_completion(&completion_path, &expected)? {
                return Ok(expected);
            }
            return Err("repair_fence_missing".into());
        }
        Some(current) if current != *fence => return Err("repair_fence_changed".into()),
        Some(_) => {}
    }
    let manifest = verify(&root, workspace, settings_path, fence)?;
    let _settings_guard = if manifest.settings_present {
        let archived: SettingsEvidence = serde_json::from_slice(&read(
            &fence.evidence_directory(&root).join("settings.json"),
            4 * 1024 * 1024,
        )?)
        .map_err(|_| "repair_archive_settings_invalid")?;
        let ids = archived.snapshots.keys().cloned().collect::<Vec<_>>();
        if let Some(guard) = settings_guard {
            if checked(guard.path())? != checked(&archived.path)?
                || guard
                    .snapshots()
                    .map_err(|_| "repair_settings_unavailable")?
                    != archived.snapshots
            {
                return Err("repair_settings_changed".into());
            }
            None
        } else {
            let guard = poem_config::commands::PluginSettingsBatchGuard::lock(&archived.path, &ids)
                .map_err(|_| "repair_settings_lock_unavailable")?;
            if guard
                .snapshots()
                .map_err(|_| "repair_settings_unavailable")?
                != archived.snapshots
            {
                return Err("repair_settings_changed".into());
            }
            Some(guard)
        }
    } else {
        if settings_guard.is_some() {
            return Err("repair_settings_guard_mismatch".into());
        }
        None
    };
    finish_handoff(
        &root,
        workspace,
        settings_path,
        fence,
        held_lock,
        &manifest,
        &expected,
        &completion_path,
        &fence.review_token,
    )
}

fn verify_live_review(
    root: &Path,
    workspace: &Path,
    settings_path: Option<&Path>,
    fence: &Fence,
    held_lock: &File,
    expected_token: &str,
) -> Result<()> {
    let report = preview_current_with_held_lock(root, workspace, settings_path, fence, held_lock)?;
    if report.review_token.as_deref() != Some(expected_token) {
        return Err("repair_current_state_changed".into());
    }
    Ok(())
}

/// Continue only the latest immutable approval. A completed generation is
/// acknowledged read-only when the fence is gone; it cannot touch later work.
fn complete_reapproved_with_guards(
    root: &Path,
    workspace: &Path,
    settings_path: Option<&Path>,
    fence: &Fence,
    management_token: &str,
    held_lock: &File,
    settings_guard: Option<&poem_config::commands::PluginSettingsBatchGuard>,
) -> Result<Completion> {
    let manifest = verify(root, workspace, settings_path, fence)?;
    let directory = fence.evidence_directory(root);
    let chain = approvals::verify_chain(&directory, fence)?;
    let approved = chain.last().ok_or("repair_approval_missing")?;
    if approved.management_token(fence)? != management_token {
        return Err("repair_confirmation_changed".into());
    }
    let (generation, head) = approvals::head(&directory, fence)?;
    let mut report: preview::RepairPreview = serde_json::from_value(approved.preview.clone())
        .map_err(|_| "repair_approval_preview_invalid")?;
    let token = report
        .review_token
        .take()
        .ok_or("repair_approval_preview_invalid")?;
    if !report.current_state_consistent
        || hash(&encode(&report)?) != token
        || report.store_id.as_ref() != Some(&fence.store_id)
        || report.workspace_id.as_ref() != Some(&fence.workspace_id)
        || report
            .records
            .iter()
            .map(|r| (r.journal_id.clone(), r.journal_sha256.clone()))
            .collect::<BTreeMap<_, _>>()
            != fence.journals
    {
        return Err("repair_approval_preview_binding_invalid".into());
    }
    let expected_context = settings_path
        .map(|p| checked(p).map(|p| hash(p.as_os_str().as_encoded_bytes())))
        .transpose()?;
    if report.settings_context_id != expected_context {
        return Err("repair_approval_settings_context_changed".into());
    }
    let archived: Option<SettingsEvidence> = approved
        .settings
        .clone()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| "repair_approval_settings_invalid")?;
    let ids = report
        .records
        .iter()
        .flat_map(|r| r.settings_revisions.keys().cloned())
        .collect::<BTreeSet<_>>();
    if archived
        .as_ref()
        .map(|s| s.snapshots.keys().cloned().collect::<BTreeSet<_>>())
        .unwrap_or_default()
        != ids
    {
        return Err("repair_approval_settings_binding_invalid".into());
    }
    if let Some(settings) = &archived {
        if checked(&settings.path)?
            != checked(settings_path.ok_or("repair_settings_context_missing")?)?
        {
            return Err("repair_approval_settings_context_changed".into());
        }
        for record in &report.records {
            for (id, expected) in &record.settings_revisions {
                if hash(&encode(
                    settings
                        .snapshots
                        .get(id)
                        .ok_or("repair_approval_settings_binding_invalid")?,
                )?) != *expected
                {
                    return Err("repair_approval_settings_binding_invalid".into());
                }
            }
        }
    }
    let mut expected = completion_for(fence)?;
    expected.version = 2;
    expected.review_token = management_token.into();
    expected.approval_generation = Some(generation);
    expected.approval_sha256 = Some(head);
    let completion_path = directory.join(format!("completed-{generation:04}.json"));
    match plugin_repair_fence::inspect(root, workspace)? {
        None => {
            if existing_completion(&completion_path, &expected)? {
                return Ok(expected);
            }
            return Err("repair_fence_missing".into());
        }
        Some(current) if current != *fence => return Err("repair_fence_changed".into()),
        Some(_) => {}
    }
    let _guard = if let Some(settings) = &archived {
        if let Some(guard) = settings_guard {
            if checked(guard.path())? != checked(&settings.path)?
                || guard
                    .snapshots()
                    .map_err(|_| "repair_settings_unavailable")?
                    != settings.snapshots
            {
                return Err("repair_settings_changed".into());
            }
            None
        } else {
            let guard = poem_config::commands::PluginSettingsBatchGuard::lock(
                &settings.path,
                &ids.into_iter().collect::<Vec<_>>(),
            )
            .map_err(|_| "repair_settings_lock_unavailable")?;
            if guard
                .snapshots()
                .map_err(|_| "repair_settings_unavailable")?
                != settings.snapshots
            {
                return Err("repair_settings_changed".into());
            }
            Some(guard)
        }
    } else {
        if settings_guard.is_some() {
            return Err("repair_settings_guard_mismatch".into());
        }
        None
    };
    finish_handoff(
        root,
        workspace,
        settings_path,
        fence,
        held_lock,
        &manifest,
        &expected,
        &completion_path,
        &token,
    )
}

/// Native management submission. Confirmation is mandatory even on retry.
pub(crate) fn reapprove_with_held_lock(
    root: &Path,
    workspace: &Path,
    settings_path: Option<&Path>,
    fence: &Fence,
    management_token: &str,
    confirmed: bool,
    held_lock: &File,
) -> Result<Completion> {
    if !confirmed {
        return Err("repair_explicit_confirmation_required".into());
    }
    verify(root, workspace, settings_path, fence)?;
    let chain = approvals::verify_chain(&fence.evidence_directory(root), fence)?;
    if let Some(latest) = chain.last() {
        if latest.management_token(fence)? == management_token {
            return complete_reapproved_with_guards(
                root,
                workspace,
                settings_path,
                fence,
                management_token,
                held_lock,
                None,
            );
        }
    }
    let reviewed =
        reapproval_review_with_held_lock(root, workspace, settings_path, fence, held_lock)?;
    if reviewed.management_token != management_token {
        return Err("repair_confirmation_changed".into());
    }
    let ids = reviewed
        .preview
        .records
        .iter()
        .flat_map(|r| r.settings_revisions.keys().cloned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let guard = if ids.is_empty() {
        None
    } else {
        Some(
            poem_config::commands::PluginSettingsBatchGuard::lock(
                settings_path.ok_or("repair_settings_context_missing")?,
                &ids,
            )
            .map_err(|_| "repair_settings_lock_unavailable")?,
        )
    };
    // A cooperative settings writer may have committed before guard acquisition.
    let fresh = reapproval_review_with_held_lock(root, workspace, settings_path, fence, held_lock)?;
    if fresh.management_token != management_token {
        return Err("repair_confirmation_changed".into());
    }
    let settings = guard
        .as_ref()
        .map(|g| {
            let evidence = SettingsEvidence {
                path: checked(g.path())?,
                snapshots: g.snapshots().map_err(|_| "repair_settings_unavailable")?,
            };
            serde_json::to_value(evidence)
                .map_err(|_| "repair_evidence_serialization_failed".to_owned())
        })
        .transpose()?;
    let (_, parent) = approvals::head(&fence.evidence_directory(root), fence)?;
    approvals::publish_with_held_lock(
        root,
        workspace,
        settings_path,
        fence,
        &parent,
        serde_json::to_value(fresh.preview).map_err(|_| "repair_evidence_serialization_failed")?,
        settings,
        held_lock,
    )?;
    checkpoint(root, "after-approval");
    complete_reapproved_with_guards(
        root,
        workspace,
        settings_path,
        fence,
        management_token,
        held_lock,
        guard.as_ref(),
    )
}

fn finish_handoff(
    root: &Path,
    workspace: &Path,
    settings_path: Option<&Path>,
    fence: &Fence,
    held_lock: &File,
    manifest: &ArchiveManifest,
    expected: &Completion,
    completion_path: &Path,
    live_token: &str,
) -> Result<Completion> {
    verify_live_review(root, workspace, settings_path, fence, held_lock, live_token)?;
    for (name, expected_hash) in &fence.journals {
        let path = checked(&root.join(".transactions").join(name))?;
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err("repair_original_journal_unavailable".into()),
            Ok(_) => {}
        }
        let length = manifest
            .files
            .get(&format!("journals/{name}"))
            .ok_or("repair_archive_inventory_invalid")?
            .bytes;
        if hash(&read(&path, length)?) != *expected_hash {
            return Err("repair_original_journal_changed".into());
        }
        // The private copy is verified immediately before removing this name.
        verify(&root, workspace, settings_path, fence)?;
        fs::remove_file(path).map_err(|_| "repair_journal_handoff_failed")?;
        checkpoint(&root, "after-journal-handoff");
    }
    verify_live_review(root, workspace, settings_path, fence, held_lock, live_token)?;
    publish_completion(&root, &completion_path, &expected)?;
    checkpoint(&root, "after-completion");
    verify_live_review(root, workspace, settings_path, fence, held_lock, live_token)?;
    let directory = checked(&root.join(".transactions"))?;
    if directory.exists()
        && fs::read_dir(directory)
            .map_err(|_| "repair_journal_directory_unreadable")?
            .next()
            .is_some()
    {
        return Err("repair_journals_remain".into());
    }
    if plugin_repair_fence::inspect(&root, workspace)?.as_ref() != Some(fence) {
        return Err("repair_fence_changed".into());
    }
    fs::remove_file(root.join(plugin_repair_fence::FILE_NAME))
        .map_err(|_| "repair_fence_finalize_failed")?;
    Ok(expected.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repair_handoff_child() {
        let Some(root) = std::env::var_os("POEM_REPAIR_TEST_ROOT") else {
            return;
        };
        let root = checked(Path::new(&root)).unwrap();
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(root.join(".plugin-store.lock"))
            .unwrap();
        lock.try_lock().unwrap();
        let fence = plugin_repair_fence::inspect(&root, &root).unwrap().unwrap();
        if let Ok(token) = std::env::var("POEM_REPAIR_REAPPROVAL_TOKEN") {
            reapprove_with_held_lock(&root, &root, None, &fence, &token, true, &lock).unwrap();
        } else {
            complete_with_held_lock(&root, &root, None, &fence, &fence.review_token, &lock)
                .unwrap();
        }
        panic!("repair checkpoint did not interrupt child");
    }
    #[test]
    fn reapproval_survives_real_exit_after_approval_and_after_completion() {
        let temp = tempfile::tempdir().unwrap();
        let root = checked(temp.path()).unwrap();
        let package = root.join("demo");
        fs::create_dir(&package).unwrap();
        fs::write(
            package.join("plugin.json"),
            br#"{"name":"demo","version":"1.0.0"}"#,
        )
        .unwrap();
        fs::create_dir(root.join(".transactions")).unwrap();
        let index = encode(
            &serde_json::json!({"plugins":{"demo":[{"installPath":package,"version":"1.0.0"}]}}),
        )
        .unwrap();
        fs::write(root.join("installed_plugins.json"), &index).unwrap();
        let fingerprint = crate::plugin::plugin_content_fingerprint(&package).unwrap();
        let journal=encode(&serde_json::json!({"version":3,"target":package,"staging":root.join(".install-demo"),"recovery":root.join(".trash/original-demo"),"old_fingerprint":fingerprint,"new_fingerprint":null,"config":null,"index":null,"index_digest":null})).unwrap();
        let name = format!("{}.json", uuid::Uuid::new_v4());
        fs::write(root.join(".transactions").join(&name), &journal).unwrap();
        let (fence, token) = {
            let lock = fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(root.join(".plugin-store.lock"))
                .unwrap();
            lock.try_lock().unwrap();
            let report = preview::preview_with_held_lock(&root, &root, None, &lock);
            assert!(report.current_state_consistent);
            let fence = stage_with_held_lock(
                &root,
                &root,
                None,
                report.review_token.as_ref().unwrap(),
                &lock,
            )
            .unwrap();
            plugin_repair_fence::create_with_held_lock(&root, &root, &lock, &fence).unwrap();
            let token = reapproval_review_with_held_lock(&root, &root, None, &fence, &lock)
                .unwrap()
                .management_token;
            (fence, token)
        };
        for point in ["after-approval", "after-completion"] {
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "plugin_repair_archive::tests::repair_handoff_child",
                    "--nocapture",
                ])
                .env("POEM_REPAIR_TEST_ROOT", &root)
                .env("POEM_REPAIR_TEST_POINT", point)
                .env("POEM_REPAIR_REAPPROVAL_TOKEN", &token)
                .output()
                .unwrap();
            assert_eq!(
                child.status.code(),
                Some(86),
                "{}",
                String::from_utf8_lossy(&child.stderr)
            );
            assert!(plugin_repair_fence::pending(&root));
            assert_eq!(
                fs::read(root.join("installed_plugins.json")).unwrap(),
                index
            );
            assert_eq!(
                read(
                    &fence.evidence_directory(&root).join("journals").join(&name),
                    MAX_STAGE
                )
                .unwrap(),
                journal
            );
        }
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(root.join(".plugin-store.lock"))
            .unwrap();
        lock.try_lock().unwrap();
        let directory = fence.evidence_directory(&root);
        assert_eq!(approvals::head(&directory, &fence).unwrap().0, 1);
        let first_completion = fs::read(directory.join("completed-0001.json")).unwrap();
        let first_approval = fs::read(directory.join("approvals/approved-0001.json")).unwrap();
        // A cooperating writer changes the index revision without changing its
        // value after completion publication but before fence cleanup.
        let before = index_revision::snapshot(&root).unwrap();
        let next = index_revision::prepare(Some(&index)).unwrap();
        index_revision::publish(
            &root,
            &before,
            std::slice::from_ref(&next),
            &next,
            Some(&index),
            || Ok(()),
        )
        .unwrap();
        assert!(reapprove_with_held_lock(&root, &root, None, &fence, &token, true, &lock).is_err());
        assert!(plugin_repair_fence::pending(&root));
        let second = reapproval_review_with_held_lock(&root, &root, None, &fence, &lock).unwrap();
        assert_eq!(second.generation, 2);
        assert_ne!(second.management_token, token);
        assert!(second.changed_areas.iter().any(|s| s == "installed_index"));
        assert!(!second.resuming_approved);
        let unexpected = root
            .join(".transactions")
            .join(format!("{}.json", uuid::Uuid::new_v4()));
        fs::write(&unexpected, &journal).unwrap();
        assert!(
            reapprove_with_held_lock(
                &root,
                &root,
                None,
                &fence,
                &second.management_token,
                true,
                &lock
            )
            .is_err(),
            "reapproval cannot adopt an extra transaction"
        );
        assert!(plugin_repair_fence::pending(&root));
        fs::remove_file(unexpected).unwrap();
        let result = reapprove_with_held_lock(
            &root,
            &root,
            None,
            &fence,
            &second.management_token,
            true,
            &lock,
        )
        .unwrap();
        assert_eq!(result.version, 2);
        assert!(!plugin_repair_fence::pending(&root));
        assert_eq!(result.approval_generation, Some(2));
        assert_eq!(
            reapprove_with_held_lock(
                &root,
                &root,
                None,
                &fence,
                &second.management_token,
                true,
                &lock
            )
            .unwrap(),
            result
        );
        assert_eq!(
            fs::read(directory.join("completed-0001.json")).unwrap(),
            first_completion
        );
        assert_eq!(
            fs::read(directory.join("approvals/approved-0001.json")).unwrap(),
            first_approval
        );
        assert_eq!(
            fs::read(root.join("installed_plugins.json")).unwrap(),
            index
        );
        assert!(
            completed_for_review_with_held_lock(&root, &root, None, &token, &lock)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            completed_for_review_with_held_lock(
                &root,
                &root,
                None,
                &second.management_token,
                &lock
            )
            .unwrap(),
            Some(fence)
        );
    }
    #[test]
    fn approval_publication_keeps_fence_and_originals_and_rejects_stale_parent() {
        let temp = tempfile::tempdir().unwrap();
        let root = checked(temp.path()).unwrap();
        let package = root.join("demo");
        fs::create_dir(&package).unwrap();
        fs::write(
            package.join("plugin.json"),
            br#"{"name":"demo","version":"1.0.0"}"#,
        )
        .unwrap();
        fs::create_dir(root.join(".transactions")).unwrap();
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join(".plugin-store.lock"))
            .unwrap();
        lock.try_lock().unwrap();
        let index = encode(
            &serde_json::json!({"plugins":{"demo":[{"installPath":package,"version":"1.0.0"}]}}),
        )
        .unwrap();
        fs::write(root.join("installed_plugins.json"), &index).unwrap();
        let fingerprint = crate::plugin::plugin_content_fingerprint(&package).unwrap();
        let journal=encode(&serde_json::json!({"version":3,"target":package,"staging":root.join(".install-demo"),"recovery":root.join(".trash/original-demo"),"old_fingerprint":fingerprint,"new_fingerprint":null,"config":null,"index":null,"index_digest":null})).unwrap();
        let journal_path = root
            .join(".transactions")
            .join(format!("{}.json", uuid::Uuid::new_v4()));
        fs::write(&journal_path, &journal).unwrap();
        let report = preview::preview_with_held_lock(&root, &root, None, &lock);
        assert!(report.current_state_consistent);
        let fence = stage_with_held_lock(
            &root,
            &root,
            None,
            report.review_token.as_ref().unwrap(),
            &lock,
        )
        .unwrap();
        plugin_repair_fence::create_with_held_lock(&root, &root, &lock, &fence).unwrap();
        let original_fence = fs::read(root.join(plugin_repair_fence::FILE_NAME)).unwrap();
        let initial_review =
            reapproval_review_with_held_lock(&root, &root, None, &fence, &lock).unwrap();
        assert_ne!(initial_review.management_token, fence.review_token);
        assert_ne!(
            Some(&initial_review.management_token),
            initial_review.preview.review_token.as_ref()
        );
        let parent = hash(&encode(&fence).unwrap());
        let payload = serde_json::to_value(&report).unwrap();
        let oversized = serde_json::json!({"private":"\0".repeat(1024*1024)});
        let failure = approvals::publish_with_held_lock(
            &root, &root, None, &fence, &parent, oversized, None, &lock,
        )
        .unwrap_err();
        assert_eq!(failure, "repair_evidence_encoding_budget_exceeded");
        assert!(
            !fence.evidence_directory(&root).join("approvals").exists(),
            "oversized encoded evidence must fail before creating approval state"
        );
        assert!(
            approvals::publish_with_held_lock(
                &root,
                &root,
                None,
                &fence,
                &"0".repeat(64),
                payload.clone(),
                None,
                &lock
            )
            .is_err()
        );
        let head = approvals::publish_with_held_lock(
            &root,
            &root,
            None,
            &fence,
            &parent,
            payload.clone(),
            None,
            &lock,
        )
        .unwrap();
        let next_review =
            reapproval_review_with_held_lock(&root, &root, None, &fence, &lock).unwrap();
        assert_eq!(next_review.generation, 1);
        assert_eq!(
            next_review.management_token, initial_review.management_token,
            "same approved state resumes its existing generation"
        );
        assert!(next_review.resuming_approved);
        assert!(next_review.changed_areas.is_empty());
        let first_path = fence
            .evidence_directory(&root)
            .join("approvals/approved-0001.json");
        let first = fs::read(&first_path).unwrap();
        assert_eq!(hash(&first), head);
        assert!(
            approvals::publish_with_held_lock(
                &root,
                &root,
                None,
                &fence,
                &parent,
                payload.clone(),
                None,
                &lock
            )
            .is_err()
        );
        approvals::publish_with_held_lock(&root, &root, None, &fence, &head, payload, None, &lock)
            .unwrap();
        assert_eq!(
            approvals::verify_chain(&fence.evidence_directory(&root), &fence)
                .unwrap()
                .len(),
            2
        );
        assert_eq!(fs::read(first_path).unwrap(), first);
        assert_eq!(fs::read(journal_path).unwrap(), journal);
        assert_eq!(
            fs::read(root.join("installed_plugins.json")).unwrap(),
            index
        );
        assert_eq!(
            fs::read(root.join(plugin_repair_fence::FILE_NAME)).unwrap(),
            original_fence
        );
        assert!(plugin_repair_fence::pending(&root));
    }
    #[test]
    fn handoff_survives_real_process_exit_and_completion_is_idempotent() {
        let temp = tempfile::tempdir().unwrap();
        let root = checked(temp.path()).unwrap();
        let package = root.join("demo");
        fs::create_dir(&package).unwrap();
        fs::write(
            package.join("plugin.json"),
            br#"{"name":"demo","version":"1.0.0"}"#,
        )
        .unwrap();
        fs::create_dir(root.join(".transactions")).unwrap();
        let index = encode(
            &serde_json::json!({"plugins":{"demo":[{"installPath":package,"version":"1.0.0"}]}}),
        )
        .unwrap();
        fs::write(root.join("installed_plugins.json"), &index).unwrap();
        let fingerprint = crate::plugin::plugin_content_fingerprint(&package).unwrap();
        let journal=encode(&serde_json::json!({"version":3,"target":package,"staging":root.join(".install-demo"),"recovery":root.join(".trash/original-demo"),"old_fingerprint":fingerprint,"new_fingerprint":null,"config":null,"index":null,"index_digest":null})).unwrap();
        for _ in 0..2 {
            fs::write(
                root.join(".transactions")
                    .join(format!("{}.json", uuid::Uuid::new_v4())),
                &journal,
            )
            .unwrap();
        }
        let fence = {
            let lock = fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(root.join(".plugin-store.lock"))
                .unwrap();
            lock.try_lock().unwrap();
            let report = preview::preview_with_held_lock(&root, &root, None, &lock);
            assert!(report.current_state_consistent, "{report:?}");
            let fence = stage_with_held_lock(
                &root,
                &root,
                None,
                report.review_token.as_ref().unwrap(),
                &lock,
            )
            .unwrap();
            plugin_repair_fence::create_with_held_lock(&root, &root, &lock, &fence).unwrap();
            fence
        };
        for point in ["after-journal-handoff", "after-completion"] {
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "plugin_repair_archive::tests::repair_handoff_child",
                    "--nocapture",
                ])
                .env("POEM_REPAIR_TEST_ROOT", &root)
                .env("POEM_REPAIR_TEST_POINT", point)
                .output()
                .unwrap();
            assert_eq!(
                child.status.code(),
                Some(86),
                "{}",
                String::from_utf8_lossy(&child.stderr)
            );
            assert!(crate::plugin::plugin_store_recovery_pending(&root));
            assert_eq!(
                fs::read(root.join("installed_plugins.json")).unwrap(),
                index
            );
            assert_eq!(
                crate::plugin::plugin_content_fingerprint(&package).unwrap(),
                fingerprint
            );
        }
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(root.join(".plugin-store.lock"))
            .unwrap();
        lock.try_lock().unwrap();
        assert!(
            fence
                .evidence_directory(&root)
                .join("completed.json")
                .exists()
        );
        let result =
            complete_with_held_lock(&root, &root, None, &fence, &fence.review_token, &lock)
                .unwrap();
        assert!(!crate::plugin::plugin_store_recovery_pending(&root));
        assert_eq!(
            complete_with_held_lock(&root, &root, None, &fence, &fence.review_token, &lock)
                .unwrap(),
            result
        );
        assert_eq!(
            fs::read(root.join("installed_plugins.json")).unwrap(),
            index
        );
        for name in fence.journals.keys() {
            assert_eq!(
                read(
                    &fence.evidence_directory(&root).join("journals").join(name),
                    MAX_STAGE
                )
                .unwrap(),
                journal
            );
        }
    }
    #[test]
    fn private_stage_preserves_originals_binds_context_and_detects_tampering() {
        let temp = tempfile::tempdir().unwrap();
        let root = checked(temp.path()).unwrap();
        let package = root.join("demo");
        fs::create_dir(&package).unwrap();
        fs::write(
            package.join("plugin.json"),
            br#"{"name":"demo","version":"1.0.0"}"#,
        )
        .unwrap();
        fs::create_dir(root.join(".transactions")).unwrap();
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join(".plugin-store.lock"))
            .unwrap();
        lock.try_lock().unwrap();
        let index =
            serde_json::json!({"plugins":{"demo":[{"installPath":package,"version":"1.0.0"}]}});
        let index_bytes = encode(&index).unwrap();
        fs::write(root.join("installed_plugins.json"), &index_bytes).unwrap();
        let fingerprint = crate::plugin::plugin_content_fingerprint(&package).unwrap();
        let name = format!("{}.json", uuid::Uuid::new_v4());
        let journal=encode(&serde_json::json!({"version":3,"target":package,"staging":root.join(".install-demo"),"recovery":root.join(".trash/original-demo"),"old_fingerprint":fingerprint,"new_fingerprint":null,"config":null,"index":null,"index_digest":null})).unwrap();
        fs::write(root.join(".transactions").join(&name), &journal).unwrap();
        let before = preview::preview_with_held_lock(&root, &root, None, &lock);
        assert!(before.current_state_consistent, "{before:?}");
        assert!(stage_with_held_lock(&root, &root, None, &"0".repeat(64), &lock).is_err());
        assert!(!root.join(".repair-evidence").exists());
        let fence = stage_with_held_lock(
            &root,
            &root,
            None,
            before.review_token.as_ref().unwrap(),
            &lock,
        )
        .unwrap();
        assert_eq!(
            fs::read(root.join(".transactions").join(&name)).unwrap(),
            journal
        );
        assert_eq!(
            fs::read(root.join("installed_plugins.json")).unwrap(),
            index_bytes
        );
        assert!(
            !plugin_repair_fence::pending(&root),
            "staging alone must not publish or clear a fence"
        );
        assert!(verify(&root, &root, None, &fence).is_ok());
        assert!(
            verify(
                &root,
                &root,
                Some(&root.join("other-settings.json")),
                &fence
            )
            .is_err()
        );
        let archived = fence.evidence_directory(&root).join("journals").join(&name);
        fs::write(&archived, b"tampered private evidence").unwrap();
        assert!(verify(&root, &root, None, &fence).is_err());
        assert!(crate::plugin::plugin_store_recovery_pending(&root));
        let config = root.join("settings.json");
        let secret = serde_json::json!(["PRIVATE_COMPONENT_VALUE/command.md"]);
        let config_bytes = encode(&serde_json::json!({"enabledPlugins":{"demo":secret}})).unwrap();
        fs::write(&config, &config_bytes).unwrap();
        let mut record: serde_json::Value = serde_json::from_slice(&journal).unwrap();
        record["config"] = serde_json::json!({"path":config,"id":"demo","before":{"value":secret,"token":"initial"},"writes":[]});
        fs::write(
            root.join(".transactions").join(&name),
            encode(&record).unwrap(),
        )
        .unwrap();
        let preview = preview::preview_with_held_lock(&root, &root, Some(&config), &lock);
        assert!(preview.current_state_consistent, "{preview:?}");
        let with_settings = stage_with_held_lock(
            &root,
            &root,
            Some(&config),
            preview.review_token.as_ref().unwrap(),
            &lock,
        )
        .unwrap();
        assert!(verify(&root, &root, Some(&config), &with_settings).is_ok());
        let directory = with_settings.evidence_directory(&root);
        assert!(
            String::from_utf8(read(&directory.join("settings.json"), 4 * 1024 * 1024).unwrap())
                .unwrap()
                .contains("PRIVATE_COMPONENT_VALUE")
        );
        assert!(
            !String::from_utf8(read(&directory.join("preview.json"), MAX_STAGE).unwrap())
                .unwrap()
                .contains("PRIVATE_COMPONENT_VALUE")
        );
        assert_eq!(fs::read(&config).unwrap(), config_bytes);
        plugin_repair_fence::create_with_held_lock(&root, &root, &lock, &with_settings).unwrap();
        assert!(
            verify_current_with_held_lock(&root, &root, Some(&config), &with_settings, &lock)
                .is_ok()
        );
        let original_path = root.join(".transactions").join(&name);
        let original = fs::read(&original_path).unwrap();
        fs::remove_file(&original_path).unwrap();
        assert!(
            verify_current_with_held_lock(&root, &root, Some(&config), &with_settings, &lock)
                .is_ok(),
            "archived evidence must remain usable after a handoff interruption"
        );
        assert!(crate::plugin::plugin_store_recovery_pending(&root));
        assert!(!original_path.exists());
        let unexpected = root.join(".transactions/unexpected.json");
        fs::write(&unexpected, b"unknown evidence").unwrap();
        assert!(
            verify_current_with_held_lock(&root, &root, Some(&config), &with_settings, &lock)
                .is_err()
        );
        fs::remove_file(unexpected).unwrap();
        fs::write(&original_path, b"changed original").unwrap();
        assert!(
            verify_current_with_held_lock(&root, &root, Some(&config), &with_settings, &lock)
                .is_err()
        );
        fs::remove_file(&original_path).unwrap();
        fs::write(&config, br#"{"enabledPlugins":{"demo":false}}"#).unwrap();
        assert!(
            verify_current_with_held_lock(&root, &root, Some(&config), &with_settings, &lock)
                .is_err()
        );
        fs::write(&config, &config_bytes).unwrap();
        fs::write(package.join("changed.txt"), b"new content").unwrap();
        assert!(
            verify_current_with_held_lock(&root, &root, Some(&config), &with_settings, &lock)
                .is_err()
        );
        fs::remove_file(package.join("changed.txt")).unwrap();
        assert!(
            verify_current_with_held_lock(&root, &root, Some(&config), &with_settings, &lock)
                .is_ok()
        );
        assert_eq!(
            read(&directory.join("journals").join(&name), MAX_STAGE).unwrap(),
            original
        );
        {
            let mut writer =
                poem_config::commands::PluginSettingGuard::lock(&config, "demo").unwrap();
            let previous = writer.snapshot().unwrap();
            let same_value = writer.prepare(previous.value.clone());
            writer.publish_prepared(&same_value, || Ok(())).unwrap();
            assert_eq!(writer.snapshot().unwrap().value, previous.value);
            assert_ne!(writer.snapshot().unwrap().token, previous.token);
        }
        assert!(
            verify_current_with_held_lock(&root, &root, Some(&config), &with_settings, &lock)
                .is_err(),
            "same-value writer must invalidate the reviewed state"
        );
        let revised =
            reapproval_review_with_held_lock(&root, &root, Some(&config), &with_settings, &lock)
                .unwrap();
        assert_ne!(
            revised.preview.review_token.as_ref(),
            Some(&with_settings.review_token)
        );
        assert_ne!(revised.management_token, with_settings.review_token);
        assert_eq!(revised.generation, 1);
        assert!(revised.changed_areas.iter().any(|s| s == "plugin_settings"));
        assert!(
            complete_with_held_lock(
                &root,
                &root,
                Some(&config),
                &with_settings,
                &revised.management_token,
                &lock
            )
            .is_err(),
            "read-only review must not authorize v1 completion"
        );
        assert!(crate::plugin::plugin_store_recovery_pending(&root));
        assert!(!original_path.exists());
        assert!(
            complete_with_held_lock(
                &root,
                &root,
                Some(&config),
                &with_settings,
                &with_settings.review_token,
                &lock
            )
            .is_err()
        );
        assert!(crate::plugin::plugin_store_recovery_pending(&root));
        // Model a prior v1 completion published before its final fence cleanup.
        let old_completion = completion_for(&with_settings).unwrap();
        let old_path = directory.join("completed.json");
        publish_completion(&root, &old_path, &old_completion).unwrap();
        let old_bytes = fs::read(&old_path).unwrap();
        let current_settings = fs::read(&config).unwrap();
        assert!(
            reapprove_with_held_lock(
                &root,
                &root,
                Some(&config),
                &with_settings,
                &revised.management_token,
                false,
                &lock
            )
            .is_err()
        );
        assert!(!directory.join("approvals").exists());
        assert!(
            reapprove_with_held_lock(
                &root,
                &root,
                Some(&config),
                &with_settings,
                &"0".repeat(64),
                true,
                &lock
            )
            .is_err()
        );
        let result = reapprove_with_held_lock(
            &root,
            &root,
            Some(&config),
            &with_settings,
            &revised.management_token,
            true,
            &lock,
        )
        .unwrap();
        assert_eq!(result.version, 2);
        assert_eq!(result.approval_generation, Some(1));
        assert_eq!(fs::read(&old_path).unwrap(), old_bytes);
        assert_eq!(fs::read(&config).unwrap(), current_settings);
        assert_eq!(
            fs::read(root.join("installed_plugins.json")).unwrap(),
            index_bytes
        );
        assert!(!plugin_repair_fence::pending(&root));
        assert!(directory.join("completed-0001.json").exists());
        assert_eq!(
            reapprove_with_held_lock(
                &root,
                &root,
                Some(&config),
                &with_settings,
                &revised.management_token,
                true,
                &lock
            )
            .unwrap(),
            result
        );
        assert!(
            complete_with_held_lock(
                &root,
                &root,
                Some(&config),
                &with_settings,
                &with_settings.review_token,
                &lock
            )
            .is_err(),
            "superseded v1 approval must not be acknowledged as current"
        );
    }
}
