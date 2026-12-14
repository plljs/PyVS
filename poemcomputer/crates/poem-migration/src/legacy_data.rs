use crate::MigrationError;
use poem_i18n::t_with_params;
use poem_protocol::SessionId;
use poem_session::{SessionMetadata, SessionStorage, Transcript, atomic_write_text};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyDataAudit {
    pub data_root: PathBuf,
    pub session_metadata_files: Vec<LegacySessionMetadata>,
    pub prompt_history_entries: usize,
    pub project_dirs: usize,
    pub has_settings_json: bool,
    pub has_settings_local_json: bool,
}

impl LegacyDataAudit {
    pub fn session_count(&self) -> usize {
        self.session_metadata_files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.session_metadata_files.is_empty()
            && self.prompt_history_entries == 0
            && self.project_dirs == 0
            && !self.has_settings_json
            && !self.has_settings_local_json
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacySessionMetadata {
    pub file_name: String,
    pub pid: Option<u32>,
    pub session_id: String,
    pub cwd: Option<PathBuf>,
    pub started_at: Option<Value>,
    pub kind: Option<String>,
    pub entrypoint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyDataMigrationPlan {
    pub legacy_data_root: PathBuf,
    pub target_config_root: PathBuf,
    pub target_sessions_root: PathBuf,
    pub dry_run: bool,
    pub overwrite: bool,
}

impl LegacyDataMigrationPlan {
    pub fn new(
        legacy_data_root: impl Into<PathBuf>,
        target_config_root: impl Into<PathBuf>,
        target_sessions_root: impl Into<PathBuf>,
    ) -> Self {
        Self {
            legacy_data_root: legacy_data_root.into(),
            target_config_root: target_config_root.into(),
            target_sessions_root: target_sessions_root.into(),
            dry_run: false,
            overwrite: true,
        }
    }

    pub fn dry_run(mut self, dry_run: bool) -> Self {
        self.dry_run = dry_run;
        self
    }

    pub fn overwrite(mut self, overwrite: bool) -> Self {
        self.overwrite = overwrite;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LegacyDataMigrationReport {
    pub sessions_migrated: usize,
    pub sessions_skipped: usize,
    pub prompt_history_migrated: bool,
    pub paste_cache_migrated: usize,
    pub paste_cache_skipped: usize,
    pub paste_cache_missing: usize,
    pub legacy_directory_files_migrated: usize,
    pub legacy_directory_files_skipped: usize,
    pub legacy_directory_files_failed: usize,
    pub legacy_directories_migrated: Vec<String>,
    pub settings_migrated: Vec<String>,
    pub project_transcripts_migrated: usize,
    pub project_transcripts_skipped: usize,
    pub project_transcripts_failed: usize,
    pub project_transcript_failures: Vec<String>,
    pub dry_run: bool,
    pub actions: Vec<String>,
}

impl LegacyDataMigrationReport {
    pub fn migrated_anything(&self) -> bool {
        self.sessions_migrated > 0
            || self.prompt_history_migrated
            || self.paste_cache_migrated > 0
            || self.legacy_directory_files_migrated > 0
            || !self.settings_migrated.is_empty()
            || self.project_transcripts_migrated > 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LegacyDataMigrationVerification {
    pub sessions_verified: usize,
    pub prompt_history_verified: bool,
    pub paste_cache_verified: usize,
    pub settings_verified: Vec<String>,
    pub project_transcripts_verified: usize,
    pub legacy_directory_files_verified: usize,
    pub missing_targets: Vec<PathBuf>,
    pub mismatched_targets: Vec<PathBuf>,
    pub transform_failures: Vec<PathBuf>,
}

impl LegacyDataMigrationVerification {
    pub fn is_complete(&self) -> bool {
        self.missing_targets.is_empty()
            && self.mismatched_targets.is_empty()
            && self.transform_failures.is_empty()
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawLegacySessionMetadata {
    pid: Option<u32>,
    session_id: String,
    cwd: Option<PathBuf>,
    started_at: Option<Value>,
    kind: Option<String>,
    entrypoint: Option<String>,
}

const LEGACY_DATA_DIRECTORIES: &[&str] = &[
    "file-history",
    "plans",
    "todos",
    "tasks",
    "teams",
    "skills",
    "plugins",
    "cowork_plugins",
];

/// 扫描旧版 TS `bin/data` 目录（不修改原数据）。
pub fn audit_legacy_data_root(
    data_root: impl AsRef<Path>,
) -> Result<LegacyDataAudit, MigrationError> {
    let data_root = data_root.as_ref().to_path_buf();
    let session_metadata_files = read_legacy_sessions(&data_root.join("sessions"))?;
    let prompt_history_entries = count_jsonl_lines(&data_root.join("history.jsonl"))?;
    let project_dirs = count_child_dirs(&data_root.join("projects"))?;
    let has_settings_json = data_root.join("settings.json").is_file();
    let has_settings_local_json = data_root.join("settings.local.json").is_file();

    Ok(LegacyDataAudit {
        data_root,
        session_metadata_files,
        prompt_history_entries,
        project_dirs,
        has_settings_json,
        has_settings_local_json,
    })
}

/// 执行尽力而为的旧版 TS `bin/data` 迁移到 Rust 存储。
///
/// 迁移设计为基于文件且幂等。它通过 `SessionMetadata` 扁平化保留旧 JSON
/// 元数据字段，保留 `history.jsonl`/settings 字节内容，并在写入 Rust
/// transcript JSONL 之前通过旧版主链解码器转换项目 transcript JSONL 文件。
pub fn execute_legacy_data_migration(
    plan: &LegacyDataMigrationPlan,
) -> Result<LegacyDataMigrationReport, MigrationError> {
    let audit = audit_legacy_data_root(&plan.legacy_data_root)?;
    let mut report = LegacyDataMigrationReport {
        dry_run: plan.dry_run,
        ..LegacyDataMigrationReport::default()
    };

    migrate_session_metadata(plan, &audit.session_metadata_files, &mut report)?;
    migrate_prompt_history(plan, &mut report)?;
    migrate_paste_cache(plan, &mut report)?;
    migrate_settings(plan, &mut report)?;
    migrate_project_transcripts(plan, &mut report)?;
    migrate_legacy_data_directories(plan, &mut report)?;

    Ok(report)
}

pub fn verify_legacy_data_migration(
    plan: &LegacyDataMigrationPlan,
) -> Result<LegacyDataMigrationVerification, MigrationError> {
    let audit = audit_legacy_data_root(&plan.legacy_data_root)?;
    let mut verification = LegacyDataMigrationVerification::default();

    verify_session_metadata(plan, &audit.session_metadata_files, &mut verification)?;
    verify_prompt_history(plan, &mut verification)?;
    verify_paste_cache(plan, &mut verification)?;
    verify_settings(plan, &mut verification)?;
    verify_project_transcripts(plan, &mut verification)?;
    verify_legacy_data_directories(plan, &mut verification)?;

    Ok(verification)
}

fn read_legacy_sessions(sessions_dir: &Path) -> Result<Vec<LegacySessionMetadata>, MigrationError> {
    if !sessions_dir.exists() {
        return Ok(Vec::new());
    }

    let mut sessions = Vec::new();
    for entry in fs::read_dir(sessions_dir).map_err(|error| {
        MigrationError::StepFailed(t_with_params(
            "migration.readLegacySessionsDirFailed",
            &[("error", &error.to_string())],
        ))
    })? {
        let entry = entry.map_err(|error| {
            MigrationError::StepFailed(t_with_params(
                "migration.readLegacySessionEntryFailed",
                &[("error", &error.to_string())],
            ))
        })?;
        let path = entry.path();
        if !is_json_file(&path) {
            continue;
        }
        let content = fs::read_to_string(&path).map_err(|error| {
            MigrationError::StepFailed(t_with_params(
                "migration.readLegacySessionMetadataFailed",
                &[("error", &error.to_string())],
            ))
        })?;
        let raw: RawLegacySessionMetadata = serde_json::from_str(&content).map_err(|error| {
            MigrationError::StepFailed(t_with_params(
                "migration.parseLegacySessionMetadataFailed",
                &[("error", &error.to_string())],
            ))
        })?;
        sessions.push(LegacySessionMetadata {
            file_name: path
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or_default()
                .to_string(),
            pid: raw.pid,
            session_id: raw.session_id,
            cwd: raw.cwd,
            started_at: raw.started_at,
            kind: raw.kind,
            entrypoint: raw.entrypoint,
        });
    }
    sessions.sort_by(|a, b| a.session_id.cmp(&b.session_id));
    Ok(sessions)
}

fn migrate_session_metadata(
    plan: &LegacyDataMigrationPlan,
    sessions: &[LegacySessionMetadata],
    report: &mut LegacyDataMigrationReport,
) -> Result<(), MigrationError> {
    let storage = SessionStorage::new(plan.target_sessions_root.clone()).map_err(|error| {
        MigrationError::StepFailed(t_with_params(
            "migration.createTargetSessionStorageFailed",
            &[("error", &error.to_string())],
        ))
    })?;

    for legacy in sessions {
        let source = plan
            .legacy_data_root
            .join("sessions")
            .join(&legacy.file_name);
        let metadata = read_session_metadata(&source)?;
        let session_id = metadata.session_id.clone();
        let target = storage.metadata_path(&session_id);
        let json = serde_json::to_string_pretty(&metadata).map_err(|error| {
            MigrationError::StepFailed(t_with_params(
                "migration.serializeSessionMetadataFailed",
                &[("error", &error.to_string())],
            ))
        })?;
        if write_text_if_changed(&target, &json, plan, report, "session metadata")? {
            report.sessions_migrated += 1;
        } else {
            report.sessions_skipped += 1;
        }
    }
    Ok(())
}

fn read_session_metadata(path: &Path) -> Result<SessionMetadata, MigrationError> {
    let content = fs::read_to_string(path).map_err(|error| {
        MigrationError::StepFailed(t_with_params(
            "migration.readLegacySessionMetadataFailed",
            &[("error", &error.to_string())],
        ))
    })?;
    serde_json::from_str(&content).map_err(|error| {
        MigrationError::StepFailed(t_with_params(
            "migration.parseLegacySessionMetadataFailed",
            &[("error", &error.to_string())],
        ))
    })
}

fn verify_session_metadata(
    plan: &LegacyDataMigrationPlan,
    sessions: &[LegacySessionMetadata],
    verification: &mut LegacyDataMigrationVerification,
) -> Result<(), MigrationError> {
    let storage = SessionStorage::new(plan.target_sessions_root.clone()).map_err(|error| {
        MigrationError::StepFailed(t_with_params(
            "migration.createTargetSessionStorageFailed",
            &[("error", &error.to_string())],
        ))
    })?;
    for legacy in sessions {
        let source = plan
            .legacy_data_root
            .join("sessions")
            .join(&legacy.file_name);
        let metadata = read_session_metadata(&source)?;
        let target = storage.metadata_path(&metadata.session_id);
        if !target.is_file() {
            verification.missing_targets.push(target);
            continue;
        }
        let target_metadata: SessionMetadata = fs::read_to_string(&target)
            .map_err(|error| {
                MigrationError::StepFailed(t_with_params(
                    "migration.readTargetSessionMetadataFailed",
                    &[("error", &error.to_string())],
                ))
            })
            .and_then(|content| {
                serde_json::from_str(&content).map_err(|error| {
                    MigrationError::StepFailed(t_with_params(
                        "migration.parseTargetSessionMetadataFailed",
                        &[("error", &error.to_string())],
                    ))
                })
            })?;
        if session_metadata_legacy_fields_match(&metadata, &target_metadata) {
            verification.sessions_verified += 1;
        } else {
            verification.mismatched_targets.push(target);
        }
    }
    Ok(())
}

fn session_metadata_legacy_fields_match(
    expected: &SessionMetadata,
    actual: &SessionMetadata,
) -> bool {
    expected.session_id == actual.session_id
        && expected.legacy_pid == actual.legacy_pid
        && expected.legacy_cwd == actual.legacy_cwd
        && expected.legacy_kind == actual.legacy_kind
        && expected.legacy_entrypoint == actual.legacy_entrypoint
        && expected.legacy_started_at == actual.legacy_started_at
        && expected
            .legacy_extra
            .iter()
            .all(|(key, value)| actual.legacy_extra.get(key) == Some(value))
}

fn migrate_prompt_history(
    plan: &LegacyDataMigrationPlan,
    report: &mut LegacyDataMigrationReport,
) -> Result<(), MigrationError> {
    let source = plan.legacy_data_root.join("history.jsonl");
    if !source.is_file() {
        return Ok(());
    }
    let target = plan.target_config_root.join("history.jsonl");
    let content = fs::read_to_string(&source).map_err(|error| {
        MigrationError::StepFailed(t_with_params(
            "migration.readLegacyHistoryFailed",
            &[("error", &error.to_string())],
        ))
    })?;
    if write_text_if_changed(&target, &content, plan, report, "prompt history")? {
        report.prompt_history_migrated = true;
    }
    Ok(())
}

fn verify_prompt_history(
    plan: &LegacyDataMigrationPlan,
    verification: &mut LegacyDataMigrationVerification,
) -> Result<(), MigrationError> {
    let source = plan.legacy_data_root.join("history.jsonl");
    if !source.is_file() {
        return Ok(());
    }
    let target = plan.target_config_root.join("history.jsonl");
    if verify_same_bytes(&source, &target, verification)? {
        verification.prompt_history_verified = true;
    }
    Ok(())
}

fn migrate_paste_cache(
    plan: &LegacyDataMigrationPlan,
    report: &mut LegacyDataMigrationReport,
) -> Result<(), MigrationError> {
    let history_path = plan.legacy_data_root.join("history.jsonl");
    if !history_path.is_file() {
        return Ok(());
    }

    let hashes = collect_prompt_history_content_hashes(&history_path)?;
    if hashes.is_empty() {
        return Ok(());
    }

    for hash in hashes {
        let source = plan
            .legacy_data_root
            .join("paste-cache")
            .join(format!("{hash}.txt"));
        let target = plan
            .target_config_root
            .join("paste-cache")
            .join(format!("{hash}.txt"));
        if !source.is_file() {
            report.paste_cache_missing += 1;
            report
                .actions
                .push(format!("missing paste-cache: {}", source.display()));
            continue;
        }

        let content = fs::read(&source).map_err(|error| {
            MigrationError::StepFailed(t_with_params(
                "migration.readLegacyPasteCacheFailed",
                &[("error", &error.to_string())],
            ))
        })?;
        if write_bytes_if_changed(&target, &content, plan, report, "paste-cache")? {
            report.paste_cache_migrated += 1;
        } else {
            report.paste_cache_skipped += 1;
        }
    }

    Ok(())
}

fn verify_paste_cache(
    plan: &LegacyDataMigrationPlan,
    verification: &mut LegacyDataMigrationVerification,
) -> Result<(), MigrationError> {
    let history_path = plan.legacy_data_root.join("history.jsonl");
    if !history_path.is_file() {
        return Ok(());
    }
    for hash in collect_prompt_history_content_hashes(&history_path)? {
        let source = plan
            .legacy_data_root
            .join("paste-cache")
            .join(format!("{hash}.txt"));
        if !source.is_file() {
            continue;
        }
        let target = plan
            .target_config_root
            .join("paste-cache")
            .join(format!("{hash}.txt"));
        if verify_same_bytes(&source, &target, verification)? {
            verification.paste_cache_verified += 1;
        }
    }
    Ok(())
}

fn collect_prompt_history_content_hashes(
    history_path: &Path,
) -> Result<Vec<String>, MigrationError> {
    let content = fs::read_to_string(history_path).map_err(|error| {
        MigrationError::StepFailed(t_with_params(
            "migration.readLegacyHistoryFailed",
            &[("error", &error.to_string())],
        ))
    })?;
    let mut hashes = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        collect_content_hashes_from_value(&value, &mut hashes);
    }
    hashes.sort();
    hashes.dedup();
    Ok(hashes)
}

fn collect_content_hashes_from_value(value: &Value, hashes: &mut Vec<String>) {
    let Some(pasted_contents) = value.get("pastedContents").and_then(Value::as_object) else {
        return;
    };
    for pasted_content in pasted_contents.values() {
        let Some(hash) = pasted_content.get("contentHash").and_then(Value::as_str) else {
            continue;
        };
        if is_valid_paste_hash(hash) {
            hashes.push(hash.to_string());
        }
    }
}

fn is_valid_paste_hash(hash: &str) -> bool {
    !hash.is_empty() && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn migrate_settings(
    plan: &LegacyDataMigrationPlan,
    report: &mut LegacyDataMigrationReport,
) -> Result<(), MigrationError> {
    for file_name in ["settings.json", "settings.local.json"] {
        let source = plan.legacy_data_root.join(file_name);
        if !source.is_file() {
            continue;
        }
        let target = plan.target_config_root.join(file_name);
        let content = fs::read_to_string(&source).map_err(|error| {
            MigrationError::StepFailed(t_with_params(
                "migration.readLegacyFileFailed",
                &[("file", file_name), ("error", &error.to_string())],
            ))
        })?;
        if write_text_if_changed(&target, &content, plan, report, file_name)? {
            report.settings_migrated.push(file_name.to_string());
        }
    }
    Ok(())
}

fn verify_settings(
    plan: &LegacyDataMigrationPlan,
    verification: &mut LegacyDataMigrationVerification,
) -> Result<(), MigrationError> {
    for file_name in ["settings.json", "settings.local.json"] {
        let source = plan.legacy_data_root.join(file_name);
        if !source.is_file() {
            continue;
        }
        let target = plan.target_config_root.join(file_name);
        if verify_same_bytes(&source, &target, verification)? {
            verification.settings_verified.push(file_name.to_string());
        }
    }
    Ok(())
}

fn migrate_project_transcripts(
    plan: &LegacyDataMigrationPlan,
    report: &mut LegacyDataMigrationReport,
) -> Result<(), MigrationError> {
    let projects_dir = plan.legacy_data_root.join("projects");
    if !projects_dir.exists() {
        return Ok(());
    }
    let storage = SessionStorage::new(plan.target_sessions_root.clone()).map_err(|error| {
        MigrationError::StepFailed(t_with_params(
            "migration.createTargetSessionStorageFailed",
            &[("error", &error.to_string())],
        ))
    })?;

    for path in collect_jsonl_files(&projects_dir)? {
        let Some(stem) = path.file_stem().and_then(|value| value.to_str()) else {
            report.project_transcripts_skipped += 1;
            continue;
        };
        let Ok(session_id) = SessionId::new(stem.to_string()) else {
            report.project_transcripts_skipped += 1;
            continue;
        };
        let content = fs::read_to_string(&path).map_err(|error| {
            MigrationError::StepFailed(t_with_params(
                "migration.readLegacyProjectTranscriptFailed",
                &[("error", &error.to_string())],
            ))
        })?;
        let transcript = match Transcript::decode_legacy_ts_jsonl_main_chain(&content) {
            Ok(transcript) if !transcript.entries.is_empty() => transcript,
            Ok(_) => {
                report.project_transcripts_skipped += 1;
                continue;
            }
            Err(error) => {
                report.project_transcripts_failed += 1;
                report
                    .project_transcript_failures
                    .push(format!("{}: {error}", path.display()));
                report.actions.push(format!(
                    "failed project transcript: {}: {error}",
                    path.display()
                ));
                continue;
            }
        };
        let target = storage.transcript_path(&session_id);
        if write_text_if_changed(
            &target,
            &transcript.encode_jsonl(),
            plan,
            report,
            "project transcript",
        )? {
            report.project_transcripts_migrated += 1;
        } else {
            report.project_transcripts_skipped += 1;
        }
    }
    Ok(())
}

fn verify_project_transcripts(
    plan: &LegacyDataMigrationPlan,
    verification: &mut LegacyDataMigrationVerification,
) -> Result<(), MigrationError> {
    let projects_dir = plan.legacy_data_root.join("projects");
    if !projects_dir.exists() {
        return Ok(());
    }
    let storage = SessionStorage::new(plan.target_sessions_root.clone()).map_err(|error| {
        MigrationError::StepFailed(t_with_params(
            "migration.createTargetSessionStorageFailed",
            &[("error", &error.to_string())],
        ))
    })?;
    for path in collect_jsonl_files(&projects_dir)? {
        let Some(stem) = path.file_stem().and_then(|value| value.to_str()) else {
            verification.transform_failures.push(path);
            continue;
        };
        let Ok(session_id) = SessionId::new(stem.to_string()) else {
            verification.transform_failures.push(path);
            continue;
        };
        let content = fs::read_to_string(&path).map_err(|error| {
            MigrationError::StepFailed(t_with_params(
                "migration.readLegacyProjectTranscriptFailed",
                &[("error", &error.to_string())],
            ))
        })?;
        let transcript = match Transcript::decode_legacy_ts_jsonl_main_chain(&content) {
            Ok(transcript) if !transcript.entries.is_empty() => transcript,
            Ok(_) => continue,
            Err(_) => {
                verification.transform_failures.push(path);
                continue;
            }
        };
        let target = storage.transcript_path(&session_id);
        if !target.is_file() {
            verification.missing_targets.push(target);
            continue;
        }
        let target_content = fs::read_to_string(&target).map_err(|error| {
            MigrationError::StepFailed(t_with_params(
                "migration.readTargetProjectTranscriptFailed",
                &[("error", &error.to_string())],
            ))
        })?;
        if target_content == transcript.encode_jsonl() {
            verification.project_transcripts_verified += 1;
        } else {
            verification.mismatched_targets.push(target);
        }
    }
    Ok(())
}

fn migrate_legacy_data_directories(
    plan: &LegacyDataMigrationPlan,
    report: &mut LegacyDataMigrationReport,
) -> Result<(), MigrationError> {
    for directory_name in LEGACY_DATA_DIRECTORIES {
        let source_root = plan.legacy_data_root.join(directory_name);
        if !source_root.is_dir() {
            continue;
        }

        let mut migrated_in_directory = false;
        for source in collect_regular_files(&source_root)? {
            let relative = source.strip_prefix(&source_root).map_err(|error| {
                MigrationError::StepFailed(t_with_params(
                    "migration.computeLegacyRelativePathFailed",
                    &[("directory", directory_name), ("error", &error.to_string())],
                ))
            })?;
            if !is_safe_relative_path(relative) {
                report.legacy_directory_files_failed += 1;
                report.actions.push(format!(
                    "skip unsafe legacy data file: {}",
                    source.display()
                ));
                continue;
            }

            let target = plan.target_config_root.join(directory_name).join(relative);
            let content = fs::read(&source).map_err(|error| {
                MigrationError::StepFailed(t_with_params(
                    "migration.readLegacyDataFileFailed",
                    &[("directory", directory_name), ("error", &error.to_string())],
                ))
            })?;
            if write_bytes_if_changed(&target, &content, plan, report, directory_name)? {
                report.legacy_directory_files_migrated += 1;
                migrated_in_directory = true;
            } else {
                report.legacy_directory_files_skipped += 1;
            }
        }

        if migrated_in_directory
            && !report
                .legacy_directories_migrated
                .iter()
                .any(|existing| existing == directory_name)
        {
            report
                .legacy_directories_migrated
                .push(directory_name.to_string());
        }
    }
    Ok(())
}

fn verify_legacy_data_directories(
    plan: &LegacyDataMigrationPlan,
    verification: &mut LegacyDataMigrationVerification,
) -> Result<(), MigrationError> {
    for directory_name in LEGACY_DATA_DIRECTORIES {
        let source_root = plan.legacy_data_root.join(directory_name);
        if !source_root.is_dir() {
            continue;
        }
        for source in collect_regular_files(&source_root)? {
            let relative = source.strip_prefix(&source_root).map_err(|error| {
                MigrationError::StepFailed(t_with_params(
                    "migration.computeLegacyRelativePathFailed",
                    &[("directory", directory_name), ("error", &error.to_string())],
                ))
            })?;
            if !is_safe_relative_path(relative) {
                verification.transform_failures.push(source);
                continue;
            }
            let target = plan.target_config_root.join(directory_name).join(relative);
            if verify_same_bytes(&source, &target, verification)? {
                verification.legacy_directory_files_verified += 1;
            }
        }
    }
    Ok(())
}

fn verify_same_bytes(
    source: &Path,
    target: &Path,
    verification: &mut LegacyDataMigrationVerification,
) -> Result<bool, MigrationError> {
    if !target.is_file() {
        verification.missing_targets.push(target.to_path_buf());
        return Ok(false);
    }
    let source_bytes = fs::read(source).map_err(|error| {
        MigrationError::StepFailed(t_with_params(
            "migration.readLegacyDataFileFailed",
            &[("directory", ""), ("error", &error.to_string())],
        ))
    })?;
    let target_bytes = fs::read(target).map_err(|error| {
        MigrationError::StepFailed(t_with_params(
            "migration.readTargetDataFileFailed",
            &[("error", &error.to_string())],
        ))
    })?;
    if source_bytes == target_bytes {
        Ok(true)
    } else {
        verification.mismatched_targets.push(target.to_path_buf());
        Ok(false)
    }
}

fn collect_jsonl_files(root: &Path) -> Result<Vec<PathBuf>, MigrationError> {
    let mut files = Vec::new();
    collect_jsonl_files_into(root, &mut files)?;
    files.sort();
    Ok(files)
}

fn collect_jsonl_files_into(root: &Path, files: &mut Vec<PathBuf>) -> Result<(), MigrationError> {
    let entries = fs::read_dir(root).map_err(|error| {
        MigrationError::StepFailed(t_with_params(
            "migration.readLegacyProjectsTranscriptDirFailed",
            &[("error", &error.to_string())],
        ))
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| {
            MigrationError::StepFailed(t_with_params(
                "migration.readLegacyProjectsTranscriptEntryFailed",
                &[("error", &error.to_string())],
            ))
        })?;
        let path = entry.path();
        if path.is_dir() {
            collect_jsonl_files_into(&path, files)?;
        } else if is_jsonl_file(&path) {
            files.push(path);
        }
    }
    Ok(())
}

fn collect_regular_files(root: &Path) -> Result<Vec<PathBuf>, MigrationError> {
    let mut files = Vec::new();
    collect_regular_files_into(root, &mut files)?;
    files.sort();
    Ok(files)
}

fn collect_regular_files_into(root: &Path, files: &mut Vec<PathBuf>) -> Result<(), MigrationError> {
    let entries = fs::read_dir(root).map_err(|error| {
        MigrationError::StepFailed(t_with_params(
            "migration.readLegacyDataDirFailed",
            &[("error", &error.to_string())],
        ))
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| {
            MigrationError::StepFailed(t_with_params(
                "migration.readLegacyDataEntryFailed",
                &[("error", &error.to_string())],
            ))
        })?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            MigrationError::StepFailed(t_with_params(
                "migration.readLegacyDataEntryMetadataFailed",
                &[("error", &error.to_string())],
            ))
        })?;
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            collect_regular_files_into(&path, files)?;
        } else if file_type.is_file() {
            files.push(path);
        }
    }
    Ok(())
}

fn is_safe_relative_path(path: &Path) -> bool {
    path.components()
        .all(|component| matches!(component, std::path::Component::Normal(_)))
}

fn write_text_if_changed(
    target: &Path,
    content: &str,
    plan: &LegacyDataMigrationPlan,
    report: &mut LegacyDataMigrationReport,
    label: &str,
) -> Result<bool, MigrationError> {
    if target.is_file() {
        let existing = fs::read_to_string(target).map_err(|error| {
            MigrationError::StepFailed(t_with_params(
                "migration.readTargetLabelFailed",
                &[("label", label), ("error", &error.to_string())],
            ))
        })?;
        if existing == content {
            report
                .actions
                .push(format!("skip unchanged {label}: {}", target.display()));
            return Ok(false);
        }
        if !plan.overwrite {
            report
                .actions
                .push(format!("skip existing {label}: {}", target.display()));
            return Ok(false);
        }
    }

    report
        .actions
        .push(format!("write {label}: {}", target.display()));
    if plan.dry_run {
        return Ok(true);
    }

    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            MigrationError::StepFailed(t_with_params(
                "migration.createTargetLabelDirFailed",
                &[("label", label), ("error", &error.to_string())],
            ))
        })?;
    }
    atomic_write_text(target, content).map_err(|error| {
        MigrationError::StepFailed(t_with_params(
            "migration.writeTargetLabelFailed",
            &[("label", label), ("error", &error.to_string())],
        ))
    })?;
    Ok(true)
}

fn write_bytes_if_changed(
    target: &Path,
    content: &[u8],
    plan: &LegacyDataMigrationPlan,
    report: &mut LegacyDataMigrationReport,
    label: &str,
) -> Result<bool, MigrationError> {
    if target.is_file() {
        let existing = fs::read(target).map_err(|error| {
            MigrationError::StepFailed(t_with_params(
                "migration.readTargetLabelFailed",
                &[("label", label), ("error", &error.to_string())],
            ))
        })?;
        if existing == content {
            report
                .actions
                .push(format!("skip unchanged {label}: {}", target.display()));
            return Ok(false);
        }
        if !plan.overwrite {
            report
                .actions
                .push(format!("skip existing {label}: {}", target.display()));
            return Ok(false);
        }
    }

    report
        .actions
        .push(format!("write {label}: {}", target.display()));
    if plan.dry_run {
        return Ok(true);
    }

    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            MigrationError::StepFailed(t_with_params(
                "migration.createTargetLabelDirFailed",
                &[("label", label), ("error", &error.to_string())],
            ))
        })?;
    }
    fs::write(target, content).map_err(|error| {
        MigrationError::StepFailed(t_with_params(
            "migration.writeTargetLabelFailed",
            &[("label", label), ("error", &error.to_string())],
        ))
    })?;
    Ok(true)
}

