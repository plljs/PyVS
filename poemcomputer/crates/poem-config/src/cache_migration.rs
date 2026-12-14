//! Verified, reversible relocation of Poem-owned data. Config and credentials stay in place.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};
static STORAGE_IO: std::sync::RwLock<()> = std::sync::RwLock::new(());
/// Keeps same-process session writes and cross-process migration mutually exclusive.
pub struct StorageIoGuard {
    _guard: std::sync::RwLockReadGuard<'static, ()>,
    _file: File,
}
pub fn storage_io_guard() -> Result<StorageIoGuard, String> {
    let guard = STORAGE_IO.read().map_err(|e| e.to_string())?;
    let file = lock_file()?;
    file.try_lock_shared()
        .map_err(|_| "存储目录迁移中，写入未提交，请稍后重试".to_string())?;
    Ok(StorageIoGuard {
        _guard: guard,
        _file: file,
    })
}
fn migration_io_guard() -> Result<std::sync::RwLockWriteGuard<'static, ()>, String> {
    STORAGE_IO
        .try_write()
        .map_err(|_| "会话数据正在写入，请等待保存完成后再迁移目录".to_string())
}
static PROCESS_LEASE: Mutex<Option<File>> = Mutex::new(None);
fn config_home() -> PathBuf {
    crate::loader::default_config_home_dir()
}
fn lock_file() -> Result<File, String> {
    let home = config_home();
    fs::create_dir_all(&home).map_err(|e| e.to_string())?;
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(home.join("cache-migration.lock"))
        .map_err(|e| e.to_string())
}
/// Hold a shared lease for the application lifetime. Migration takes an exclusive lease.
pub fn register_process() -> Result<(), String> {
    recover_pending_migration()?;
    let mut lease = PROCESS_LEASE.lock().map_err(|e| e.to_string())?;
    if lease.is_none() {
        let file = lock_file()?;
        file.try_lock_shared()
            .map_err(|_| "cache migration is running; restart after it completes".to_string())?;
        *lease = Some(file);
    }
    Ok(())
}
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct MigrationEntry {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub backup: Option<PathBuf>,
    pub files: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_root: Option<PathBuf>,
}
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct MigrationReport {
    pub entries: Vec<MigrationEntry>,
}
fn digest(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let count = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

/// Bind a recovery record to the complete tree, including empty directories.
fn tree_digest(root: &Path) -> Result<String, String> {
    fn visit(path: &Path, hash: &mut Sha256, depth: usize) -> Result<(), String> {
        if depth > 128 {
            return Err("storage tree exceeds migration depth limit".into());
        }
        let metadata = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if is_link(&metadata) {
            return Err(format!("storage tree contains a link: {}", path.display()));
        }
        if metadata.is_dir() {
            hash.update(b"directory");
            let mut entries = fs::read_dir(path)
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                let name = entry.file_name();
                let name = name.to_str().ok_or("storage paths must be valid Unicode")?;
                hash.update((name.len() as u64).to_le_bytes());
                hash.update(name.as_bytes());
                visit(&entry.path(), hash, depth + 1)?;
            }
            hash.update(b"end-directory");
        } else if metadata.is_file() {
            hash.update(b"file");
            hash.update(digest(path)?.as_bytes());
        } else {
            return Err(format!("unsupported storage entry: {}", path.display()));
        }
        Ok(())
    }
    let mut hash = Sha256::new();
    visit(root, &mut hash, 0)?;
    Ok(format!("{:x}", hash.finalize()))
}
fn copy_verified(source: &Path, destination: &Path) -> Result<usize, String> {
    fs::create_dir_all(destination).map_err(|e| e.to_string())?;
    let mut files = 0;
    for item in fs::read_dir(source).map_err(|e| e.to_string())? {
        let item = item.map_err(|e| e.to_string())?;
        let src = item.path();
        let dst = destination.join(item.file_name());
        let meta = fs::symlink_metadata(&src).map_err(|e| e.to_string())?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return Err(format!(
                    "nested reparse point requires manual review: {}",
                    src.display()
                ));
            }
        }
        if meta.file_type().is_symlink() {
            return Err(format!(
                "nested symbolic link requires manual review: {}",
                src.display()
            ));
        }
        if meta.is_dir() {
            files += copy_verified(&src, &dst)?;
        } else if meta.is_file() {
            if dst.exists() {
                if !dst.is_file() || digest(&src)? != digest(&dst)? {
                    return Err(format!(
                        "目标包含不同内容的同名文件，未覆盖：{}",
                        dst.display()
                    ));
                }
            } else {
                let mut input = File::open(&src).map_err(|e| e.to_string())?;
                let mut output = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&dst)
                    .map_err(|e| e.to_string())?;
                std::io::copy(&mut input, &mut output).map_err(|e| e.to_string())?;
                output.sync_all().map_err(|e| e.to_string())?;
                if digest(&src)? != digest(&dst)? {
                    return Err(format!("copy verification failed: {}", src.display()));
                }
            }
            files += 1;
        } else {
            return Err(format!("unsupported data entry: {}", src.display()));
        }
    }
    Ok(files)
}
fn validate_existing_target(source: &Path, target: &Path) -> Result<(), String> {
    if !target.exists() {
        return Ok(());
    }
    fn reject_links(root: &Path) -> Result<(), String> {
        let metadata = fs::symlink_metadata(root).map_err(|e| e.to_string())?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & 0x400 != 0 {
                return Err("目标目录含有重解析入口，拒绝合并".into());
            }
        }
        if metadata.file_type().is_symlink() {
            return Err("目标目录含有符号链接，拒绝合并".into());
        }
        if metadata.is_dir() {
            for entry in fs::read_dir(root).map_err(|e| e.to_string())? {
                reject_links(&entry.map_err(|e| e.to_string())?.path())?;
            }
        }
        Ok(())
    }
    reject_links(target)?;
    fn compare(source: &Path, target: &Path) -> Result<(), String> {
        for entry in fs::read_dir(source).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let src = entry.path();
            let dst = target.join(entry.file_name());
            if !dst.exists() {
                continue;
            }
            if src.is_dir() && dst.is_dir() {
                compare(&src, &dst)?;
            } else if !(src.is_file() && dst.is_file() && digest(&src)? == digest(&dst)?) {
                return Err(format!(
                    "已有缓存存在不同内容的同名文件，保留双方数据并停止：{}",
                    dst.display()
                ));
            }
        }
        Ok(())
    }
    compare(source, target)
}
#[cfg(windows)]
fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
    }
}
fn link_directory(source: &Path, target: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let powershell =
            PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()))
                .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let output=std::process::Command::new(powershell).args(["-NoLogo","-NoProfile","-NonInteractive","-Command", "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:POEM_MIGRATION_SOURCE -Target $env:POEM_MIGRATION_TARGET | Out-Null"])
            .env("POEM_MIGRATION_SOURCE",display_path(source)).env("POEM_MIGRATION_TARGET",display_path(target)).creation_flags(0x08000000).output().map_err(|e|e.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned());
        }
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, source).map_err(|e| e.to_string())?;
    Ok(())
}
/// All data sources are explicit; never scan arbitrary user directories as caches.
fn default_sources(workspace: &Path) -> Vec<(String, PathBuf)> {
    let home = config_home();
    vec![
        ("workspace-state".into(), workspace.join(".poemai")),
        ("workspace-cache".into(), workspace.join(".poem/cache")),
        ("workspace-plugins".into(), workspace.join(".poem/plugins")),
        ("global-settings".into(), home.join("configuration")),
        (
            "global-credentials".into(),
            std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .map(PathBuf::from)
                .unwrap_or_else(|| home.clone())
                .join(".poemai"),
        ),
        (
            "api-profiles".into(),
            std::env::var_os("APPDATA")
                .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join("config"))
                .join("poemai"),
        ),
        (
            "gui-state".into(),
            std::env::var_os("APPDATA")
                .or_else(|| std::env::var_os("XDG_DATA_HOME"))
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join("data"))
                .join("poem-gui"),
        ),
        ("global-plugins".into(), home.join("plugins")),
        ("legacy-projects".into(), home.join("projects")),
        ("global-cache".into(), home.join("cache")),
        ("global-logs".into(), home.join("logs")),
        (
            "mcp-cache".into(),
            std::env::temp_dir().join("poem-mcp-cache"),
        ),
    ]
}
pub fn managed_sources(workspace: &Path) -> Vec<(String, PathBuf)> {
    let mut sources = default_sources(workspace);
    if let Some(path) = std::env::var_os("POEM_CODE_PLUGIN_CACHE_DIR") {
        sources.push(("custom-plugins".into(), path.into()));
    }
    if let Ok(config) = crate::load_runtime_config(
        workspace,
        None,
        crate::EnvConfig::default(),
        crate::ConfigOverrides::default(),
    ) {
        if let Some(path) = config
            .project
            .legacy_extra
            .get("runtimePreferences")
            .and_then(|v| v.get("shellCacheDirectory"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            sources.push(("custom-shell".into(), PathBuf::from(path)));
        }
    }
    sources
}
/// Caller must quiesce its own queries before calling. Other current-version apps are excluded by the lease.
pub fn migrate(workspace: &Path, target: &Path) -> Result<MigrationReport, String> {
    recover_pending_migration()?;
    let _io = migration_io_guard()?;
    let mut own_lease = PROCESS_LEASE.lock().map_err(|e| e.to_string())?;
    let file = lock_file()?;
    let saved = own_lease.take();
    drop(saved);
    if let Err(error) = file.try_lock() {
        let replacement = lock_file()?;
        replacement.lock_shared().map_err(|e| e.to_string())?;
        *own_lease = Some(replacement);
        return Err(format!(
            "close other Poem GUI/CLI processes before migrating: {error}"
        ));
    }
    let result = (|| {
        let mut value = read_storage_registry()?;
        validate_registry(&value)?;
        let sources = managed_sources(workspace);
        let previous = sources
            .iter()
            .map(|(category, source)| {
                resolve_directory(workspace, category)
                    .map(|path| (source.clone(), path.canonicalize().unwrap_or(path)))
            })
            .collect::<Result<Vec<_>, _>>()?;
        for ((_, source), (_, registered)) in sources.iter().zip(&previous) {
            if !source.exists() && storage_key(source) != storage_key(registered) {
                fs::create_dir_all(source.parent().ok_or("storage source has no parent")?)
                    .map_err(|e| e.to_string())?;
                link_directory(source, registered)?;
            }
            if source.exists()
                && registered.exists()
                && source.canonicalize().map_err(|e| e.to_string())?
                    != registered.canonicalize().map_err(|e| e.to_string())?
            {
                return Err("存储入口与登记数据冲突，拒绝迁移错误的数据源".into());
            }
        }
        let report = migrate_sources_layout_journal(
            workspace,
            target,
            sources.clone(),
            false,
            Some(&pending_path()),
        )?;
        value["cacheDirectory"] =
            serde_json::json!(target.canonicalize().map_err(|e| e.to_string())?);
        for entry in &report.entries {
            let old = previous
                .iter()
                .find(|(source, _)| source == &entry.source)
                .map(|(_, path)| path)
                .unwrap_or(&entry.source);
            record_redirect(&mut value, &entry.source, old, &entry.destination)?;
            if let Some((category, _)) = sources.iter().find(|(_, source)| source == &entry.source)
            {
                if !category.starts_with("workspace-") {
                    value
                        .as_object_mut()
                        .unwrap()
                        .entry("categoryOverrides")
                        .or_insert_with(|| serde_json::json!({}))[category] =
                        serde_json::json!(entry.destination);
                }
            }
        }
        publish_registry(&report, &value)?;
        Ok(report)
    })();
    file.unlock().map_err(|e| e.to_string())?;
    file.lock_shared().map_err(|e| e.to_string())?;
    *own_lease = Some(file);
    crate::clear_global_cache();
    result
}
pub fn migrate_sources(
    workspace: &Path,
    target: &Path,
    sources: Vec<(String, PathBuf)>,
) -> Result<MigrationReport, String> {
    migrate_sources_layout(workspace, target, sources, false)
}
fn migrate_sources_layout(
    workspace: &Path,
    target: &Path,
    sources: Vec<(String, PathBuf)>,
    exact: bool,
) -> Result<MigrationReport, String> {
    migrate_sources_layout_journal(workspace, target, sources, exact, None)
}
fn migrate_sources_layout_journal(
    workspace: &Path,
    target: &Path,
    sources: Vec<(String, PathBuf)>,
    exact: bool,
    journal: Option<&Path>,
) -> Result<MigrationReport, String> {
    let workspace = workspace.canonicalize().map_err(|e| e.to_string())?;
    if !target.is_absolute() {
        return Err("cache destination must be absolute".into());
    }
    fs::create_dir_all(target).map_err(|e| e.to_string())?;
    let target = target.canonicalize().map_err(|e| e.to_string())?;
    let workspace_key = format!(
        "{:x}",
        Sha256::digest(workspace.to_string_lossy().as_bytes())
    );
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let mut report = MigrationReport {
        entries: Vec::new(),
    };
    let mut seen = std::collections::HashSet::new();
    for (name, source) in sources {
        if name.is_empty() || name.contains(['/', '\\']) || name == "." || name == ".." {
            return Err("invalid cache category".into());
        }
        if !source.exists() {
            fs::create_dir_all(&source).map_err(|e| e.to_string())?;
        }
        let canonical = source.canonicalize().map_err(|e| e.to_string())?;
        if seen
            .iter()
            .any(|root: &PathBuf| canonical.starts_with(root))
        {
            continue;
        }
        seen.insert(canonical.clone());
        let namespace = if name.starts_with("workspace-") {
            workspace_key.as_str()
        } else {
            "global"
        };
        let destination = if exact {
            target.clone()
        } else {
            target.join(namespace).join(&name)
        };
        if destination.exists()
            && destination.canonicalize().map_err(|e| e.to_string())? == canonical
        {
            continue;
        }
        if target.starts_with(&canonical) || canonical.starts_with(&target) {
            return Err("cache source and destination must not overlap".into());
        }
        if destination.exists() {
            if !exact {
                return Err(format!(
                    "destination already exists; refusing to merge: {}",
                    destination.display()
                ));
            }
            validate_existing_target(&canonical, &destination)?;
        }
        let fingerprint = tree_digest(&canonical)?;
        let files = copy_verified(&canonical, &destination)?;
        if tree_digest(&canonical)? != fingerprint {
            return Err(
                "source changed while copying storage; original entry was not switched".into(),
            );
        }
        report.entries.push(MigrationEntry {
            source,
            destination,
            backup: None,
            files,
            source_fingerprint: Some(fingerprint),
            original_root: Some(canonical),
        });
    }
    let manifest = if exact {
        target.with_file_name(format!(
            "{}.migration-{stamp}.json",
            target.file_name().unwrap().to_string_lossy()
        ))
    } else {
        target.join(format!("migration-{stamp}.json"))
    };
    let mut file = File::create(manifest).map_err(|e| e.to_string())?;
    file.write_all(&serde_json::to_vec_pretty(&report).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    if let Some(journal) = journal {
        let mut planned = report.clone();
        for entry in &mut planned.entries {
            entry.backup = Some(entry.source.with_file_name(format!(
                "{}.before-cache-migration-{stamp}",
                entry.source.file_name().unwrap().to_string_lossy()
            )));
        }
        let value =
            serde_json::json!({"report":planned,"previousRegistry":read_storage_registry()?});
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(journal)
            .map_err(|e| e.to_string())?;
        file.write_all(&serde_json::to_vec_pretty(&value).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
    }
    // Publish only after every source has been copied and verified.
    for index in 0..report.entries.len() {
        let source = report.entries[index].source.clone();
        let backup = source.with_file_name(format!(
            "{}.before-cache-migration-{stamp}",
            source.file_name().unwrap().to_string_lossy()
        ));
        let switched = (|| {
            if tree_digest(&source.canonicalize().map_err(|e| e.to_string())?)?
                != report.entries[index]
                    .source_fingerprint
                    .as_deref()
                    .ok_or("missing migration fingerprint")?
            {
                return Err("source changed before storage publication".into());
            }
            fs::rename(&source, &backup).map_err(|e| e.to_string())?;
            report.entries[index].backup = Some(backup.clone());
            link_directory(&source, &report.entries[index].destination)
        })();
        if let Err(error) = switched {
            rollback_entries(&report).map_err(|rollback| {
                format!("rollback failed: {rollback}; original error: {error}")
            })?;
            if let Some(journal) = journal {
                let _ = fs::remove_file(journal);
            }
            return Err(error);
        }
    }

    Ok(report)
}

fn pending_path() -> PathBuf {
    config_home().join("storage-migration.pending.json")
}
/// A durable intent is written before switching roots. Startup rolls back an
/// interrupted switch, or completes cleanup if the registry was already committed.
pub fn recover_pending_migration() -> Result<(), String> {
    let pending = pending_path();
    if !pending.is_file() {
        return Ok(());
    }
    let _io = migration_io_guard()?;
    let mut lease = PROCESS_LEASE.lock().map_err(|e| e.to_string())?;
    let file = lock_file()?;
    let saved = lease.take();
    drop(saved);
    if let Err(error) = file.try_lock() {
        let replacement = lock_file()?;
        replacement.lock_shared().map_err(|e| e.to_string())?;
        *lease = Some(replacement);
        return Err(format!("迁移恢复需要关闭其他 Poem 进程：{error}"));
    }
    let result = (|| {
        if !pending.is_file() {
            return Ok(());
        }
        let value: serde_json::Value =
            serde_json::from_slice(&fs::read(&pending).map_err(|e| e.to_string())?)
                .map_err(|e| format!("迁移恢复记录损坏，请保留备份：{e}"))?;
        let report: MigrationReport = serde_json::from_value(
            value
                .get("report")
                .cloned()
                .ok_or("missing recovery report")?,
        )
        .map_err(|e| e.to_string())?;
        let registry = read_storage_registry()?;
        let committed = report.entries.iter().all(|entry| {
            registry
                .get("directoryOverrides")
                .and_then(|v| v.get(storage_key(&entry.source)))
                .and_then(|v| v.as_str())
                .is_some_and(|path| storage_key(Path::new(path)) == storage_key(&entry.destination))
        });
        if !committed {
            if value.get("previousRegistry") != Some(&registry) {
                return Err("迁移恢复发现配置冲突，保留所有副本并停止写入".into());
            }
            rollback_entries(&report)?;
        }
        fs::remove_file(&pending).map_err(|e| e.to_string())?;
        Ok(())
    })();
    file.unlock().map_err(|e| e.to_string())?;
    file.lock_shared().map_err(|e| e.to_string())?;
    *lease = Some(file);
    result
}
fn rollback_entries(report: &MigrationReport) -> Result<(), String> {
    for entry in report.entries.iter().rev() {
        if let Some(backup) = &entry.backup {
            if fs::symlink_metadata(backup).is_err() {
                let root = entry
                    .source
                    .canonicalize()
                    .map_err(|e| format!("recovery backup and source are missing: {e}"))?;
                if entry.original_root.as_ref() == Some(&root)
                    && entry.source_fingerprint.as_deref() == Some(tree_digest(&root)?.as_str())
                {
                    continue;
                }
                return Err(format!(
                    "migration backup is missing or restore cannot be verified; all remaining copies were preserved: {}",
                    backup.display()
                ));
            }
            if let Some(expected) = &entry.source_fingerprint {
                if tree_digest(&backup.canonicalize().map_err(|e| e.to_string())?)? != *expected {
                    return Err(format!(
                        "migration backup changed; refusing recovery: {}",
                        backup.display()
                    ));
                }
            }
            if let Ok(metadata) = fs::symlink_metadata(&entry.source) {
                #[cfg(windows)]
                let linked = {
                    use std::os::windows::fs::MetadataExt;
                    metadata.file_attributes() & 0x400 != 0
                };
                #[cfg(not(windows))]
                let linked = metadata.file_type().is_symlink();
                if !linked {
                    return Err(format!(
                        "迁移恢复发现入口已被替换为普通文件或目录，保留所有数据：{}",
                        entry.source.display()
                    ));
                }
                if entry.source.canonicalize().map_err(|e| e.to_string())?
                    != entry
                        .destination
                        .canonicalize()
                        .map_err(|e| e.to_string())?
                {
                    return Err("storage entry points somewhere other than this migration destination; no link was removed".into());
                }
                #[cfg(windows)]
                fs::remove_dir(&entry.source).map_err(|e| e.to_string())?;
                #[cfg(unix)]
                fs::remove_file(&entry.source).map_err(|e| e.to_string())?;
            }
            fs::rename(backup, &entry.source).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
fn publish_registry(report: &MigrationReport, value: &serde_json::Value) -> Result<(), String> {
    let path = config_home().join("storage-location.json");
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    let result = (|| {
        let mut file = File::create(&temporary).map_err(|e| e.to_string())?;
        file.write_all(&serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        fs::rename(&temporary, &path).map_err(|e| e.to_string())
    })();
    if let Err(error) = result {
        rollback_entries(report)
            .map_err(|e| format!("registry publish failed: {error}; rollback failed: {e}"))?;
        let _ = fs::remove_file(pending_path());
        return Err(format!(
            "登记保存失败，已恢复原存储入口；复制数据仍保留：{error}"
        ));
    }
    let _ = fs::remove_file(pending_path());
    Ok(())
}
fn record_redirect(
    value: &mut serde_json::Value,
    source: &Path,
    previous: &Path,
    destination: &Path,
) -> Result<(), String> {
    let overrides = value
        .as_object_mut()
        .ok_or("invalid storage registry")?
        .entry("directoryOverrides")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or("directoryOverrides must be an object")?;
    for target in overrides.values_mut() {
        if target
            .as_str()
            .is_some_and(|p| storage_key(Path::new(p)) == storage_key(previous))
        {
            *target = serde_json::json!(destination);
        }
    }
    overrides.insert(storage_key(source), serde_json::json!(destination));
    if storage_key(previous) != storage_key(destination) {
        overrides.insert(storage_key(previous), serde_json::json!(destination));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn recovery_fixture(label: &str) -> (PathBuf, MigrationReport) {
        let root = std::env::temp_dir().join(format!(
            "poem-storage-recovery-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let workspace = root.join("workspace");
        let source = workspace.join("state");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("original"), b"original").unwrap();
        let report = migrate_sources(
            &workspace,
            &root.join("destination"),
            vec![("workspace-state".into(), source)],
        )
        .unwrap();
        (root, report)
    }
    fn unlink_test_directory(path: &Path) {
        #[cfg(windows)]
        fs::remove_dir(path).unwrap();
        #[cfg(unix)]
        fs::remove_file(path).unwrap();
    }
    fn clean_recovery_fixture(root: &Path) {
        assert!(
            root.canonicalize()
                .unwrap()
                .starts_with(std::env::temp_dir().canonicalize().unwrap())
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn recovery_rejects_missing_or_changed_backup_and_is_idempotent_after_restore() {
        let (root, report) = recovery_fixture("backup");
        let entry = &report.entries[0];
        let backup = entry.backup.as_ref().unwrap();
        let held = root.join("held-backup");
        fs::rename(backup, &held).unwrap();
        assert!(rollback_entries(&report).is_err());
        assert_eq!(
            entry.source.canonicalize().unwrap(),
            entry.destination.canonicalize().unwrap()
        );
        fs::rename(&held, backup).unwrap();
        fs::write(backup.join("original"), b"changed").unwrap();
        assert!(rollback_entries(&report).is_err());
        assert_eq!(
            fs::read(entry.source.join("original")).unwrap(),
            b"original"
        );
        fs::write(backup.join("original"), b"original").unwrap();
        rollback_entries(&report).unwrap();
        rollback_entries(&report).unwrap();
        assert_eq!(
            fs::read(entry.source.join("original")).unwrap(),
            b"original"
        );
        assert!(!backup.exists());
        clean_recovery_fixture(&root);
    }
    #[test]
    fn recovery_never_removes_a_replaced_link_to_another_destination() {
        let (root, report) = recovery_fixture("link");
        let entry = &report.entries[0];
        let unrelated = root.join("unrelated");
        fs::create_dir(&unrelated).unwrap();
        fs::write(unrelated.join("valuable"), b"untouched").unwrap();
        unlink_test_directory(&entry.source);
        link_directory(&entry.source, &unrelated).unwrap();
        assert!(rollback_entries(&report).is_err());
        assert_eq!(
            entry.source.canonicalize().unwrap(),
            unrelated.canonicalize().unwrap()
        );
        assert_eq!(fs::read(unrelated.join("valuable")).unwrap(), b"untouched");
        assert!(entry.backup.as_ref().unwrap().is_dir());
        unlink_test_directory(&entry.source);
        link_directory(&entry.source, &entry.destination).unwrap();
        rollback_entries(&report).unwrap();
        clean_recovery_fixture(&root);
    }
    #[test]
    fn migration_preserves_bytes_backup_and_legacy_access() {
        let root = std::env::temp_dir().join(format!(
            "poem-cache-migration-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let workspace = root.join("workspace");
        let source = workspace.join(".poemai");
        let target = root.join("central");
        fs::create_dir_all(source.join("sessions")).unwrap();
        let bytes = b"{\"opaque\":\"+/=\"}\n";
        fs::write(source.join("sessions/history.jsonl"), bytes).unwrap();
        let report = migrate_sources(
            &workspace,
            &target,
            vec![("workspace-state".into(), source.clone())],
        )
        .unwrap();
        assert_eq!(report.entries[0].files, 1);
        assert_eq!(
            fs::read(source.join("sessions/history.jsonl")).unwrap(),
            bytes
        );
        assert_eq!(
            fs::read(
                report.entries[0]
                    .backup
                    .as_ref()
                    .unwrap()
                    .join("sessions/history.jsonl")
            )
            .unwrap(),
            bytes
        );
        fs::write(source.join("sessions/new.json"), "new").unwrap();
        assert_eq!(
            fs::read(report.entries[0].destination.join("sessions/new.json")).unwrap(),
            b"new"
        );
        let status = ensure_storage_entries(vec![("workspace-state".into(), source.clone())]);
        assert!(status[0].error.is_none());
        assert_eq!(
            status[0].actual.as_ref().unwrap(),
            &report.entries[0].destination.canonicalize().unwrap()
        );
        // Remove only the link before recursively cleaning the verified test-owned root.
        #[cfg(windows)]
        fs::remove_dir(&source).unwrap();
        #[cfg(unix)]
        fs::remove_file(&source).unwrap();
        assert!(
            root.canonicalize()
                .unwrap()
                .starts_with(std::env::temp_dir().canonicalize().unwrap())
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn exact_directory_relocation_preserves_bytes_and_supports_repeat_changes() {
        let root = std::env::temp_dir().join(format!(
            "poem-storage-exact-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let workspace = root.join("workspace");
        let source = workspace.join(".poemai");
        fs::create_dir_all(source.join("sessions")).unwrap();
        let bytes = b"opaque\0bytes\n";
        fs::write(source.join("sessions/history"), bytes).unwrap();
        let first = root.join("custom data");
        let report = migrate_sources_layout(
            &workspace,
            &first,
            vec![("workspace-state".into(), source.clone())],
            true,
        )
        .unwrap();
        assert_eq!(report.entries[0].destination, first.canonicalize().unwrap());
        assert_eq!(fs::read(source.join("sessions/history")).unwrap(), bytes);
        fs::write(source.join("sessions/from-old-path"), "same-directory").unwrap();
        assert_eq!(
            fs::read(first.join("sessions/from-old-path")).unwrap(),
            b"same-directory"
        );
        let second = root.join("second destination");
        let second_report = migrate_sources_layout(
            &workspace,
            &second,
            vec![("workspace-state".into(), source.clone())],
            true,
        )
        .unwrap();
        assert_eq!(fs::read(second.join("sessions/history")).unwrap(), bytes);
        assert_eq!(fs::read(first.join("sessions/history")).unwrap(), bytes);
        assert!(
            workspace_state_directory(&workspace)
                .join("sessions/history")
                .is_file()
        );
        #[cfg(windows)]
        {
            fs::remove_dir(&source).unwrap();
            fs::remove_dir(second_report.entries[0].backup.as_ref().unwrap()).unwrap();
        }
        #[cfg(unix)]
        {
            fs::remove_file(&source).unwrap();
            fs::remove_file(second_report.entries[0].backup.as_ref().unwrap()).unwrap();
        }
        assert!(
            root.canonicalize()
                .unwrap()
                .starts_with(std::env::temp_dir().canonicalize().unwrap())
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn exact_directory_refuses_to_merge_existing_data() {
        let root = std::env::temp_dir().join(format!(
            "poem-storage-no-merge-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let source = root.join("workspace/data");
        let target = root.join("target");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(&target).unwrap();
        fs::write(source.join("source"), "original").unwrap();
        fs::write(target.join("source"), "untouched").unwrap();
        assert!(
            migrate_sources_layout(
                &root.join("workspace"),
                &target,
                vec![("data".into(), source.clone())],
                true
            )
            .is_err()
        );
        assert_eq!(fs::read(source.join("source")).unwrap(), b"original");
        assert_eq!(fs::read(target.join("source")).unwrap(), b"untouched");
        assert!(
            root.canonicalize()
                .unwrap()
                .starts_with(std::env::temp_dir().canonicalize().unwrap())
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn nested_destination_is_rejected_without_switching_source() {
        let root = std::env::temp_dir().join(format!("poem-cache-overlap-{}", std::process::id()));
        fs::create_dir_all(root.join("data")).unwrap();
        fs::write(root.join("data/keep"), "keep").unwrap();
        assert!(
            migrate_sources(
                &root,
                &root.join("data/central"),
                vec![("data".into(), root.join("data"))]
            )
            .is_err()
        );
        assert_eq!(fs::read(root.join("data/keep")).unwrap(), b"keep");
        assert!(
            root.canonicalize()
                .unwrap()
                .starts_with(std::env::temp_dir().canonicalize().unwrap())
        );
        fs::remove_dir_all(root).unwrap();
    }
}

#[derive(Serialize)]
pub struct StorageStatus {
    pub cache_directory: Option<PathBuf>,
    pub entries: Vec<StorageEntry>,
}
#[derive(Serialize)]
pub struct StorageEntry {
    pub category: String,
    pub source: PathBuf,
    pub actual: Option<PathBuf>,
    pub error: Option<String>,
}
pub fn storage_status(workspace: &Path) -> Result<StorageStatus, String> {
    recover_pending_migration()?;
    let _operation = PROCESS_LEASE.lock().map_err(|e| e.to_string())?;
    let shared = lock_file()?;
    shared
        .try_lock_shared()
        .map_err(|_| "storage migration is running".to_string())?;
    let registry = config_home().join("storage-location.json");
    let cache_directory = if registry.is_file() {
        let value: serde_json::Value =
            serde_json::from_slice(&fs::read(&registry).map_err(|e| e.to_string())?)
                .map_err(|e| format!("存储登记文件无法读取：{e}"))?;
        value
            .get("cacheDirectory")
            .and_then(|v| v.as_str())
            .map(PathBuf::from)
    } else {
        None
    };
    if !workspace.is_dir() {
        return Err(format!(
            "workspace directory does not exist: {}",
            workspace.display()
        ));
    }
    let sources = managed_sources(workspace);
    let value = read_storage_registry()?;
    for (_, source) in &sources {
        if fs::symlink_metadata(source).is_ok() {
            continue;
        }
        if let Some(target) = value
            .get("directoryOverrides")
            .and_then(|v| v.get(storage_key(source)))
            .and_then(|v| v.as_str())
        {
            let target = PathBuf::from(target);
            if !target.is_absolute() {
                return Err("registered storage directory must be absolute".into());
            }
            if !target.is_dir() {
                return Err(format!("已登记的存储目录不可用：{}", target.display()));
            }
            fs::create_dir_all(source.parent().ok_or("storage source has no parent")?)
                .map_err(|e| e.to_string())?;
            link_directory(source, &target)?;
        }
    }
    let entries = sources
        .into_iter()
        .map(|(category, source)| {
            let resolved = resolve_directory(workspace, &category).and_then(|path| {
                fs::create_dir_all(&path).map_err(|e| e.to_string())?;
                path.canonicalize().map_err(|e| e.to_string())
            });
            let (actual, error) = match resolved {
                Ok(path) => (Some(path), None),
                Err(error) => (None, Some(error)),
            };
            StorageEntry {
                category,
                source,
                actual,
                error,
            }
        })
        .collect();
    Ok(StorageStatus {
        cache_directory,
        entries,
    })
}

/// Create missing managed directories while retaining existing migration links.
/// Report failures per directory instead of presenting a nonexistent path as ready.
#[cfg(test)]
fn ensure_storage_entries(sources: Vec<(String, PathBuf)>) -> Vec<StorageEntry> {
    sources
        .into_iter()
        .map(|(category, source)| {
            let resolved = (|| {
                fs::create_dir_all(&source)?;
                let actual = source.canonicalize()?;
                if !actual.is_dir() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::NotADirectory,
                        "storage path is not a directory",
                    ));
                }
                Ok(actual)
            })();
            let (actual, error) = match resolved {
                Ok(path) => (Some(path), None),
                Err(error) => (None, Some(error.to_string())),
            };
            StorageEntry {
                category,
                source,
                actual,
                error,
            }
        })
        .collect()
}
#[cfg(test)]
mod storage_directory_tests {
    use super::*;
    #[test]
    fn missing_storage_directories_are_created_and_existing_data_is_preserved() {
        let root = std::env::temp_dir().join(format!(
            "poem-storage-create-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let sources = (0..8)
            .map(|index| {
                (
                    format!("category-{index}"),
                    root.join(format!("category-{index}")),
                )
            })
            .collect::<Vec<_>>();
        let entries = ensure_storage_entries(sources.clone());
        assert_eq!(entries.len(), 8);
        assert!(
            entries
                .iter()
                .all(|e| e.actual.as_ref().is_some_and(|p| p.is_dir()) && e.error.is_none())
        );
        fs::write(sources[0].1.join("keep"), "unchanged").unwrap();
        assert!(
            ensure_storage_entries(sources.clone())
                .iter()
                .all(|e| e.error.is_none())
        );
        assert_eq!(fs::read(sources[0].1.join("keep")).unwrap(), b"unchanged");
        fs::write(root.join("file-collision"), "original").unwrap();
        let failed = ensure_storage_entries(vec![("blocked".into(), root.join("file-collision"))]);
        assert!(failed[0].error.is_some());
        assert!(failed[0].actual.is_none());
        assert_eq!(fs::read(root.join("file-collision")).unwrap(), b"original");
        assert!(
            root.canonicalize()
                .unwrap()
                .starts_with(std::env::temp_dir().canonicalize().unwrap())
        );
        fs::remove_dir_all(root).unwrap();
    }
}

fn storage_key(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let text = if let Some(unc) = text.strip_prefix("//?/UNC/") {
        format!("//{unc}")
    } else {
        text.strip_prefix("//?/").unwrap_or(&text).to_owned()
    };
    let text = text.trim_end_matches('/');
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text.to_owned()
    }
}
fn validate_registry(value: &serde_json::Value) -> Result<(), String> {
    for name in ["directoryOverrides", "categoryOverrides"] {
        if let Some(map) = value.get(name) {
            let map = map
                .as_object()
                .ok_or_else(|| format!("{name} must be an object"))?;
            if map
                .values()
                .any(|v| v.as_str().is_none_or(|s| !Path::new(s).is_absolute()))
            {
                return Err(format!("{name} contains an invalid path"));
            }
        }
    }
    Ok(())
}
fn read_storage_registry() -> Result<serde_json::Value, String> {
    let path = config_home().join("storage-location.json");
    if !path.exists() {
        return Ok(serde_json::json!({"version":1}));
    }
    let value: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    if !value.is_object() {
        return Err("storage registry must be an object".into());
    }
    validate_registry(&value)?;
    Ok(value)
}
/// Shared directory resolver. Compatibility links also serve older consumers
/// and plugin hosts that still construct the historical logical path.
pub fn resolve_directory(workspace: &Path, category: &str) -> Result<PathBuf, String> {
    let source = default_sources(workspace)
        .into_iter()
        .find(|(name, _)| name == category)
        .map(|(_, path)| path)
        .or_else(|| {
            managed_sources(workspace)
                .into_iter()
                .find(|(name, _)| name == category)
                .map(|(_, path)| path)
        })
        .ok_or_else(|| format!("unknown storage category: {category}"))?;
    let registry = read_storage_registry()?;
    let target = registry
        .get("categoryOverrides")
        .and_then(|v| v.get(category))
        .filter(|_| !category.starts_with("workspace-"))
        .or_else(|| {
            registry
                .get("directoryOverrides")
                .and_then(|v| v.get(storage_key(&source)))
        })
        .or_else(|| {
            // Upgrade registrations created before global categories were independent of TEMP.
            if category != "mcp-cache" {
                return None;
            }
            let values = registry.get("directoryOverrides")?.as_object()?;
            let mut matches = values
                .iter()
                .filter(|(key, _)| key.ends_with("/poem-mcp-cache"));
            let first = matches.next()?.1;
            if matches.next().is_some() {
                None
            } else {
                Some(first)
            }
        })
        .and_then(|v| v.as_str());
    if let Some(target) = target {
        let target = PathBuf::from(target);
        if !target.is_absolute() {
            return Err("registered storage directory must be absolute".into());
        }
        let target = redirected_directory(&target)?;
        if !target.is_dir() {
            return Err(format!(
                "已登记的存储目录不可用，拒绝创建空目录覆盖历史：{}",
                target.display()
            ));
        }
        return Ok(target);
    }
    Ok(source)
}
/// Resolve an explicitly configured legacy root through the shared registry.
pub fn redirected_directory(source: &Path) -> Result<PathBuf, String> {
    let registry = read_storage_registry()?;
    let mut current = source.to_owned();
    let mut visited = std::collections::HashSet::new();
    for _ in 0..32 {
        if !visited.insert(storage_key(&current)) {
            return Err("storage redirect cycle".into());
        }
        let mut next = None;
        for ancestor in current.ancestors() {
            if let Some(path) = registry
                .get("directoryOverrides")
                .and_then(|v| v.get(storage_key(ancestor)))
                .and_then(|v| v.as_str())
            {
                let root = PathBuf::from(path);
                if !root.is_absolute() {
                    return Err("registered storage directory must be absolute".into());
                }
                if !root.is_dir() {
                    return Err(format!("已登记的存储目录不可用：{}", root.display()));
                }
                let mapped = root.join(current.strip_prefix(ancestor).map_err(|e| e.to_string())?);
                if storage_key(&mapped) != storage_key(&current) {
                    next = Some(mapped);
                }
                break;
            }
        }
        match next {
            Some(path) => current = path,
            None => return Ok(current),
        }
    }
    Err("too many storage redirects".into())
}
/// Central stable root for sessions, tool results, agents and exports.
pub fn workspace_state_directory(workspace: &Path) -> PathBuf {
    // Keep a stable logical path in long-lived session managers. Migration
    // redirects this entry atomically, so cached roots follow every relocation.
    logical_directory(workspace, "workspace-state").unwrap_or_else(|_| workspace.join(".poemai"))
}
/// Relocate exactly one selected data category. All bytes are verified, old data
/// remains backed up, and the original path becomes a compatibility junction.
pub fn migrate_directory(
    workspace: &Path,
    category: &str,
    target: &Path,
) -> Result<MigrationReport, String> {
    recover_pending_migration()?;
    let _io = migration_io_guard()?;
    let source = managed_sources(workspace)
        .into_iter()
        .find(|(name, _)| name == category)
        .ok_or_else(|| format!("unknown storage category: {category}"))?;
    let mut own_lease = PROCESS_LEASE.lock().map_err(|e| e.to_string())?;
    let file = lock_file()?;
    let saved = own_lease.take();
    drop(saved);
    if let Err(error) = file.try_lock() {
        let replacement = lock_file()?;
        replacement.lock_shared().map_err(|e| e.to_string())?;
        *own_lease = Some(replacement);
        return Err(format!(
            "close other Poem GUI/CLI processes before changing storage: {error}"
        ));
    }
    let result = (|| {
        if category == "global-settings"
            && read_storage_registry()?
                .get("categoryOverrides")
                .and_then(|v| v.get(category))
                .is_none()
        {
            fs::create_dir_all(&source.1).map_err(|e| e.to_string())?;
            for name in ["settings.json", "cowork_settings.json"] {
                let old = config_home().join(name);
                let new = source.1.join(name);
                if old.is_file() {
                    if new.exists() && digest(&old)? != digest(&new)? {
                        return Err("configuration staging contains conflicting content".into());
                    }
                    if !new.exists() {
                        fs::copy(&old, &new).map_err(|e| e.to_string())?;
                    }
                }
            }
        }
        let registered = resolve_directory(workspace, category)?;
        if storage_key(&registered) != storage_key(&source.1) {
            if fs::symlink_metadata(&source.1).is_err() {
                fs::create_dir_all(&registered).map_err(|e| e.to_string())?;
                fs::create_dir_all(source.1.parent().ok_or("storage source has no parent")?)
                    .map_err(|e| e.to_string())?;
                link_directory(&source.1, &registered)?;
            } else if source.1.canonicalize().map_err(|e| e.to_string())?
                != registered.canonicalize().map_err(|e| e.to_string())?
            {
                return Err("旧目录与登记的新目录不一致，请先保留旧目录数据并移除冲突目录；拒绝迁移错误的数据源".into());
            }
        }

        let mut registry = read_storage_registry()?;
        validate_registry(&registry)?;
        if !target.is_absolute() {
            return Err("storage destination must be absolute".into());
        }
        fs::create_dir_all(target).map_err(|e| e.to_string())?;
        let target_path = target.canonicalize().map_err(|e| e.to_string())?;
        let source_path = source.1.canonicalize().unwrap_or_else(|_| source.1.clone());
        for (name, other) in managed_sources(workspace) {
            if name == category {
                continue;
            }
            let other = other.canonicalize().unwrap_or(other);
            // A configured shell cache may be inside this same source; the
            // compatibility root carries it along with its owning category.
            if other.starts_with(&source_path) {
                continue;
            }
            if target_path.starts_with(&other) || other.starts_with(&target_path) {
                return Err(format!(
                    "destination overlaps another managed directory: {name}"
                ));
            }
        }
        let report = migrate_sources_layout_journal(
            workspace,
            target,
            vec![source.clone()],
            true,
            Some(&pending_path()),
        )?;
        let actual = source.1.canonicalize().map_err(|e| e.to_string())?;
        record_redirect(&mut registry, &source.1, &source_path, &actual)?;
        if !category.starts_with("workspace-") {
            registry
                .as_object_mut()
                .unwrap()
                .entry("categoryOverrides")
                .or_insert_with(|| serde_json::json!({}))[category] = serde_json::json!(actual);
        }
        publish_registry(&report, &registry)?;
        Ok(report)
    })();
    file.unlock().map_err(|e| e.to_string())?;
    file.lock_shared().map_err(|e| e.to_string())?;
    *own_lease = Some(file);
    crate::clear_global_cache();
    result
}

/// Stable logical location shared with compatibility links and legacy hosts.
pub fn logical_directory(workspace: &Path, category: &str) -> Result<PathBuf, String> {
    let source = default_sources(workspace)
        .into_iter()
        .find(|(name, _)| name == category)
        .map(|(_, path)| path)
        .ok_or_else(|| format!("unknown storage category: {category}"))?;
    let target = resolve_directory(workspace, category)?;
    if storage_key(&source) != storage_key(&target) && fs::symlink_metadata(&source).is_err() {
        fs::create_dir_all(&target).map_err(|e| e.to_string())?;
        fs::create_dir_all(source.parent().ok_or("storage root has no parent")?)
            .map_err(|e| e.to_string())?;
        link_directory(&source, &target)?;
    }
    Ok(source)
}
pub fn mcp_cache_directory() -> PathBuf {
    resolve_directory(Path::new(""), "mcp-cache").unwrap()
}
pub fn global_cache_directory() -> PathBuf {
    resolve_directory(Path::new(""), "global-cache").unwrap()
}
pub fn global_plugins_directory() -> PathBuf {
    resolve_directory(Path::new(""), "global-plugins").unwrap()
}

/// Managed data categories, shared by CLI, GUI and tool runtimes.
pub fn workspace_cache_directory(workspace: &Path) -> PathBuf {
    logical_directory(workspace, "workspace-cache")
        .unwrap_or_else(|_| workspace.join(".poem/cache"))
}
pub fn workspace_plugins_directory(workspace: &Path) -> PathBuf {
    logical_directory(workspace, "workspace-plugins")
        .unwrap_or_else(|_| workspace.join(".poem/plugins"))
}
pub fn global_logs_directory() -> PathBuf {
    resolve_directory(Path::new(""), "global-logs").unwrap()
}
/// Parent-side scratch files use the same configured temporary directory as child commands.
pub fn temporary_directory() -> PathBuf {
    let custom = fs::read_to_string(crate::user_settings_file_path())
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| {
            v.get("runtimePreferences")
                .and_then(|v| v.get("temporaryDirectory"))
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        });
    custom
        .filter(|p| !p.trim().is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(std::env::temp_dir)
}

/// Ensure the directories used by a fresh installation exist before the first
/// request or background worker starts.  Individual subsystems still create
/// their own deeper paths as needed, but this gives startup a deterministic
/// storage baseline.
pub fn ensure_runtime_directories(workspace: &Path) -> Result<(), String> {
    let workspace = if workspace.as_os_str().is_empty() {
        std::env::current_dir().map_err(|e| e.to_string())?
    } else {
        workspace.to_path_buf()
    };
    // 软件安装目录不是工作区：只创建全局目录，不在其中创建 .poem、.claude\memory、.poemai 等。
    let install_dir = crate::loader::current_install_dir();
    ensure_workspace_directories_with(&workspace, install_dir.as_deref())?;
    fs::create_dir_all(config_home()).map_err(|e| format!("create config directory: {e}"))?;
    fs::create_dir_all(global_cache_directory())
        .map_err(|e| format!("create global cache: {e}"))?;
    fs::create_dir_all(global_logs_directory()).map_err(|e| format!("create global logs: {e}"))?;
    fs::create_dir_all(global_plugins_directory())
        .map_err(|e| format!("create global plugins: {e}"))?;
    fs::create_dir_all(temporary_directory())
        .map_err(|e| format!("create temporary directory: {e}"))?;
    fs::create_dir_all(mcp_cache_directory()).map_err(|e| format!("create MCP cache: {e}"))?;
    Ok(())
}

/// 创建工作区范围的目录；若 `workspace` 是 `exe_dir`（软件安装目录）则什么都不创建。
fn ensure_workspace_directories_with(
    workspace: &Path,
    exe_dir: Option<&Path>,
) -> Result<(), String> {
    if crate::loader::is_install_dir_with(workspace, exe_dir) {
        return Ok(());
    }
    fs::create_dir_all(workspace).map_err(|e| format!("create workspace: {e}"))?;
    fs::create_dir_all(workspace.join(".poem"))
        .map_err(|e| format!("create workspace metadata: {e}"))?;
    // Native memory uses this directory by default.  Creating it eagerly makes
    // the first read/write path identical on a clean machine.
    fs::create_dir_all(workspace.join(".claude").join("memory"))
        .map_err(|e| format!("create native memory directory: {e}"))?;
    fs::create_dir_all(workspace_cache_directory(workspace))
        .map_err(|e| format!("create workspace cache: {e}"))?;
    fs::create_dir_all(workspace_plugins_directory(workspace))
        .map_err(|e| format!("create workspace plugins: {e}"))?;
    Ok(())
}

pub fn configuration_directory() -> PathBuf {
    let anchor = config_home();
    let registry = fs::read(anchor.join("storage-location.json"))
        .ok()
        .and_then(|s| serde_json::from_slice::<serde_json::Value>(&s).ok());
    registry
        .and_then(|v| {
            v.get("categoryOverrides")
                .and_then(|v| v.get("global-settings"))
                .and_then(|v| v.as_str())
                .map(PathBuf::from)
        })
        .unwrap_or(anchor)
}
pub fn credentials_directory() -> PathBuf {
    logical_directory(Path::new(""), "global-credentials")
        .expect("credential storage configuration is unavailable")
}
pub fn gui_state_directory() -> PathBuf {
    logical_directory(Path::new(""), "gui-state").expect("GUI storage configuration is unavailable")
}

#[cfg(test)]
mod install_dir_directory_tests {
    use super::ensure_workspace_directories_with;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn workspace_directories_not_created_in_install_dir() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root: PathBuf =
            std::env::temp_dir().join(format!("poem-install-dirs-{}-{nonce}", std::process::id()));
        let install = root.join("app");
        std::fs::create_dir_all(&install).unwrap();

        ensure_workspace_directories_with(&install, Some(&install)).unwrap();

        assert!(!install.join(".poem").exists());
        assert!(!install.join(".claude").join("memory").exists());
        assert!(!install.join(".poemai").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn workspace_directories_created_for_non_install_dir() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root: PathBuf =
            std::env::temp_dir().join(format!("poem-ws-dirs-{}-{nonce}", std::process::id()));
        let install = root.join("app");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();

        ensure_workspace_directories_with(&workspace, Some(&install)).unwrap();

        assert!(workspace.join(".poem").is_dir());
        assert!(workspace.join(".claude").join("memory").is_dir());
        std::fs::remove_dir_all(root).unwrap();
    }
}

pub fn api_profiles_directory() -> PathBuf {
    logical_directory(Path::new(""), "api-profiles")
        .expect("API profile storage configuration is unavailable")
}
