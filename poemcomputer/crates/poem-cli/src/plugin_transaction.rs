//! Durable package and settings rollback. Caller holds the plugin-store OS lock.
use super::*;
use poem_i18n::{t, t_with_params};
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u32,
    target: PathBuf,
    recovery: PathBuf,
    staging: PathBuf,
    old_fingerprint: Option<String>,
    new_fingerprint: Option<String>,
    config: Option<Setting>,
    index: Option<Vec<u8>>,
    index_digest: Option<String>,
    #[serde(default)]
    index_ownership: Option<IndexOwnership>,
}
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct IndexOwnership {
    before: index_revision::Snapshot,
    writes: Vec<index_revision::Snapshot>,
    rollback: index_revision::Snapshot,
}
impl IndexOwnership {
    fn authorized(&self) -> Vec<index_revision::Snapshot> {
        let mut writes = self.writes.clone();
        writes.push(self.rollback.clone());
        writes
    }
}
fn index_binding(record: &Record) -> bool {
    let Some(ownership) = &record.index_ownership else {
        return false;
    };
    record.version == 4
        && record
            .index
            .as_deref()
            .map(|bytes| format!("{:x}", Sha256::digest(bytes)))
            == record.index_digest
        && index_revision::valid(&ownership.before, true)
        && ownership.before.digest == record.index_digest
        && index_revision::valid(&ownership.rollback, false)
        && ownership.rollback.digest == record.index_digest
        && ownership.rollback.token != ownership.before.token
        && ownership.writes.len() <= 16
        && ownership.writes.iter().all(|write| {
            index_revision::valid(write, false)
                && write.token != ownership.before.token
                && write.token != ownership.rollback.token
        })
        && ownership
            .writes
            .iter()
            .map(|write| &write.token)
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            == ownership.writes.len()
}
fn index_owned(root: &Path, record: &Record) -> Result<(), CliError> {
    if !index_binding(record) {
        return Err(setting_error(
            "<transaction>",
            t("cli.pluginTransaction.legacyIndexOwnershipUnavailable"),
        ));
    }
    let ownership = record.index_ownership.as_ref().unwrap();
    index_revision::verify_owned(root, &ownership.before, &ownership.authorized())
        .map_err(|e| setting_error("<transaction>", e))?;
    Ok(())
}
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Setting {
    path: PathBuf,
    id: String,
    before: poem_config::commands::PluginSettingSnapshot,
    writes: Vec<poem_config::commands::PluginSettingSnapshot>,
}
impl Setting {
    fn valid(&self) -> bool {
        fn value_ok(value: &Option<Value>) -> bool {
            value.as_ref().is_none_or(|value| {
                value.is_boolean()
                    || value
                        .as_array()
                        .is_some_and(|items| items.iter().all(Value::is_string))
            })
        }
        !self.id.is_empty()
            && self.id.len() <= 256
            && self.writes.len() <= 16
            && (self.before.token == "initial" || Uuid::parse_str(&self.before.token).is_ok())
            && value_ok(&self.before.value)
            && self
                .writes
                .iter()
                .all(|write| Uuid::parse_str(&write.token).is_ok() && value_ok(&write.value))
    }
    fn owns(&self, current: &poem_config::commands::PluginSettingSnapshot) -> bool {
        current == &self.before
            || self.writes.iter().any(|write| write.token == current.token)
                && (current.value == self.before.value
                    || self.writes.iter().any(|write| write.value == current.value))
    }
}
fn setting_error(id: &str, error: impl ToString) -> CliError {
    plugin_load_error(id, error.to_string())
}
fn conflict(id: &str) -> CliError {
    plugin_load_error(id, t("cli.pluginTransaction.settingsConflict"))
}
fn save(path: &Path, record: &Record) -> Result<(), CliError> {
    atomic(
        path,
        &serde_json::to_vec(record).map_err(|e| setting_error("<transaction>", e))?,
    )
}
fn resolved(path: &Path) -> Result<PathBuf, CliError> {
    if path.exists() {
        fs::canonicalize(path)
            .map_err(|e| file_error(path, &t("cli.pluginTransaction.opResolvePath"), e))
    } else {
        Ok(fs::canonicalize(path.parent().ok_or_else(|| {
            plugin_load_error(
                "<transaction>",
                t("cli.pluginTransaction.invalidTransactionPath"),
            )
        })?)
        .map_err(|e| file_error(path, &t("cli.pluginTransaction.opResolveParent"), e))?
        .join(path.file_name().unwrap()))
    }
}
fn bounded(path: &Path) -> Result<Option<Vec<u8>>, CliError> {
    match File::open(path) {
        Ok(file) => {
            let mut bytes = Vec::new();
            file.take(4 * 1024 * 1024 + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| file_error(path, &t("cli.pluginTransaction.opReadSnapshot"), e))?;
            if bytes.len() > 4 * 1024 * 1024 {
                return Err(plugin_load_error(
                    "<transaction>",
                    t("cli.pluginTransaction.metadataBudget"),
                ));
            }
            Ok(Some(bytes))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(file_error(
            path,
            &t("cli.pluginTransaction.opReadSnapshot"),
            e,
        )),
    }
}
#[derive(serde::Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryReport {
    pub pending: bool,
    pub busy: bool,
    pub store: PathBuf,
    pub error: Option<String>,
    pub records: Vec<RecoveryRecord>,
}
#[derive(serde::Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryRecord {
    pub file: String,
    pub record_valid: bool,
    pub error: Option<String>,
    pub target: Option<PathBuf>,
    pub kind: &'static str,
    pub can_preserve_settings: bool,
    pub journal_sha256: Option<String>,
    pub journal_version: Option<u32>,
}
fn diagnostic_bytes(reader: impl Read, budget: &mut u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(*budget + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > *budget {
        return Err(std::io::Error::new(
            std::io::ErrorKind::FileTooLarge,
            "diagnostic_budget_exceeded",
        ));
    }
    *budget -= bytes.len() as u64;
    Ok(bytes)
}
/// Diagnostic metadata only: never export snapshot bytes or previous setting values.
pub(super) fn inspect(root: &Path, expected_settings: Option<&Path>) -> RecoveryReport {
    let root = fs::canonicalize(root).unwrap_or_else(|_| root.into());
    let mut report = RecoveryReport {
        pending: pending(&root),
        busy: false,
        store: root.clone(),
        error: None,
        records: vec![],
    };
    if !report.pending {
        return report;
    }
    if crate::plugin_repair_fence::pending(&root) {
        report.error = Some("repair_in_progress".into());
        return report;
    }
    let directory = root.join(".transactions");
    if safe(&root, &directory).is_err() {
        report.error = Some("unsafe_transaction_directory".into());
        return report;
    }
    let lock = match fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(root.join(".plugin-store.lock"))
    {
        Ok(file) => file,
        Err(_) => {
            report.error = Some("transaction_lock_unavailable".into());
            return report;
        }
    };
    if lock.try_lock().is_err() {
        report.busy = true;
        return report;
    }
    let entries = match fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(_) => {
            report.error = Some("transaction_directory_unreadable".into());
            return report;
        }
    };
    let mut budget = 32u64 * 1024 * 1024;
    for entry in entries {
        let Ok(entry) = entry else {
            report.error = Some("transaction_entry_unreadable".into());
            break;
        };
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        if report.records.len() >= 64 {
            report.error = Some("too_many_transactions".into());
            break;
        }
        let mut diagnostic = RecoveryRecord {
            file: entry.file_name().to_string_lossy().into(),
            record_valid: false,
            error: None,
            target: None,
            kind: if entry.file_name().to_string_lossy().starts_with("group-") {
                "group"
            } else {
                "single"
            },
            can_preserve_settings: false,
            journal_sha256: None,
            journal_version: None,
        };
        if safe(&root, &path).is_err() {
            diagnostic.error = Some("unsafe_record_path".into());
        } else {
            let bytes = match File::open(&path).and_then(|file| diagnostic_bytes(file, &mut budget))
            {
                Ok(bytes) => bytes,
                Err(error) => {
                    diagnostic.error = Some(
                        if error.kind() == std::io::ErrorKind::FileTooLarge {
                            "diagnostic_budget_exceeded"
                        } else {
                            "record_unreadable"
                        }
                        .into(),
                    );
                    report.records.push(diagnostic);
                    if error.kind() == std::io::ErrorKind::FileTooLarge {
                        report.error = Some("diagnostic_budget_exceeded".into());
                        break;
                    }
                    continue;
                }
            };
            diagnostic.journal_sha256 = Some(format!("{:x}", Sha256::digest(&bytes)));
            #[derive(serde::Deserialize)]
            struct Header {
                version: u32,
            }
            diagnostic.journal_version = serde_json::from_slice::<Header>(&bytes)
                .ok()
                .map(|header| header.version);
            if diagnostic.file.starts_with("group-") {
                match crate::plugin_group_transaction::inspect_snapshot_with_held_lock(
                    &root,
                    &lock,
                    &path,
                    &bytes,
                    expected_settings,
                ) {
                    Ok(error) => {
                        diagnostic.record_valid = true;
                        diagnostic.error = error;
                    }
                    Err(reason) => {
                        diagnostic.error = Some(
                            if reason.contains("legacy_index_ownership_unavailable") {
                                "legacy_index_ownership_unavailable"
                            } else {
                                "invalid_group_record_or_context"
                            }
                            .into(),
                        )
                    }
                }
                report.records.push(diagnostic);
                continue;
            }
            let record = serde_json::from_slice::<Record>(&bytes).ok();
            if let Some(record) = record {
                if record.version == 4
                    && index_binding(&record)
                    && [&record.target, &record.recovery, &record.staging]
                        .iter()
                        .all(|path| safe(&root, path).is_ok())
                    && record.target.parent() == Some(root.as_path())
                    && record.staging.parent() == Some(root.as_path())
                    && record.recovery.parent() == Some(root.join(".trash").as_path())
                    && record
                        .index
                        .as_ref()
                        .map(|bytes| format!("{:x}", Sha256::digest(bytes)))
                        == record.index_digest
                {
                    diagnostic.target = Some(record.target.clone());
                    if index_owned(&root, &record).is_err() {
                        diagnostic.record_valid = true;
                        diagnostic.error = Some("index_ownership_conflict".into());
                    } else if record
                        .config
                        .as_ref()
                        .is_some_and(|setting| expected_settings != Some(setting.path.as_path()))
                    {
                        diagnostic.error = Some("different_settings_context".into());
                    } else if record
                        .config
                        .as_ref()
                        .is_some_and(|setting| !setting.valid())
                    {
                        diagnostic.error = Some("invalid_setting_snapshot".into());
                    } else if let Some(setting) = &record.config {
                        diagnostic.can_preserve_settings = true;
                        match poem_config::commands::PluginSettingGuard::lock(
                            &setting.path,
                            &setting.id,
                        )
                        .and_then(|guard| guard.snapshot())
                        {
                            Ok(current) if setting.owns(&current) => diagnostic.record_valid = true,
                            Ok(_) => {
                                diagnostic.record_valid = true;
                                diagnostic.error = Some("settings_conflict".into());
                            }
                            Err(_) => diagnostic.error = Some("settings_unavailable".into()),
                        }
                    } else {
                        diagnostic.record_valid = true;
                    }
                } else {
                    diagnostic.error = Some(
                        if record.version != 4 || record.index_ownership.is_none() {
                            "legacy_index_ownership_unavailable"
                        } else {
                            "invalid_record_layout_or_checksum"
                        }
                        .into(),
                    );
                }
            } else {
                diagnostic.error = Some("malformed_or_unreadable_record".into());
            }
        }
        report.records.push(diagnostic);
    }
    report.records.sort_by(|a, b| a.file.cmp(&b.file));
    if report.records.len() > 1 && report.error.is_none() {
        report.error = Some("multiple_transactions_require_review".into());
    }
    report
}
pub(super) struct Journal {
    path: PathBuf,
}
fn reparse(metadata: &fs::Metadata) -> bool {
    let linked = metadata.file_type().is_symlink();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        return linked || metadata.file_attributes() & 0x400 != 0;
    }
    #[cfg(not(windows))]
    {
        linked
    }
}
fn safe(root: &Path, path: &Path) -> Result<(), CliError> {
    if path.as_os_str().as_encoded_bytes().len() > 32768
        || !path.starts_with(root)
        || path.components().any(|c| matches!(c, Component::ParentDir))
        || path == root
    {
        return Err(plugin_load_error(
            "<transaction>",
            t("cli.pluginTransaction.invalidJournalPath"),
        ));
    }
    for ancestor in path.ancestors().take_while(|p| *p != root) {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) => {
                if reparse(&metadata) {
                    return Err(plugin_load_error(
                        "<transaction>",
                        t("cli.pluginTransaction.reparsePoint"),
                    ));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(file_error(
                    ancestor,
                    &t("cli.pluginTransaction.opValidatePath"),
                    error,
                ));
            }
        }
    }
    Ok(())
}
fn atomic(path: &Path, bytes: &[u8]) -> Result<(), CliError> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap())
        .map_err(|e| file_error(path, &t("cli.pluginTransaction.opStageMetadata"), e))?;
    file.write_all(bytes)
        .and_then(|_| file.as_file().sync_all())
        .map_err(|e| file_error(path, &t("cli.pluginTransaction.opFlushMetadata"), e))?;
    file.persist(path)
        .map_err(|e| file_error(path, &t("cli.pluginTransaction.opPublishMetadata"), e.error))?;
    Ok(())
}
impl Journal {
    pub fn begin(
        root: &Path,
        target: &Path,
        recovery: &Path,
        staging: &Path,
    ) -> Result<Self, CliError> {
        Self::create(root, target, recovery, staging, None)
    }
    pub fn mutation(
        context: &CliContext,
        root: &Path,
        id: &str,
        target: &Path,
        recovery: &Path,
        staging: &Path,
        config_changes: bool,
    ) -> Result<Self, CliError> {
        let setting = if config_changes {
            let path = crate::config::get_config_path_for_source(context, None)?;
            let guard = poem_config::commands::PluginSettingGuard::lock(&path, id)
                .map_err(|e| setting_error(id, e))?;
            let before = guard.snapshot().map_err(|e| setting_error(id, e))?;
            Some(Setting {
                path,
                id: id.into(),
                before,
                writes: vec![],
            })
        } else {
            None
        };
        Self::create(root, target, recovery, staging, setting)
    }
    fn create(
        root: &Path,
        target: &Path,
        recovery: &Path,
        staging: &Path,
        config: Option<Setting>,
    ) -> Result<Self, CliError> {
        let target = resolved(target)?;
        let staging = resolved(staging)?;
        let recovery = resolved(recovery)?;
        for path in [&target, &recovery, &staging] {
            safe(root, path)?;
        }
        let directory = root.join(".transactions");
        safe(root, &directory)?;
        fs::create_dir_all(&directory).map_err(|e| {
            file_error(&directory, &t("cli.pluginTransaction.opCreateDirectory"), e)
        })?;
        let index_path = root.join("installed_plugins.json");
        safe(root, &index_path)?;
        let captured =
            index_revision::capture(root).map_err(|e| setting_error("<transaction>", e))?;
        let index = captured.bytes;
        let index_ownership = IndexOwnership {
            before: captured.state,
            writes: vec![],
            rollback: index_revision::prepare(index.as_deref())
                .map_err(|e| setting_error("<transaction>", e))?,
        };
        let old_fingerprint = target
            .exists()
            .then(|| fingerprint_tree(&target))
            .transpose()?;
        let new_fingerprint = staging
            .exists()
            .then(|| fingerprint_tree(&staging))
            .transpose()?;
        let index_digest = index
            .as_ref()
            .map(|bytes| format!("{:x}", Sha256::digest(bytes)));
        let record = Record {
            version: 4,
            target,
            recovery,
            staging,
            old_fingerprint,
            new_fingerprint,
            config,
            index,
            index_digest,
            index_ownership: Some(index_ownership),
        };
        let path = directory.join(format!("{}.json", Uuid::new_v4()));
        atomic(
            &path,
            &serde_json::to_vec(&record)
                .map_err(|e| plugin_load_error("<transaction>", e.to_string()))?,
        )?;
        Ok(Self { path })
    }
    pub fn write_enabled(
        &self,
        context: &mut CliContext,
        enabled: bool,
    ) -> Result<String, CliError> {
        self.write_enabled_checked(context, enabled, &|| Ok(()))
    }
    pub fn write_enabled_checked(
        &self,
        context: &mut CliContext,
        enabled: bool,
        check: &dyn Fn() -> Result<(), String>,
    ) -> Result<String, CliError> {
        check().map_err(|error| setting_error("<authority>", error))?;
        require_plugin_write(context)?;
        let mut record: Record =
            serde_json::from_slice(&bounded(&self.path)?.ok_or_else(|| {
                setting_error("<transaction>", t("cli.pluginTransaction.missingJournal"))
            })?)
            .map_err(|e| setting_error("<transaction>", e))?;
        let setting = record.config.as_mut().ok_or_else(|| {
            setting_error(
                "<transaction>",
                t("cli.pluginTransaction.journalNoSettingOwnership"),
            )
        })?;
        let path = crate::config::get_config_path_for_source(context, None)?;
        if path != setting.path {
            return Err(setting_error(
                &setting.id,
                t("cli.pluginTransaction.differentSettingsContext"),
            ));
        }
        let mut guard = poem_config::commands::PluginSettingGuard::lock(&path, &setting.id)
            .map_err(|e| setting_error(&setting.id, e))?;
        check().map_err(|error| setting_error(&setting.id, error))?;
        if !setting.owns(
            &guard
                .snapshot()
                .map_err(|e| setting_error(&setting.id, e))?,
        ) {
            return Err(conflict(&setting.id));
        }
        if setting.writes.len() >= 16 {
            return Err(setting_error(
                &setting.id,
                t("cli.pluginTransaction.settingWriteBudget"),
            ));
        }
        let next = guard.prepare(Some(Value::Bool(enabled)));
        setting.writes.push(next.clone());
        let id = setting.id.clone();
        save(&self.path, &record)?;
        checkpoint("config-planned");
        check().map_err(|error| setting_error(&id, error))?;
        guard
            .publish_prepared(&next, || {
                checkpoint("config-versioned");
                Ok(())
            })
            .map_err(|e| setting_error(&id, e))?;
        drop(guard);
        finish_plugin_setting(context, &path)
    }
    /// Persist a forward index write authorization before its revision-first
    /// publication. Every managed single-package index writer routes here.
    pub fn write_index(&self, root: &Path, bytes: &[u8]) -> Result<(), CliError> {
        if self.path.parent() != Some(root.join(".transactions").as_path()) {
            return Err(setting_error(
                "<transaction>",
                t("cli.pluginTransaction.indexWriterOtherStore"),
            ));
        }
        let mut record: Record =
            serde_json::from_slice(&bounded(&self.path)?.ok_or_else(|| {
                setting_error(
                    "<transaction>",
                    t("cli.pluginTransaction.missingIndexJournal"),
                )
            })?)
            .map_err(|e| setting_error("<transaction>", e))?;
        index_owned(root, &record)?;
        let next =
            index_revision::prepare(Some(bytes)).map_err(|e| setting_error("<transaction>", e))?;
        let ownership = record.index_ownership.as_mut().unwrap();
        if ownership.writes.len() >= 16 {
            return Err(setting_error(
                "<transaction>",
                t("cli.pluginTransaction.indexOwnershipBudget"),
            ));
        }
        ownership.writes.push(next.clone());
        save(&self.path, &record)?;
        checkpoint("index-planned");
        let ownership = record.index_ownership.as_ref().unwrap();
        index_revision::publish(
            root,
            &ownership.before,
            &ownership.authorized(),
            &next,
            Some(bytes),
            || {
                checkpoint("index-versioned");
                Ok(())
            },
        )
        .map_err(|e| setting_error("<transaction>", e))
    }
    pub fn commit(self) -> Result<(), CliError> {
        let record: Record = serde_json::from_slice(&bounded(&self.path)?.ok_or_else(|| {
            setting_error(
                "<transaction>",
                t("cli.pluginTransaction.missingCommitJournal"),
            )
        })?)
        .map_err(|e| setting_error("<transaction>", e))?;
        let root = self.path.parent().and_then(Path::parent).ok_or_else(|| {
            setting_error(
                "<transaction>",
                t("cli.pluginTransaction.invalidCommitStore"),
            )
        })?;
        index_owned(root, &record)?;
        let ownership = record.index_ownership.as_ref().unwrap();
        let expected = ownership.writes.last().unwrap_or(&ownership.before);
        if index_revision::snapshot(root).map_err(|e| setting_error("<transaction>", e))?
            != *expected
        {
            return Err(setting_error(
                "<transaction>",
                t("cli.pluginTransaction.indexPublicationIncomplete"),
            ));
        }
        fs::remove_file(&self.path).map_err(|e| {
            file_error(
                &self.path,
                &t("cli.pluginTransaction.opCommitTransaction"),
                e,
            )
        })
    }
}
pub(super) fn pending(root: &Path) -> bool {
    if crate::plugin_repair_fence::pending(root) {
        return true;
    }
    let directory = root.join(".transactions");
    match fs::symlink_metadata(&directory) {
        Ok(metadata) if reparse(&metadata) => return true,
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return false,
        Err(_) => return true,
    }
    match fs::read_dir(directory) {
        Ok(mut entries) => entries.any(|entry| match entry {
            Ok(entry) => entry.path().extension().is_some_and(|ext| ext == "json"),
            Err(_) => true,
        }),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}
pub(super) fn recover_with_policy(
    root: &Path,
    context: &mut CliContext,
    preserve_current_setting: bool,
) -> Result<usize, CliError> {
    let directory = root.join(".transactions");
    safe(root, &directory)?;
    let entries = match fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => {
            return Err(file_error(
                &directory,
                &t("cli.pluginTransaction.opScanTransactions"),
                e,
            ));
        }
    };
    let entries = entries.collect::<Result<Vec<_>, _>>().map_err(|e| {
        file_error(
            &directory,
            &t("cli.pluginTransaction.opReadRecoveryDirectory"),
            e,
        )
    })?;
    if entries
        .iter()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .count()
        > 1
    {
        return Err(plugin_load_error(
            "<recovery>",
            t("cli.pluginTransaction.multipleInterrupted"),
        ));
    }
    let mut count = 0;
    for entry in entries.into_iter().map(Ok::<_, std::io::Error>) {
        let path = entry
            .map_err(|e| file_error(&directory, &t("cli.pluginTransaction.opReadTransaction"), e))?
            .path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        safe(root, &path)?;
        let file = File::open(&path)
            .map_err(|e| file_error(&path, &t("cli.pluginTransaction.opOpenTransaction"), e))?;
        let mut record: Record =
            serde_json::from_reader(file.take(32 * 1024 * 1024)).map_err(|e| {
                let path_text = path.display().to_string();
                let error_text = e.to_string();
                plugin_load_error(
                    "<transaction>",
                    t_with_params(
                        "cli.pluginTransaction.invalidRecoveryJournal",
                        &[("path", path_text.as_str()), ("error", error_text.as_str())],
                    ),
                )
            })?;
        if record.version != 4 || record.index_ownership.is_none() {
            return Err(plugin_load_error(
                "<transaction>",
                t("cli.pluginTransaction.legacyIndexOwnershipUnavailable"),
            ));
        }
        for candidate in [&record.target, &record.recovery, &record.staging] {
            safe(root, candidate)?;
        }
        if record.target.parent() != Some(root)
            || record.staging.parent() != Some(root)
            || record.recovery.parent() != Some(root.join(".trash").as_path())
        {
            return Err(plugin_load_error(
                "<transaction>",
                t("cli.pluginTransaction.invalidRecoveryLayout"),
            ));
        }
        if record
            .index
            .as_ref()
            .map(|bytes| format!("{:x}", Sha256::digest(bytes)))
            != record.index_digest
        {
            return Err(plugin_load_error(
                "<transaction>",
                t("cli.pluginTransaction.indexChecksumMismatch"),
            ));
        }
        if let Some(setting) = &record.config {
            if crate::config::get_config_path_for_source(context, None)? != setting.path {
                return Err(plugin_load_error(
                    "<transaction>",
                    t("cli.pluginTransaction.recoveryOtherSettingsContext"),
                ));
            }
        }
        if record
            .config
            .as_ref()
            .is_some_and(|setting| !setting.valid())
        {
            return Err(setting_error(
                "<transaction>",
                t("cli.pluginTransaction.invalidSettingSnapshot"),
            ));
        }
        // Ownership is checked before the first package or settings mutation,
        // so a foreign same-value writer blocks the complete rollback.
        index_owned(root, &record)?;
        let mut config_guard = if let Some(setting) = &record.config {
            let guard = poem_config::commands::PluginSettingGuard::lock(&setting.path, &setting.id)
                .map_err(|e| setting_error(&setting.id, e))?;
            if !preserve_current_setting
                && !setting.owns(
                    &guard
                        .snapshot()
                        .map_err(|e| setting_error(&setting.id, e))?,
                )
            {
                return Err(conflict(&setting.id));
            }
            Some(guard)
        } else {
            None
        };
        if let Some(expected) = &record.old_fingerprint {
            let original = if record.recovery.exists() {
                &record.recovery
            } else {
                &record.target
            };
            if fingerprint_tree(original)? != *expected {
                return Err(plugin_load_error(
                    "<transaction>",
                    t("cli.pluginTransaction.originalPackageChanged"),
                ));
            }
            if record.recovery.exists() {
                if record.target.exists() {
                    preserve(root, &record.target)?;
                    checkpoint("recover-preserved");
                }
                fs::rename(&record.recovery, &record.target).map_err(|e| {
                    file_error(
                        &record.target,
                        &t("cli.pluginTransaction.opRestoreMutation"),
                        e,
                    )
                })?;
            }
        } else if record.target.exists() {
            if record.new_fingerprint.as_ref() != Some(&fingerprint_tree(&record.target)?) {
                return Err(plugin_load_error(
                    "<transaction>",
                    t("cli.pluginTransaction.unrecognizedNewPackage"),
                ));
            }
            preserve(root, &record.target)?;
        }
        checkpoint("recover-package");
        injected_io("recover-index-write")?;
        let ownership = record.index_ownership.as_ref().unwrap();
        index_revision::publish(
            root,
            &ownership.before,
            &ownership.authorized(),
            &ownership.rollback,
            record.index.as_deref(),
            || {
                checkpoint("recover-index-versioned");
                Ok(())
            },
        )
        .map_err(|e| setting_error("<transaction>", e))?;
        checkpoint("recover-index");
        if let (Some(setting), Some(guard)) = (
            record.config.as_mut().filter(|_| !preserve_current_setting),
            config_guard.as_mut(),
        ) {
            injected_io("recover-config-write")?;
            let current = guard
                .snapshot()
                .map_err(|e| setting_error(&setting.id, e))?;
            if current.value != setting.before.value {
                let next = setting
                    .writes
                    .last()
                    .filter(|write| write.value == setting.before.value)
                    .cloned()
                    .unwrap_or_else(|| guard.prepare(setting.before.value.clone()));
                if !setting.writes.iter().any(|write| write.token == next.token) {
                    if setting.writes.len() >= 16 {
                        return Err(setting_error(
                            &setting.id,
                            t("cli.pluginTransaction.recoverySettingBudget"),
                        ));
                    }
                    setting.writes.push(next.clone());
                }
                let id = setting.id.clone();
                save(&path, &record)?;
                checkpoint("recover-config-planned");
                guard
                    .publish_prepared(&next, || {
                        checkpoint("recover-config-versioned");
                        Ok(())
                    })
                    .map_err(|e| setting_error(&id, e))?;
            }
        }

        checkpoint("recover-config");
        if record.staging.exists() {
            cleanup_staging(&record.staging);
        }
        checkpoint("recover-staging");
        injected_io("recover-journal-delete")?;
        fs::remove_file(&path)
            .map_err(|e| file_error(&path, &t("cli.pluginTransaction.opFinishRecovery"), e))?;
        drop(config_guard);
        if record.config.is_some() {
            poem_config::clear_global_cache();
            crate::settings_path::reload_context_after_settings_commit(context)?;
        }
        count += 1;
    }
    Ok(count)
}
fn preserve(root: &Path, path: &Path) -> Result<(), CliError> {
    let trash = root.join(".trash");
    safe(root, &trash)?;
    fs::create_dir_all(&trash).map_err(|e| {
        file_error(
            &trash,
            &t("cli.pluginTransaction.opCreateRecoveryStorage"),
            e,
        )
    })?;
    fs::rename(path, trash.join(format!("interrupted-{}", Uuid::new_v4())))
        .map_err(|e| file_error(path, &t("cli.pluginTransaction.opPreservePayload"), e))
}
#[cfg(test)]
pub(super) fn checkpoint(point: &str) {
    if std::env::var("POEM_PLUGIN_TX_STOP").ok().as_deref() == Some(point) {
        std::process::exit(86);
    }
}
#[cfg(not(test))]
pub(super) fn checkpoint(_: &str) {}

