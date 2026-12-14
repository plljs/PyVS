//! Read-only, bounded metadata inventory of fixed host-owned extension roots.
//! Opens no value files and rejects observed links/reparse points.
//! Concurrent filesystem changes make this a best-effort metadata snapshot.
//! Never starts hosts or deletes anything.
use crate::GuiState;
use serde::Serialize;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::{Manager, State};
static SCAN_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
const MAX_ENTRIES: usize = 32768;
const MAX_DIRECTORIES: usize = 4096;
const MAX_DEPTH: usize = 8;
const MAX_DURATION_MS: u64 = 1500;
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Usage {
    id: String,
    label: String,
    observed_bytes: u64,
    exact_bytes: Option<u64>,
    budgeted_bytes: Option<u64>,
    budgeted_files: Option<usize>,
    largest_budgeted_file_bytes: Option<u64>,
    files: usize,
    byte_limit: Option<u64>,
    file_limit: Option<usize>,
    per_file_limit: Option<u64>,
    notes: String,
}
impl Usage {
    fn new(
        id: &str,
        label: &str,
        byte_limit: Option<u64>,
        file_limit: Option<usize>,
        per_file_limit: Option<u64>,
        notes: &str,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            observed_bytes: 0,
            exact_bytes: Some(0),
            budgeted_bytes: (byte_limit.is_some()
                || file_limit.is_some()
                || per_file_limit.is_some())
            .then_some(0),
            budgeted_files: (byte_limit.is_some()
                || file_limit.is_some()
                || per_file_limit.is_some())
            .then_some(0),
            largest_budgeted_file_bytes: (byte_limit.is_some()
                || file_limit.is_some()
                || per_file_limit.is_some())
            .then_some(0),
            files: 0,
            byte_limit,
            file_limit,
            per_file_limit,
            notes: notes.into(),
        }
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RootUsage {
    id: String,
    path: String,
    status: String,
    observed_bytes: u64,
    exact_bytes: Option<u64>,
    files: usize,
    directories: usize,
    scanned_entries: usize,
    rejected_links: usize,
    unreadable_entries: usize,
    anomalies: Vec<String>,
    categories: Vec<Usage>,
}
#[derive(Clone, Copy)]
enum Kind {
    Storage,
    Ledger,
    Diagnostics,
    Supervisor,
    Grants,
    Revocations,
    SourcePolicy,
    Auxiliary,
}
struct RootSpec {
    id: &'static str,
    path: PathBuf,
    kind: Kind,
}
struct ScanBudget {
    started: Instant,
    entries: usize,
    directories: usize,
}
impl ScanBudget {
    fn exhausted(&self) -> bool {
        self.entries >= MAX_ENTRIES
            || self.directories >= MAX_DIRECTORIES
            || self.started.elapsed() >= Duration::from_millis(MAX_DURATION_MS)
    }
}
fn reparse(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    false
}
fn safe_ancestors(path: &Path) -> Result<(), String> {
    for ancestor in path.ancestors() {
        match std::fs::symlink_metadata(ancestor) {
            Ok(meta) if reparse(&meta) => return Err("ancestor_link_rejected".into()),
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("ancestor_unavailable:{:?}", error.kind()));
            }
            _ => {}
        }
    }
    Ok(())
}
fn categories(kind: Kind) -> Vec<Usage> {
    use poem_plugins::{storage, storage_migration, task_ledger};
    match kind {
        Kind::Storage => vec![
            Usage::new(
                "storage_values",
                "插件业务存储与内容",
                Some(storage::MAX_GLOBAL_BYTES),
                None,
                Some(storage::MAX_VALUE_BYTES),
                "业务JSON文件预算；每命名空间64键/4MiB，最多256个非空命名空间。不会读取值或推断实际活跃身份。",
            ),
            Usage::new(
                "storage_revisions",
                "存储版本元数据",
                storage::limits()["maxRevisionMetadataBytes"].as_u64(),
                Some(1),
                None,
                "根版本表上限1MiB；实际版本记录数未解析。",
            ),
            Usage::new(
                "storage_migrations",
                "迁移恢复副本与日志",
                Some(storage_migration::MAX_TOTAL_BACKUP_BYTES),
                Some(storage_migration::MAX_BACKUPS),
                Some(storage_migration::MAX_BACKUP_BYTES),
                "backup.json与pending.json共享64MiB/8个副本预算；schema等辅助元数据计入观察总量但不计副本预算。",
            ),
            Usage::new(
                "storage_auxiliary",
                "存储锁、临时与其他文件",
                None,
                None,
                None,
                "没有统一字节配额；仅报告观察值，不自动清理。未知文件结构不会作为业务配额值。",
            ),
        ],
        Kind::Ledger => vec![Usage::new(
            "task_ledger",
            "持久插件任务账本",
            Some(task_ledger::MAX_GLOBAL_RESERVED_BYTES),
            Some(task_ledger::MAX_GLOBAL_SHARDS),
            Some(task_ledger::MAX_GLOBAL_RESERVED_BYTES / task_ledger::MAX_GLOBAL_SHARDS as u64),
            "分片预留64MiB，最多1024分片/128个活跃身份，24小时窗口。预算字节仅统计分片JSON；clock与锁只计观察总量。实际任务数/活跃身份数未解析。",
        )],
        Kind::Diagnostics => vec![Usage::new(
            "execution_diagnostics",
            "插件执行诊断",
            Some(poem_plugins::execution_diagnostics::MAX_BYTES),
            Some(1),
            None,
            "history.json上限2MiB/2048条、保留7天；不解析实际记录数。锁与临时文件只计观察总量。",
        )],
        Kind::Supervisor => vec![Usage::new(
            "mcp_supervisor",
            "MCP故障监督",
            Some(1024 * 1024),
            Some(1),
            None,
            "state.json上限1MiB/4096身份。隔离不会自动过期；实际记录数请在MCP监督维护中查看。",
        )],
        Kind::Grants => vec![Usage::new(
            "permission_grants",
            "插件授权元数据",
            None,
            Some(1),
            None,
            "未声明统一字节配额；这里只统计文件长度，不读取授权内容。",
        )],
        Kind::SourcePolicy => vec![Usage::new(
            "source_policy",
            "插件来源信任与撤销策略",
            Some(256 * 1024),
            Some(1),
            None,
            "来源策略上限256KiB：32个固定公钥、各1024个密钥/包撤销指纹；不读取公钥或策略内容。",
        )],
        Kind::Auxiliary => vec![Usage::new(
            "metadata_lock",
            "元数据锁文件",
            None,
            None,
            None,
            "锁文件只报告观察长度；不删除、不计入对应状态JSON的字节上限。",
        )],
        Kind::Revocations => vec![Usage::new(
            "permission_revocations",
            "插件撤权版本标记",
            None,
            None,
            None,
            "未声明统一根字节配额；不读取标记值，不推断实际权限。",
        )],
    }
}
fn hex(value: &str, len: usize) -> bool {
    value.len() == len && value.bytes().all(|ch| ch.is_ascii_hexdigit())
}
fn classify(kind: Kind, relative: &Path) -> (usize, bool) {
    let parts = relative
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    let leaf = parts.last().map(String::as_str).unwrap_or("");
    match kind {
        Kind::Storage => {
            if parts
                .first()
                .is_some_and(|part| part == ".storage-migrations")
            {
                return (2, matches!(leaf, "backup.json" | "pending.json"));
            }
            if parts.len() == 1 && leaf == ".storage-revisions.json" {
                return (1, true);
            }
            if parts.len() == 2
                && hex(&parts[0], 64)
                && leaf.strip_suffix(".json").is_some_and(|name| hex(name, 64))
            {
                return (0, true);
            }
            (3, false)
        }
        Kind::Ledger => (
            0,
            parts.len() == 2
                && hex(&parts[0], 64)
                && leaf.strip_suffix(".json").is_some_and(|name| hex(name, 2)),
        ),
        Kind::Diagnostics => (0, leaf == "history.json" && parts.len() <= 1),
        Kind::Supervisor => (0, leaf == "state.json" && parts.len() <= 1),
        _ => (0, true),
    }
}
fn anomaly(root: &mut RootUsage, issue: &str) {
    if root.anomalies.len() < 24 && !root.anomalies.iter().any(|known| known == issue) {
        root.anomalies.push(issue.into());
    }
}
fn scan(spec: &RootSpec, budget: &mut ScanBudget) -> RootUsage {
    let mut result = RootUsage {
        id: spec.id.into(),
        path: spec.path.display().to_string(),
        status: "complete".into(),
        observed_bytes: 0,
        exact_bytes: Some(0),
        files: 0,
        directories: 0,
        scanned_entries: 0,
        rejected_links: 0,
        unreadable_entries: 0,
        anomalies: vec![],
        categories: categories(spec.kind),
    };
    if let Err(error) = safe_ancestors(&spec.path) {
        result.status = if error.contains("link") {
            "unsafe"
        } else {
            "unavailable"
        }
        .into();
        if error.contains("link") {
            result.rejected_links = 1;
        }
        anomaly(&mut result, &error);
        finish(&mut result);
        return result;
    }
    let metadata = match std::fs::symlink_metadata(&spec.path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            result.status = "missing".into();
            return result;
        }
        Err(error) => {
            result.status = "unavailable".into();
            result.unreadable_entries = 1;
            anomaly(&mut result, &format!("root_unavailable:{:?}", error.kind()));
            finish(&mut result);
            return result;
        }
    };
    if reparse(&metadata) {
        result.status = "unsafe".into();
        result.rejected_links = 1;
        anomaly(&mut result, "root_link_rejected");
        finish(&mut result);
        return result;
    }
    let mut queue = VecDeque::from([(spec.path.clone(), 0usize, Some(metadata))]);
    while let Some((path, depth, known)) = queue.pop_front() {
        if budget.exhausted() {
            result.status = "partial".into();
            anomaly(&mut result, "shared_scan_budget_exhausted");
            break;
        }
        budget.entries += 1;
        result.scanned_entries += 1;
        let metadata = match known
            .map(Ok)
            .unwrap_or_else(|| std::fs::symlink_metadata(&path))
        {
            Ok(meta) => meta,
            Err(error) => {
                result.status = "partial".into();
                result.unreadable_entries += 1;
                anomaly(
                    &mut result,
                    &format!("entry_unavailable:{:?}", error.kind()),
                );
                continue;
            }
        };
        if reparse(&metadata) {
            result.status = "partial".into();
            result.rejected_links += 1;
            anomaly(&mut result, "link_or_reparse_point_rejected");
            continue;
        }
        if metadata.is_dir() {
            budget.directories += 1;
            result.directories += 1;
            if depth >= MAX_DEPTH {
                result.status = "partial".into();
                anomaly(&mut result, "depth_limit_reached");
                continue;
            }
            match std::fs::read_dir(&path) {
                Ok(entries) => {
                    for entry in entries {
                        if budget.exhausted()
                            || queue.len().saturating_add(budget.entries) >= MAX_ENTRIES
                        {
                            result.status = "partial".into();
                            anomaly(&mut result, "shared_scan_budget_exhausted");
                            break;
                        }
                        match entry {
                            Ok(entry) => queue.push_back((entry.path(), depth + 1, None)),
                            Err(error) => {
                                result.status = "partial".into();
                                result.unreadable_entries += 1;
                                anomaly(
                                    &mut result,
                                    &format!("directory_entry_unavailable:{:?}", error.kind()),
                                );
                            }
                        }
                    }
                }
                Err(error) => {
                    result.status = "partial".into();
                    result.unreadable_entries += 1;
                    anomaly(
                        &mut result,
                        &format!("directory_unavailable:{:?}", error.kind()),
                    );
                }
            }
        } else if metadata.is_file() {
            let relative = path.strip_prefix(&spec.path).unwrap_or(&path);
            let (index, budgeted) = classify(spec.kind, relative);
            let usage = &mut result.categories[index];
            usage.observed_bytes = usage.observed_bytes.saturating_add(metadata.len());
            usage.files += 1;
            if budgeted {
                usage.budgeted_bytes = usage
                    .budgeted_bytes
                    .map(|value| value.saturating_add(metadata.len()));
                usage.budgeted_files = usage.budgeted_files.map(|count| count + 1);
                usage.largest_budgeted_file_bytes = usage
                    .largest_budgeted_file_bytes
                    .map(|value| value.max(metadata.len()));
            }
            if let Some(total) = result.observed_bytes.checked_add(metadata.len()) {
                result.observed_bytes = total;
            } else {
                result.observed_bytes = u64::MAX;
                result.status = "partial".into();
                anomaly(&mut result, "byte_counter_overflow");
            }
            result.files += 1;
        } else {
            result.status = "partial".into();
            anomaly(&mut result, "special_file_rejected");
        }
    }
    finish(&mut result);
    result
}
fn finish(root: &mut RootUsage) {
    let complete = matches!(root.status.as_str(), "complete" | "missing");
    root.exact_bytes = complete.then_some(root.observed_bytes);
    for usage in &mut root.categories {
        usage.exact_bytes = complete.then_some(usage.observed_bytes);
        if !complete {
            usage.budgeted_bytes = None;
            usage.budgeted_files = None;
            usage.largest_budgeted_file_bytes = None;
        }
    }
}
fn inventory(app_data: &Path, settings_parent: &Path) -> serde_json::Value {
    let specs = vec![
        RootSpec {
            id: "plugin_storage",
            path: app_data.join("plugin-storage"),
            kind: Kind::Storage,
        },
        RootSpec {
            id: "plugin_tasks",
            path: app_data.join("plugin-task-ledger"),
            kind: Kind::Ledger,
        },
        RootSpec {
            id: "plugin_diagnostics",
            path: app_data.join("plugin-execution-diagnostics"),
            kind: Kind::Diagnostics,
        },
        RootSpec {
            id: "mcp_supervisor",
            path: settings_parent.join("mcp-failure-supervisor"),
            kind: Kind::Supervisor,
        },
        RootSpec {
            id: "plugin_grants",
            path: app_data.join("plugin-host-grants.json"),
            kind: Kind::Grants,
        },
        RootSpec {
            id: "plugin_revocations",
            path: app_data.join("plugin-host-revocations"),
            kind: Kind::Revocations,
        },
        RootSpec {
            id: "plugin_grants_lock",
            path: app_data.join("plugin-host-grants.lock"),
            kind: Kind::Auxiliary,
        },
        RootSpec {
            id: "plugin_source_policy",
            path: settings_parent.join("plugin-source-policy.json"),
            kind: Kind::SourcePolicy,
        },
        RootSpec {
            id: "plugin_source_policy_lock",
            path: settings_parent.join("plugin-source-policy.lock"),
            kind: Kind::Auxiliary,
        },
    ];
    let mut budget = ScanBudget {
        started: Instant::now(),
        entries: 0,
        directories: 0,
    };
    let roots = specs
        .iter()
        .map(|spec| scan(spec, &mut budget))
        .collect::<Vec<_>>();
    let total = roots
        .iter()
        .try_fold(0u64, |total, root| total.checked_add(root.observed_bytes));
    let observed = total.unwrap_or(u64::MAX);
    let complete = total.is_some()
        && roots
            .iter()
            .all(|root| matches!(root.status.as_str(), "complete" | "missing"));
    serde_json::json!({"schemaVersion":1,"sampledAtMs":SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis(),"scope":"host_metadata_actual_roots","requestScheduler":super::plugin_host::scheduler::shared().snapshot(),"mcpCatalogLimits":poem_mcp::catalog_pagination_limits(),"readOnly":true,"businessValuesRead":false,"logicalFileBytes":true,"atomicSnapshot":false,"complete":complete,"observedBytes":observed,"exactBytes":if complete{Some(observed)}else{None},"roots":roots,"scanLimits":{"maxEntries":MAX_ENTRIES,"maxDirectories":MAX_DIRECTORIES,"maxDepth":MAX_DEPTH,"maxDurationMs":MAX_DURATION_MS,"cooperativeDeadline":true},"unmeasured":["process_cpu","process_rss","plugin_install_cache","download_temporary_files","actual_disk_allocation","actual_task_and_metadata_record_counts"]})
}
#[tauri::command]
pub async fn inspect_plugin_resource_usage(
    state: State<'_, GuiState>,
) -> Result<serde_json::Value, String> {
    let app_data = state
        .app_handle
        .path()
        .app_data_dir()
        .map_err(|error| format!("Application data root unavailable: {error}"))?;
    let settings = poem_config::user_settings_file_path();
    let settings_parent = settings
        .parent()
        .ok_or("User settings root unavailable")?
        .to_path_buf();
    let settings_parent = if settings_parent.is_absolute() {
        settings_parent
    } else {
        std::env::current_dir()
            .map_err(|error| error.to_string())?
            .join(settings_parent)
    };
    tauri::async_runtime::spawn_blocking(move || -> Result<serde_json::Value, String> {
        let _guard = SCAN_LOCK.try_lock().map_err(|_| {
            "A plugin resource scan is already running; retry after it finishes".to_string()
        })?;
        Ok(inventory(&app_data, &settings_parent))
    })
    .await
    .map_err(|error| error.to_string())?
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_roots_do_not_allocate_and_business_values_are_not_parsed() {
        let root = tempfile::tempdir().unwrap();
        let app = root.path().join("app");
        let config = root.path().join("config");
        let missing = inventory(&app, &config);
        assert_eq!(missing["complete"], true);
        assert_eq!(missing["exactBytes"], 0);
        assert!(!app.exists());
        let namespace = app.join("plugin-storage").join("a".repeat(64));
        std::fs::create_dir_all(&namespace).unwrap();
        std::fs::write(
            namespace.join(format!("{}.json", "b".repeat(64))),
            b"not JSON secret",
        )
        .unwrap();
        let sampled = inventory(&app, &config);
        assert_eq!(sampled["observedBytes"], 15);
        assert!(!sampled.to_string().contains("not JSON secret"));
    }
    #[test]
    fn shared_budget_exhaustion_is_unknown_not_zero() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("x"), b"value").unwrap();
        let spec = RootSpec {
            id: "test",
            path: root.path().into(),
            kind: Kind::Storage,
        };
        let mut budget = ScanBudget {
            started: Instant::now(),
            entries: MAX_ENTRIES,
            directories: 0,
        };
        let result = scan(&spec, &mut budget);
        assert_eq!(result.status, "partial");
        assert!(result.exact_bytes.is_none());
        assert!(
            result
                .categories
                .iter()
                .all(|category| category.budgeted_bytes.is_none())
        );
    }
}