fn count_jsonl_lines(path: &Path) -> Result<usize, MigrationError> {
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => {
            return Err(MigrationError::StepFailed(format!(
                "读取旧 history.jsonl 失败：{error}"
            )));
        }
    };

    Ok(content
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count())
}

fn count_child_dirs(path: &Path) -> Result<usize, MigrationError> {
    if !path.exists() {
        return Ok(0);
    }
    let entries = fs::read_dir(path).map_err(|error| {
        MigrationError::StepFailed(t_with_params(
            "migration.readLegacyProjectsDirFailed",
            &[("error", &error.to_string())],
        ))
    })?;
    let mut count = 0;
    for entry in entries {
        let entry = entry.map_err(|error| {
            MigrationError::StepFailed(t_with_params(
                "migration.readLegacyProjectEntryFailed",
                &[("error", &error.to_string())],
            ))
        })?;
        if entry.path().is_dir() {
            count += 1;
        }
    }
    Ok(count)
}

fn is_json_file(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
}

fn is_jsonl_file(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("jsonl"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(prefix: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("{prefix}-{nonce}"))
    }

    #[test]
    fn audits_legacy_bin_data_shape() {
        let root = temp_root("poem-migration-legacy-data");
        fs::create_dir_all(root.join("sessions")).unwrap();
        fs::create_dir_all(root.join("projects").join("D--Desktop-PoemAI-PoemAI")).unwrap();
        fs::write(root.join("settings.json"), "{}").unwrap();
        fs::write(root.join("settings.local.json"), "{}").unwrap();
        fs::write(
            root.join("history.jsonl"),
            "{\"display\":\"hello\",\"timestamp\":1}\n\n{\"display\":\"again\",\"timestamp\":2}\n",
        )
        .unwrap();
        fs::write(
            root.join("sessions").join("3952.json"),
            r#"{"pid":3952,"sessionId":"5a34d132-d2c5-4981-8f73-ebd24fed95b4","cwd":"D:\\Desktop\\PoemAI\\PoemAI\\dist","startedAt":1777200708182,"kind":"interactive","entrypoint":"cli"}"#,
        )
        .unwrap();

        let audit = audit_legacy_data_root(&root).unwrap();

        assert_eq!(audit.session_count(), 1);
        assert_eq!(audit.prompt_history_entries, 2);
        assert_eq!(audit.project_dirs, 1);
        assert!(audit.has_settings_json);
        assert!(audit.has_settings_local_json);
        assert_eq!(audit.session_metadata_files[0].file_name, "3952.json");
        assert_eq!(audit.session_metadata_files[0].pid, Some(3952));
        assert_eq!(
            audit.session_metadata_files[0]
                .started_at
                .as_ref()
                .and_then(Value::as_u64),
            Some(1777200708182)
        );
    }

    #[test]
    fn executes_session_history_settings_and_transcript_migration() {
        let legacy = temp_root("poem-migration-exec-legacy");
        let target_config = temp_root("poem-migration-exec-config");
        let target_sessions = temp_root("poem-migration-exec-sessions");
        fs::create_dir_all(legacy.join("sessions")).unwrap();
        fs::create_dir_all(legacy.join("projects").join("D--repo")).unwrap();
        fs::create_dir_all(legacy.join("paste-cache")).unwrap();
        fs::write(
            legacy.join("sessions").join("3952.json"),
            r#"{"pid":3952,"sessionId":"legacy-session","cwd":"D:\\repo","startedAt":1777200708182,"kind":"interactive","entrypoint":"cli","customFlag":true}"#,
        )
        .unwrap();
        fs::write(
            legacy.join("paste-cache").join("b94d27b9934d3e08.txt"),
            "large pasted text",
        )
        .unwrap();
        fs::write(
            legacy.join("history.jsonl"),
            "{\"display\":\"hello\",\"pastedContents\":{\"1\":{\"id\":1,\"type\":\"text\",\"contentHash\":\"b94d27b9934d3e08\"}},\"timestamp\":1,\"project\":\"D:\\\\repo\",\"sessionId\":\"legacy-session\"}\n",
        )
        .unwrap();
        fs::write(legacy.join("settings.json"), "{\"theme\":\"dark\"}\n").unwrap();
        fs::write(legacy.join("settings.local.json"), "{\"brief\":true}\n").unwrap();
        fs::write(
            legacy
                .join("projects")
                .join("D--repo")
                .join("legacy-session.jsonl"),
            r#"
{"type":"user","uuid":"root","parentUuid":null,"timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"root prompt"}}
{"type":"assistant","uuid":"old-leaf","parentUuid":"root","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"old answer"}}
{"type":"assistant","uuid":"new-leaf","parentUuid":"root","timestamp":"2026-06-05T00:02:00.000Z","message":{"role":"assistant","content":"new answer"}}
"#,
        )
        .unwrap();

        let plan = LegacyDataMigrationPlan::new(&legacy, &target_config, &target_sessions);
        let report = execute_legacy_data_migration(&plan).unwrap();

        assert!(report.migrated_anything());
        assert_eq!(report.sessions_migrated, 1);
        assert!(report.prompt_history_migrated);
        assert_eq!(report.paste_cache_migrated, 1);
        assert_eq!(report.paste_cache_skipped, 0);
        assert_eq!(report.paste_cache_missing, 0);
        assert_eq!(
            report.settings_migrated,
            vec!["settings.json", "settings.local.json"]
        );
        assert_eq!(report.project_transcripts_migrated, 1);

        let metadata_text =
            fs::read_to_string(target_sessions.join("legacy-session").join("metadata.json"))
                .unwrap();
        let metadata: SessionMetadata = serde_json::from_str(&metadata_text).unwrap();
        assert_eq!(metadata.legacy_pid, Some(3952));
        assert_eq!(
            metadata.legacy_started_at.as_ref().and_then(Value::as_u64),
            Some(1777200708182)
        );
        assert_eq!(
            metadata
                .legacy_extra
                .get("customFlag")
                .and_then(Value::as_bool),
            Some(true)
        );
        assert_eq!(
            fs::read_to_string(target_config.join("history.jsonl")).unwrap(),
            fs::read_to_string(legacy.join("history.jsonl")).unwrap()
        );
        assert_eq!(
            fs::read_to_string(
                target_config
                    .join("paste-cache")
                    .join("b94d27b9934d3e08.txt")
            )
            .unwrap(),
            "large pasted text"
        );
        assert_eq!(
            fs::read_to_string(target_config.join("settings.local.json")).unwrap(),
            "{\"brief\":true}\n"
        );

        let migrated_transcript = fs::read_to_string(
            target_sessions
                .join("legacy-session")
                .join("transcript.jsonl"),
        )
        .unwrap();
        let transcript = Transcript::decode_jsonl(&migrated_transcript).unwrap();
        assert_eq!(transcript.entries.len(), 2);
        assert_eq!(transcript.entries[0].text, "user:root prompt");
        assert_eq!(transcript.entries[1].text, "assistant:new answer");

        let second_report = execute_legacy_data_migration(&plan).unwrap();
        assert_eq!(second_report.sessions_migrated, 0);
        assert_eq!(second_report.sessions_skipped, 1);
        assert!(!second_report.prompt_history_migrated);
        assert_eq!(second_report.paste_cache_migrated, 0);
        assert_eq!(second_report.paste_cache_skipped, 1);
        assert_eq!(second_report.project_transcripts_migrated, 0);

        let verification = verify_legacy_data_migration(&plan).unwrap();
        assert!(
            verification.is_complete(),
            "verification failed: {verification:#?}"
        );
        assert_eq!(verification.sessions_verified, 1);
        assert!(verification.prompt_history_verified);
        assert_eq!(verification.paste_cache_verified, 1);
        assert_eq!(
            verification.settings_verified,
            vec!["settings.json", "settings.local.json"]
        );
        assert_eq!(verification.project_transcripts_verified, 1);
    }

    #[test]
    fn migrates_only_referenced_paste_cache_hashes() {
        let legacy = temp_root("poem-migration-paste-legacy");
        let target_config = temp_root("poem-migration-paste-config");
        let target_sessions = temp_root("poem-migration-paste-sessions");
        fs::create_dir_all(legacy.join("paste-cache")).unwrap();
        fs::write(
            legacy.join("paste-cache").join("1111111111111111.txt"),
            "first paste",
        )
        .unwrap();
        fs::write(
            legacy.join("paste-cache").join("2222222222222222.txt"),
            b"second paste\r\nwith bytes",
        )
        .unwrap();
        fs::write(
            legacy.join("paste-cache").join("9999999999999999.txt"),
            "unreferenced paste",
        )
        .unwrap();
        fs::write(
            legacy.join("history.jsonl"),
            concat!(
                "{\"display\":\"hash one\",\"pastedContents\":{\"1\":{\"id\":1,\"type\":\"text\",\"contentHash\":\"1111111111111111\"}},\"timestamp\":1,\"project\":\"D:\\\\repo\"}\n",
                "{\"display\":\"hash duplicate and inline\",\"pastedContents\":{\"1\":{\"id\":1,\"type\":\"text\",\"contentHash\":\"1111111111111111\"},\"2\":{\"id\":2,\"type\":\"text\",\"content\":\"small\"}},\"timestamp\":2,\"project\":\"D:\\\\repo\"}\n",
                "{\"display\":\"hash two\",\"pastedContents\":{\"1\":{\"id\":1,\"type\":\"text\",\"contentHash\":\"2222222222222222\"}},\"timestamp\":3,\"project\":\"D:\\\\repo\"}\n",
                "{\"display\":\"missing\",\"pastedContents\":{\"1\":{\"id\":1,\"type\":\"text\",\"contentHash\":\"3333333333333333\"}},\"timestamp\":4,\"project\":\"D:\\\\repo\"}\n",
                "{\"display\":\"invalid\",\"pastedContents\":{\"1\":{\"id\":1,\"type\":\"text\",\"contentHash\":\"..\\\\escape\"}},\"timestamp\":5,\"project\":\"D:\\\\repo\"}\n",
                "{not-json}\n",
            ),
        )
        .unwrap();

        let plan = LegacyDataMigrationPlan::new(&legacy, &target_config, &target_sessions);
        let report = execute_legacy_data_migration(&plan).unwrap();

        assert_eq!(report.paste_cache_migrated, 2);
        assert_eq!(report.paste_cache_skipped, 0);
        assert_eq!(report.paste_cache_missing, 1);
        assert_eq!(
            fs::read_to_string(
                target_config
                    .join("paste-cache")
                    .join("1111111111111111.txt")
            )
            .unwrap(),
            "first paste"
        );
        assert_eq!(
            fs::read(
                target_config
                    .join("paste-cache")
                    .join("2222222222222222.txt")
            )
            .unwrap(),
            b"second paste\r\nwith bytes"
        );
        assert!(
            !target_config
                .join("paste-cache")
                .join("3333333333333333.txt")
                .exists()
        );
        assert!(
            !target_config
                .join("paste-cache")
                .join("9999999999999999.txt")
                .exists()
        );

        let second_report = execute_legacy_data_migration(&plan).unwrap();
        assert_eq!(second_report.paste_cache_migrated, 0);
        assert_eq!(second_report.paste_cache_skipped, 2);
        assert_eq!(second_report.paste_cache_missing, 1);
    }

    #[test]
    fn paste_cache_respects_overwrite_false() {
        let legacy = temp_root("poem-migration-paste-overwrite-legacy");
        let target_config = temp_root("poem-migration-paste-overwrite-config");
        let target_sessions = temp_root("poem-migration-paste-overwrite-sessions");
        fs::create_dir_all(legacy.join("paste-cache")).unwrap();
        fs::create_dir_all(target_config.join("paste-cache")).unwrap();
        fs::write(
            legacy.join("paste-cache").join("aaaaaaaaaaaaaaaa.txt"),
            "source paste",
        )
        .unwrap();
        fs::write(
            target_config
                .join("paste-cache")
                .join("aaaaaaaaaaaaaaaa.txt"),
            "existing paste",
        )
        .unwrap();
        fs::write(
            legacy.join("history.jsonl"),
            "{\"display\":\"hash\",\"pastedContents\":{\"1\":{\"id\":1,\"type\":\"text\",\"contentHash\":\"aaaaaaaaaaaaaaaa\"}},\"timestamp\":1,\"project\":\"D:\\\\repo\"}\n",
        )
        .unwrap();

        let plan = LegacyDataMigrationPlan::new(&legacy, &target_config, &target_sessions)
            .overwrite(false);
        let report = execute_legacy_data_migration(&plan).unwrap();

        assert_eq!(report.paste_cache_migrated, 0);
        assert_eq!(report.paste_cache_skipped, 1);
        assert_eq!(
            fs::read_to_string(
                target_config
                    .join("paste-cache")
                    .join("aaaaaaaaaaaaaaaa.txt")
            )
            .unwrap(),
            "existing paste"
        );
        assert!(report.actions.iter().any(|action| {
            action.contains("skip existing paste-cache") && action.contains("aaaaaaaaaaaaaaaa.txt")
        }));
    }

    #[test]
    fn migrates_legacy_data_directories_byte_for_byte() {
        let legacy = temp_root("poem-migration-dirs-legacy");
        let target_config = temp_root("poem-migration-dirs-config");
        let target_sessions = temp_root("poem-migration-dirs-sessions");
        fs::create_dir_all(legacy.join("plans")).unwrap();
        fs::create_dir_all(legacy.join("tasks").join("task-one")).unwrap();
        fs::create_dir_all(legacy.join("skills").join("design").join("references")).unwrap();
        fs::create_dir_all(legacy.join("plugins").join("regular-plugin")).unwrap();
        fs::create_dir_all(legacy.join("cowork_plugins").join("team-plugin")).unwrap();
        fs::write(legacy.join("plans").join("plan.md"), "# plan\n").unwrap();
        fs::write(
            legacy.join("tasks").join("task-one").join("state.json"),
            b"{\"status\":\"running\"}\r\n",
        )
        .unwrap();
        fs::write(
            legacy
                .join("skills")
                .join("design")
                .join("references")
                .join("guide.md"),
            "skill reference",
        )
        .unwrap();
        fs::write(
            legacy
                .join("plugins")
                .join("regular-plugin")
                .join("plugin.json"),
            b"{\"name\":\"regular-plugin\"}\n",
        )
        .unwrap();
        fs::write(
            legacy
                .join("cowork_plugins")
                .join("team-plugin")
                .join("plugin.json"),
            b"{\"name\":\"team-plugin\"}\n",
        )
        .unwrap();

        let plan = LegacyDataMigrationPlan::new(&legacy, &target_config, &target_sessions);
        let report = execute_legacy_data_migration(&plan).unwrap();

        assert_eq!(report.legacy_directory_files_migrated, 5);
        assert_eq!(report.legacy_directory_files_skipped, 0);
        assert_eq!(report.legacy_directory_files_failed, 0);
        assert_eq!(
            report.legacy_directories_migrated,
            vec![
                "plans".to_string(),
                "tasks".to_string(),
                "skills".to_string(),
                "plugins".to_string(),
                "cowork_plugins".to_string()
            ]
        );
        assert_eq!(
            fs::read_to_string(target_config.join("plans").join("plan.md")).unwrap(),
            "# plan\n"
        );
        assert_eq!(
            fs::read(
                target_config
                    .join("tasks")
                    .join("task-one")
                    .join("state.json")
            )
            .unwrap(),
            b"{\"status\":\"running\"}\r\n"
        );
        assert_eq!(
            fs::read_to_string(
                target_config
                    .join("skills")
                    .join("design")
                    .join("references")
                    .join("guide.md")
            )
            .unwrap(),
            "skill reference"
        );
        assert_eq!(
            fs::read(
                target_config
                    .join("plugins")
                    .join("regular-plugin")
                    .join("plugin.json")
            )
            .unwrap(),
            b"{\"name\":\"regular-plugin\"}\n"
        );
        assert_eq!(
            fs::read(
                target_config
                    .join("cowork_plugins")
                    .join("team-plugin")
                    .join("plugin.json")
            )
            .unwrap(),
            b"{\"name\":\"team-plugin\"}\n"
        );

        let second_report = execute_legacy_data_migration(&plan).unwrap();
        assert_eq!(second_report.legacy_directory_files_migrated, 0);
        assert_eq!(second_report.legacy_directory_files_skipped, 5);

        let verification = verify_legacy_data_migration(&plan).unwrap();
        assert!(verification.is_complete());
        assert_eq!(verification.legacy_directory_files_verified, 5);
    }

    #[test]
    fn legacy_data_directories_respect_dry_run_and_overwrite_false() {
        let legacy = temp_root("poem-migration-dirs-flags-legacy");
        let target_config = temp_root("poem-migration-dirs-flags-config");
        let target_sessions = temp_root("poem-migration-dirs-flags-sessions");
        fs::create_dir_all(legacy.join("todos")).unwrap();
        fs::write(legacy.join("todos").join("list.json"), "[\"source\"]").unwrap();

        let dry_plan =
            LegacyDataMigrationPlan::new(&legacy, &target_config, &target_sessions).dry_run(true);
        let dry_report = execute_legacy_data_migration(&dry_plan).unwrap();

        assert_eq!(dry_report.legacy_directory_files_migrated, 1);
        assert!(!target_config.exists());
        assert!(
            dry_report
                .actions
                .iter()
                .any(|action| { action.contains("write todos") && action.contains("list.json") })
        );

        fs::create_dir_all(target_config.join("todos")).unwrap();
        fs::write(
            target_config.join("todos").join("list.json"),
            "[\"target\"]",
        )
        .unwrap();
        let no_overwrite_plan =
            LegacyDataMigrationPlan::new(&legacy, &target_config, &target_sessions)
                .overwrite(false);
        let no_overwrite_report = execute_legacy_data_migration(&no_overwrite_plan).unwrap();

        assert_eq!(no_overwrite_report.legacy_directory_files_migrated, 0);
        assert_eq!(no_overwrite_report.legacy_directory_files_skipped, 1);
        assert_eq!(
            fs::read_to_string(target_config.join("todos").join("list.json")).unwrap(),
            "[\"target\"]"
        );
        assert!(no_overwrite_report.actions.iter().any(|action| {
            action.contains("skip existing todos") && action.contains("list.json")
        }));
    }

    #[test]
    fn verifies_missing_and_mismatched_migration_targets() {
        let legacy = temp_root("poem-migration-verify-legacy");
        let target_config = temp_root("poem-migration-verify-config");
        let target_sessions = temp_root("poem-migration-verify-sessions");
        fs::create_dir_all(legacy.join("plans")).unwrap();
        fs::create_dir_all(legacy.join("todos")).unwrap();
        fs::write(legacy.join("plans").join("plan.md"), "expected plan").unwrap();
        fs::write(legacy.join("todos").join("list.json"), "[\"todo\"]").unwrap();

        let plan = LegacyDataMigrationPlan::new(&legacy, &target_config, &target_sessions);
        execute_legacy_data_migration(&plan).unwrap();
        fs::write(target_config.join("plans").join("plan.md"), "changed plan").unwrap();
        fs::remove_file(target_config.join("todos").join("list.json")).unwrap();

        let verification = verify_legacy_data_migration(&plan).unwrap();

        assert!(!verification.is_complete());
        assert!(
            verification
                .mismatched_targets
                .iter()
                .any(|path| path.ends_with(Path::new("plans").join("plan.md")))
        );
        assert!(
            verification
                .missing_targets
                .iter()
                .any(|path| path.ends_with(Path::new("todos").join("list.json")))
        );
    }

    #[test]
    fn dry_run_reports_actions_without_writing() {
        let legacy = temp_root("poem-migration-dry-legacy");
        let target_config = temp_root("poem-migration-dry-config");
        let target_sessions = temp_root("poem-migration-dry-sessions");
        fs::create_dir_all(legacy.join("sessions")).unwrap();
        fs::create_dir_all(legacy.join("paste-cache")).unwrap();
        fs::write(
            legacy.join("sessions").join("123.json"),
            r#"{"pid":123,"sessionId":"dry-session","startedAt":"2026-06-05T00:00:00.000Z"}"#,
        )
        .unwrap();
        fs::write(
            legacy.join("paste-cache").join("b94d27b9934d3e08.txt"),
            "dry paste",
        )
        .unwrap();
        fs::write(
            legacy.join("history.jsonl"),
            "{\"display\":\"hash\",\"pastedContents\":{\"1\":{\"id\":1,\"type\":\"text\",\"contentHash\":\"b94d27b9934d3e08\"}},\"timestamp\":1,\"project\":\"D:\\\\repo\"}\n",
        )
        .unwrap();

        let plan =
            LegacyDataMigrationPlan::new(&legacy, &target_config, &target_sessions).dry_run(true);
        let report = execute_legacy_data_migration(&plan).unwrap();

        assert!(report.dry_run);
        assert_eq!(report.sessions_migrated, 1);
        assert!(report.prompt_history_migrated);
        assert_eq!(report.paste_cache_migrated, 1);
        assert!(!target_sessions.exists());
        assert!(!target_config.exists());
        assert!(report.actions.iter().any(|action| {
            action.contains("write session metadata") && action.contains("dry-session")
        }));
        assert!(report.actions.iter().any(|action| {
            action.contains("write paste-cache") && action.contains("b94d27b9934d3e08.txt")
        }));
    }
}
