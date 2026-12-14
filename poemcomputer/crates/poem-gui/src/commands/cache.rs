use poem_i18n::t_with_params;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use tauri::State;

use crate::GuiState;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PoemaiCacheSummary {
    pub root_path: String,
    pub exists: bool,
    pub poem_root_path: String,
    pub poem_exists: bool,
    pub session_count: usize,
    pub total_transcript_bytes: u64,
    pub total_task_count: usize,
    pub total_tool_result_count: usize,
    pub poem_entries: Vec<PoemDirectoryEntry>,
    pub sessions: Vec<PoemaiSessionSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PoemDirectoryEntry {
    pub name: String,
    pub path: String,
    pub exists: bool,
    pub is_dir: bool,
    pub file_count: usize,
    pub total_bytes: u64,
    pub writable: bool,
    pub purpose: String,
    pub children: Vec<PoemDirectoryEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PoemaiSessionSummary {
    pub id: String,
    pub path: String,
    pub transcript_path: Option<String>,
    pub transcript_bytes: u64,
    pub tasks_count: usize,
    pub tool_results_count: usize,
    pub modified_at: Option<i64>,
}

#[tauri::command]
pub fn inspect_poemai_cache(
    session_id: Option<String>,
    state: State<'_, GuiState>,
) -> Result<PoemaiCacheSummary, String> {
    let config =
        crate::commands::config::try_effective_config_for_session(session_id.as_deref(), &state)?;
    inspect_poemai_cache_for_root(PathBuf::from(config.working_directory))
}

fn sessions_root_for(
    session_id: Option<&str>,
    state: &State<'_, GuiState>,
) -> Result<PathBuf, String> {
    let config = crate::commands::config::try_effective_config_for_session(session_id, state)?;
    Ok(
        poem_config::cache_migration::workspace_state_directory(&PathBuf::from(
            config.working_directory,
        ))
        .join("sessions"),
    )
}

/// 列出保留期清理（或手动删除）移入隔离区、可以恢复的会话。
#[tauri::command]
pub fn list_quarantined_sessions(
    session_id: Option<String>,
    state: State<'_, GuiState>,
) -> Result<Vec<poem_session::QuarantinedSession>, String> {
    Ok(poem_session::list_quarantined(&sessions_root_for(
        session_id.as_deref(),
        &state,
    )?))
}

/// 把隔离区里的会话恢复到原位置；已有同名会话时拒绝覆盖。
#[tauri::command]
pub fn restore_quarantined_session(
    backup_name: String,
    session_id: Option<String>,
    state: State<'_, GuiState>,
) -> Result<String, String> {
    poem_session::restore_quarantined(
        &sessions_root_for(session_id.as_deref(), &state)?,
        &backup_name,
    )
}

fn inspect_poemai_cache_for_root(working_dir: PathBuf) -> Result<PoemaiCacheSummary, String> {
    let cache_root = poem_config::cache_migration::workspace_state_directory(&working_dir);
    let poem_root = working_dir.join(".poem");
    let sessions_root = cache_root.join("sessions");
    let mut sessions = Vec::new();

    if sessions_root.is_dir() {
        let entries = fs::read_dir(&sessions_root).map_err(|e| {
            t_with_params("gui.readPoemaiSessionsFailed", &[("error", &e.to_string())])
        })?;
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir()
                || path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with('.'))
            {
                continue;
            }
            sessions.push(inspect_session_dir(&path));
        }
    }

    sessions.sort_by(|a, b| {
        b.modified_at
            .cmp(&a.modified_at)
            .then_with(|| a.id.cmp(&b.id))
    });

    let total_transcript_bytes = sessions
        .iter()
        .map(|session| session.transcript_bytes)
        .sum();
    let total_task_count = sessions.iter().map(|session| session.tasks_count).sum();
    let total_tool_result_count = sessions
        .iter()
        .map(|session| session.tool_results_count)
        .sum();

    Ok(PoemaiCacheSummary {
        root_path: cache_root.display().to_string(),
        exists: cache_root.exists(),
        poem_root_path: poem_root.display().to_string(),
        poem_exists: poem_root.exists(),
        session_count: sessions.len(),
        total_transcript_bytes,
        total_task_count,
        total_tool_result_count,
        poem_entries: {
            let mut entries = inspect_poem_root(&poem_root);
            for (name, path) in [
                (
                    "cache",
                    poem_config::cache_migration::workspace_cache_directory(&working_dir),
                ),
                (
                    "plugins",
                    poem_config::cache_migration::workspace_plugins_directory(&working_dir),
                ),
            ] {
                entries.retain(|entry| entry.name != name);
                entries.push(inspect_poem_entry(&path, name, name, 1));
            }
            entries
        },
        sessions,
    })
}

fn inspect_poem_root(root: &Path) -> Vec<PoemDirectoryEntry> {
    let known = [
        ("skills", t_with_params("gui.poemDirSkills", &[])),
        ("rules", t_with_params("gui.poemDirRules", &[])),
        ("agent-memory", t_with_params("gui.poemDirAgentMemory", &[])),
        ("mcp", t_with_params("gui.poemDirMcp", &[])),
        ("sessions", t_with_params("gui.poemDirSessions", &[])),
        ("tasks", t_with_params("gui.poemDirTasks", &[])),
        ("plugins", t_with_params("gui.poemDirPlugins", &[])),
        ("commands", t_with_params("gui.poemDirCommands", &[])),
    ];

    let mut entries: Vec<PoemDirectoryEntry> = known
        .iter()
        .map(|(name, purpose)| inspect_poem_entry(&root.join(name), name, purpose, 1))
        .collect();

    if root.is_dir() {
        if let Ok(read_dir) = fs::read_dir(root) {
            for entry in read_dir.flatten() {
                let path = entry.path();
                let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
                    continue;
                };
                if known.iter().any(|(known_name, _)| *known_name == name) {
                    continue;
                }
                entries.push(inspect_poem_entry(
                    &path,
                    name,
                    &t_with_params("gui.poemDirUncategorized", &[]),
                    1,
                ));
            }
        }
    }

    entries.sort_by(|a, b| a.name.cmp(&b.name));
    entries
}