#[cfg(test)]
fn injected_io(point: &str) -> Result<(), CliError> {
    if std::env::var("POEM_PLUGIN_TX_IO_FAIL").ok().as_deref() == Some(point) {
        return Err(file_error(
            Path::new(point),
            "injected recovery I/O failure",
            std::io::Error::from(std::io::ErrorKind::StorageFull),
        ));
    }
    Ok(())
}
#[cfg(not(test))]
fn injected_io(_: &str) -> Result<(), CliError> {
    Ok(())
}

#[cfg(test)]
mod diagnostic_tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn recovery_paths_reject_windows_junctions() {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let link = root.join(".trash");
        assert!(safe(&root, &root.join("new-package")).is_ok());
        let result=std::process::Command::new("powershell.exe")
            .args(["-NoProfile","-NonInteractive","-Command","$ErrorActionPreference='Stop'; $null=New-Item -ItemType Junction -Path $env:POEM_TEST_JUNCTION_LINK -Target $env:POEM_TEST_JUNCTION_TARGET"])
            .env("POEM_TEST_JUNCTION_LINK",&link).env("POEM_TEST_JUNCTION_TARGET",outside.path()).output().unwrap();
        assert!(
            result.status.success(),
            "junction fixture creation failed: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let rejected = safe(&root, &link.join("original-package")).is_err();
        fs::remove_dir(&link).unwrap();
        assert!(
            rejected,
            "junction must not redirect recovery outside the store"
        );
        assert!(outside.path().exists());
        let directory = root.join(".transactions");
        let result=std::process::Command::new("powershell.exe")
            .args(["-NoProfile","-NonInteractive","-Command","$ErrorActionPreference='Stop'; $null=New-Item -ItemType Junction -Path $env:POEM_TEST_JUNCTION_LINK -Target $env:POEM_TEST_JUNCTION_TARGET"])
            .env("POEM_TEST_JUNCTION_LINK",&directory).env("POEM_TEST_JUNCTION_TARGET",outside.path()).output().unwrap();
        assert!(
            result.status.success(),
            "transaction junction fixture failed"
        );
        let blocked = pending(&root);
        let report = inspect(&root, None);
        fs::remove_dir(&directory).unwrap();
        assert!(
            blocked,
            "even an empty external transaction directory must close the execution gate"
        );
        assert_eq!(
            report.error.as_deref(),
            Some("unsafe_transaction_directory")
        );
        assert!(fs::read_dir(outside.path()).unwrap().next().is_none());
    }
    #[test]
    fn recovery_diagnostic_budget_counts_actual_bytes_and_preserves_evidence() {
        let mut budget = 5;
        assert_eq!(diagnostic_bytes(&b"abc"[..], &mut budget).unwrap(), b"abc");
        assert_eq!(budget, 2);
        assert_eq!(
            diagnostic_bytes(&b"def"[..], &mut budget)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::FileTooLarge
        );
        assert_eq!(budget, 2);
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join(".transactions")).unwrap();
        File::create(root.join(".plugin-store.lock")).unwrap();
        let bytes = br#"{"version":3,"private":"PRIVATE_SETTING_VALUE"}"#;
        fs::write(root.join(".transactions/legacy.json"), bytes).unwrap();
        let report = inspect(root, None);
        assert!(report.pending);
        assert_eq!(report.records.len(), 1);
        let record = &report.records[0];
        assert!(!record.record_valid);
        assert_eq!(record.journal_version, Some(3));
        assert_eq!(
            record.journal_sha256,
            Some(format!("{:x}", Sha256::digest(bytes)))
        );
        assert!(
            !serde_json::to_string(&report)
                .unwrap()
                .contains("PRIVATE_SETTING_VALUE")
        );
        assert_eq!(
            fs::read(root.join(".transactions/legacy.json")).unwrap(),
            bytes
        );
    }
}