fn inspect_poem_entry(path: &Path, name: &str, purpose: &str, depth: usize) -> PoemDirectoryEntry {
    let exists = path.exists();
    let is_dir = path.is_dir();
    let (file_count, total_bytes) = entry_size(path);
    let children = if is_dir && depth > 0 {
        fs::read_dir(path)
            .ok()
            .into_iter()
            .flat_map(|entries| entries.flatten())
            .take(24)
            .filter_map(|entry| {
                let child = entry.path();
                let child_name = child.file_name()?.to_str()?.to_string();
                Some(inspect_poem_entry(
                    &child,
                    &child_name,
                    &t_with_params("gui.poemDirChildItem", &[]),
                    depth.saturating_sub(1),
                ))
            })
            .collect()
    } else {
        Vec::new()
    };

    PoemDirectoryEntry {
        name: name.to_string(),
        path: path.display().to_string(),
        exists,
        is_dir,
        file_count,
        total_bytes,
        writable: is_writable(path),
        purpose: purpose.to_string(),
        children,
    }
}

fn entry_size(path: &Path) -> (usize, u64) {
    if path.is_file() {
        return (1, fs::metadata(path).map(|m| m.len()).unwrap_or(0));
    }
    if !path.is_dir() {
        return (0, 0);
    }

    let mut files = 0usize;
    let mut bytes = 0u64;
    let Ok(entries) = fs::read_dir(path) else {
        return (0, 0);
    };
    for entry in entries.flatten() {
        let child = entry.path();
        if child.is_dir() {
            let (child_files, child_bytes) = entry_size(&child);
            files += child_files;
            bytes = bytes.saturating_add(child_bytes);
        } else if child.is_file() {
            files += 1;
            bytes = bytes.saturating_add(fs::metadata(&child).map(|m| m.len()).unwrap_or(0));
        }
    }
    (files, bytes)
}

fn is_writable(path: &Path) -> bool {
    let target = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf()
    };
    if !target.exists() {
        return target
            .parent()
            .map(|parent| is_writable(parent))
            .unwrap_or(false);
    }
    let probe = target.join(".poem-gui-write-probe.tmp");
    match fs::write(&probe, b"probe") {
        Ok(_) => {
            let _ = fs::remove_file(probe);
            true
        }
        Err(_) => false,
    }
}

fn inspect_session_dir(path: &Path) -> PoemaiSessionSummary {
    let id = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("unknown")
        .to_string();
    let transcript_path = path.join("transcript.poemai.txt");
    let transcript_bytes = fs::metadata(&transcript_path).map(|m| m.len()).unwrap_or(0);
    let transcript_path_value = transcript_path
        .exists()
        .then(|| transcript_path.display().to_string());

    PoemaiSessionSummary {
        id,
        path: path.display().to_string(),
        transcript_path: transcript_path_value,
        transcript_bytes,
        tasks_count: count_files(&path.join("tasks")),
        tool_results_count: count_tool_output_files(&path.join("tool-results")),
        modified_at: modified_millis(path),
    }
}

/// `tool-results/` 里属于会话记账、而不是工具输出的文件。
const TOOL_RESULTS_BOOKKEEPING: [&str; 2] = ["todos.json", "tool-call-ledger.json"];

/// 统计真正落盘的工具输出（例如 shell 的超大输出）。
///
/// GUI 会话的工具结果完整保存在 transcript 里，不再另写 `tool-results/<id>.json`；
/// 这个目录里常驻的 `todos.json`、`tool-call-ledger.json` 是会话记账文件，`tasks/` 是
/// 后台任务目录，它们都不是「工具输出」，不能算进来。
fn count_tool_output_files(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            entry.path().is_file() && !TOOL_RESULTS_BOOKKEEPING.contains(&name.as_ref())
        })
        .count()
}

fn count_files(path: &Path) -> usize {
    if !path.is_dir() {
        return 0;
    }
    let mut count = 0;
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    for entry in entries.flatten() {
        let child = entry.path();
        if child.is_dir() {
            count += count_files(&child);
        } else if child.is_file() {
            count += 1;
        }
    }
    count
}

fn modified_millis(path: &Path) -> Option<i64> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    let duration = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(duration.as_millis().min(i64::MAX as u128) as i64)
}

#[cfg(test)]
mod tool_output_count_tests {
    use super::*;

    #[test]
    fn bookkeeping_files_and_task_dirs_are_not_counted_as_tool_outputs() {
        let dir = std::env::temp_dir().join(format!("poem-cache-count-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(dir.join("tasks")).unwrap();
        fs::write(dir.join("todos.json"), "[]").unwrap();
        fs::write(dir.join("tool-call-ledger.json"), "{}").unwrap();
        fs::write(dir.join("tasks").join("a.output"), "x").unwrap();
        assert_eq!(
            count_tool_output_files(&dir),
            0,
            "real session layout has no tool outputs"
        );
        fs::write(dir.join("toolu_1.txt"), "big output").unwrap();
        fs::write(dir.join("toolu_2.json"), "{}").unwrap();
        assert_eq!(count_tool_output_files(&dir), 2);
        assert_eq!(count_tool_output_files(&dir.join("missing")), 0);
        let _ = fs::remove_dir_all(dir);
    }
}
