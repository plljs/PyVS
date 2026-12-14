//! Diff 模块。
//!
//! 旧版 `/diff` 是 React/Ink `DiffDialog` 交互命令。默认来源是当前工作树的
//! `git diff HEAD`，同时还能切换到每个 turn 的工具编辑 diff。Rust CLI 迁移
//! 当前 git diff 的只读数据面；turn 来源、文件选择器和 detail 交互仍由 TUI
//! runtime 后续迁移，不能伪装成完整 `DiffDialog`。

use crate::{CliContext, CliError};
use poem_i18n::{t, t_with_params};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

const MAX_FILES: usize = 50;
const MAX_FILES_FOR_DETAILS: usize = 500;
const MAX_DIFF_SIZE_BYTES: usize = 1_000_000;
const MAX_LINES_PER_FILE: usize = 400;

/// Diff 统计信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffStats {
    /// 变更文件数。
    pub changed_files: usize,
    /// 新增行数。
    pub insertions: usize,
    /// 删除行数。
    pub deletions: usize,
    /// 原始 diff 输出。
    pub raw_output: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DiffFile {
    path: String,
    lines_added: usize,
    lines_removed: usize,
    is_binary: bool,
    is_large_file: bool,
    is_truncated: bool,
    is_untracked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GitDiffData {
    stats: DiffStats,
    files: Vec<DiffFile>,
    details_skipped: bool,
    unavailable_reason: Option<String>,
}

/// 渲染 diff 命令输出。
///
/// `context` 是 CLI 上下文；CLI 输出是 TS `DiffDialog` 默认 current source
/// (`git diff HEAD`) 的只读文本视图，不包含 turn source 切换或交互 detail view。
///
/// 输出采用设计规范的树形层级文本 UI：
/// - ● Update(文件路径) 标记每个变更文件
/// - └ Added X lines, removed Y lines 展示变更统计
/// - 文件列表用缩进区分
pub fn render_diff(context: &CliContext) -> Result<String, CliError> {
    let data = load_current_git_diff(context)?;
    let renderer = crate::ui_render::TaskRenderer::new();
    let mut lines = Vec::new();

    // 总览标题
    lines.push(renderer.render_task_header(
        crate::ui_render::TaskKind::Text,
        &format!(
            "Uncommitted changes (git diff HEAD): {} {} {}",
            plural(data.stats.changed_files, "file"),
            signed_count(data.stats.insertions, '+'),
            signed_count(data.stats.deletions, '-')
        ),
    ));

    if let Some(reason) = &data.unavailable_reason {
        lines.push(renderer.render_sub_info(&format!("diff_unavailable={reason}")));
        lines.push(renderer.render_sub_info(&t("cli.diff.workingTreeCleanOrUnavailable")));
        return Ok(lines.join("\n"));
    }

    if data.details_skipped {
        lines.push(renderer.render_sub_info(&format!(
            "details_skipped=files_count_exceeds_{}",
            MAX_FILES_FOR_DETAILS
        )));
        return Ok(lines.join("\n"));
    }

    if data.files.is_empty() {
        lines.push(renderer.render_sub_info(&t("cli.diff.workingTreeClean")));
        return Ok(lines.join("\n"));
    }

    // 每个文件一个变更块
    for file in &data.files {
        lines.push(render_file_block(&renderer, file));
    }
    Ok(lines.join("\n"))
}

/// 渲染单个文件的变更块。
fn render_file_block(renderer: &crate::ui_render::TaskRenderer, file: &DiffFile) -> String {
    let kind = if file.is_untracked {
        crate::ui_render::TaskKind::Added
    } else {
        crate::ui_render::TaskKind::Update
    };

    let mut block = renderer.render_task_header(kind, &file.path);

    if file.is_untracked {
        block.push('\n');
        block.push_str(&renderer.render_sub_info("untracked file"));
    } else if file.is_binary {
        block.push('\n');
        block.push_str(&renderer.render_sub_info("Binary file"));
    } else if file.is_large_file {
        block.push('\n');
        block.push_str(&renderer.render_sub_info("Large file modified"));
    } else {
        block.push('\n');
        block.push_str(&renderer.render_change_stats(file.lines_added, file.lines_removed));
        if file.is_truncated {
            block.push_str(&renderer.render_sub_info("truncated"));
        }
    }
    block
}

/// 渲染 diff 统计。
///
/// `context` 是 CLI 上下文；统计来源与 `render_diff` 一致。
pub fn render_diff_stats(context: &CliContext) -> Result<String, CliError> {
    let data = load_current_git_diff(context)?;
    let renderer = crate::ui_render::TaskRenderer::new();
    let mut lines = Vec::new();

    lines.push(renderer.render_task_header(
        crate::ui_render::TaskKind::Text,
        &format!(
            "Diff stats (git diff HEAD): {} {} {}",
            plural(data.stats.changed_files, "file"),
            signed_count(data.stats.insertions, '+'),
            signed_count(data.stats.deletions, '-')
        ),
    ));

    if let Some(reason) = &data.unavailable_reason {
        lines.push(renderer.render_sub_info(&format!("diff_unavailable={reason}")));
    }
    if data.details_skipped {
        lines.push(renderer.render_sub_info(&format!(
            "details_skipped=files_count_exceeds_{}",
            MAX_FILES_FOR_DETAILS
        )));
    }
    Ok(lines.join("\n"))
}

fn load_current_git_diff(context: &CliContext) -> Result<GitDiffData, CliError> {
    let workspace = &context.workspace_root;
    if !is_git_repository(workspace)? {
        return Ok(unavailable_diff("not_git_repository"));
    }
    if transient_git_state(workspace)? {
        return Ok(unavailable_diff("transient_git_state"));
    }

    if let Some(shortstat) = git_output(
        workspace,
        &["--no-optional-locks", "diff", "HEAD", "--shortstat"],
    )?
    .and_then(|output| parse_shortstat(&output))
    {
        if shortstat.changed_files > MAX_FILES_FOR_DETAILS {
            return Ok(GitDiffData {
                stats: shortstat,
                files: Vec::new(),
                details_skipped: true,
                unavailable_reason: None,
            });
        }
    }

    let Some(numstat_output) = git_output(
        workspace,
        &["--no-optional-locks", "diff", "HEAD", "--numstat"],
    )?
    else {
        return Ok(unavailable_diff("git_numstat_failed"));
    };
    let (mut stats, mut per_file) = parse_git_numstat(&numstat_output);
    let remaining_slots = MAX_FILES.saturating_sub(per_file.len());
    if remaining_slots > 0 {
        if let Some(untracked) = fetch_untracked_files(workspace, remaining_slots)? {
            stats.changed_files += untracked.len();
            per_file.extend(untracked);
        }
    }

    let hunk_paths = git_output(workspace, &["--no-optional-locks", "diff", "HEAD"])?
        .map(|output| parse_git_diff_hunk_paths(&output))
        .unwrap_or_default();
    let mut files = per_file
        .into_values()
        .map(|mut file| {
            let has_hunks = hunk_paths.contains(&file.path);
            let total_lines = file.lines_added + file.lines_removed;
            file.is_large_file =
                !file.is_binary && !file.is_untracked && !has_hunks && total_lines > 0;
            file.is_truncated = !file.is_large_file
                && !file.is_binary
                && !file.is_untracked
                && total_lines > MAX_LINES_PER_FILE;
            file
        })
        .collect::<Vec<_>>();
    files.sort_by(|left, right| left.path.cmp(&right.path));

    Ok(GitDiffData {
        stats,
        files,
        details_skipped: false,
        unavailable_reason: None,
    })
}

fn unavailable_diff(reason: &str) -> GitDiffData {
    GitDiffData {
        stats: DiffStats {
            changed_files: 0,
            insertions: 0,
            deletions: 0,
            raw_output: String::new(),
        },
        files: Vec::new(),
        details_skipped: false,
        unavailable_reason: Some(reason.to_string()),
    }
}

fn is_git_repository(workspace: &Path) -> Result<bool, CliError> {
    Ok(
        git_output(workspace, &["rev-parse", "--is-inside-work-tree"])?
            .map(|output| output.trim() == "true")
            .unwrap_or(false),
    )
}

fn transient_git_state(workspace: &Path) -> Result<bool, CliError> {
    let Some(git_dir) = git_output(workspace, &["rev-parse", "--git-dir"])? else {
        return Ok(false);
    };
    let git_dir_path = workspace.join(git_dir.trim());
    for file in [
        "MERGE_HEAD",
        "REBASE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
    ] {
        if git_dir_path.join(file).exists() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn fetch_untracked_files(
    workspace: &Path,
    max_files: usize,
) -> Result<Option<BTreeMap<String, DiffFile>>, CliError> {
    let Some(output) = git_output(
        workspace,
        &[
            "--no-optional-locks",
            "ls-files",
            "--others",
            "--exclude-standard",
        ],
    )?
    else {
        return Ok(None);
    };
    let files = output
        .lines()
        .filter(|line| !line.trim().is_empty())
        .take(max_files)
        .map(|path| {
            (
                path.to_string(),
                DiffFile {
                    path: path.to_string(),
                    lines_added: 0,
                    lines_removed: 0,
                    is_binary: false,
                    is_large_file: false,
                    is_truncated: false,
                    is_untracked: true,
                },
            )
        })
        .collect::<BTreeMap<_, _>>();
    Ok((!files.is_empty()).then_some(files))
}

fn git_output(workspace: &Path, args: &[&str]) -> Result<Option<String>, CliError> {
    let output = Command::new("git")
        .args(args)
        .current_dir(workspace)
        .output()
        .map_err(|error| CliError::Config {
            reason: t_with_params("diff.needsGit", &[("error", &error.to_string())]),
        })?;
    if !output.status.success() {
        return Ok(None);
    }
    Ok(Some(String::from_utf8_lossy(&output.stdout).into_owned()))
}

fn parse_shortstat(output: &str) -> Option<DiffStats> {
    let normalized = output.replace(',', "");
    let mut files = None;
    let mut insertions = 0;
    let mut deletions = 0;
    let words = normalized.split_whitespace().collect::<Vec<_>>();
    for window in words.windows(3) {
        match window {
            [count, "files" | "file", "changed"] => files = count.parse::<usize>().ok(),
            [count, "insertions(+)" | "insertion(+)", _] => {
                insertions = count.parse::<usize>().unwrap_or(0);
            }
            [count, "deletions(-)" | "deletion(-)", _] => {
                deletions = count.parse::<usize>().unwrap_or(0);
            }
            _ => {}
        }
    }
    if words.len() >= 2 {
        for index in 0..words.len().saturating_sub(1) {
            match words[index + 1] {
                "insertions(+)" | "insertion(+)" => {
                    insertions = words[index].parse::<usize>().unwrap_or(0);
                }
                "deletions(-)" | "deletion(-)" => {
                    deletions = words[index].parse::<usize>().unwrap_or(0);
                }
                _ => {}
            }
        }
    }
    files.map(|changed_files| DiffStats {
        changed_files,
        insertions,
        deletions,
        raw_output: output.to_string(),
    })
}

fn parse_git_numstat(output: &str) -> (DiffStats, BTreeMap<String, DiffFile>) {
    let mut changed_files = 0;
    let mut insertions = 0;
    let mut deletions = 0;
    let mut per_file = BTreeMap::new();

    for line in output.lines().filter(|line| !line.trim().is_empty()) {
        let parts = line.split('\t').collect::<Vec<_>>();
        if parts.len() < 3 {
            continue;
        }
        changed_files += 1;
        let added = parts[0];
        let removed = parts[1];
        let path = parts[2..].join("\t");
        let is_binary = added == "-" || removed == "-";
        let lines_added = (!is_binary)
            .then(|| added.parse::<usize>().unwrap_or(0))
            .unwrap_or(0);
        let lines_removed = (!is_binary)
            .then(|| removed.parse::<usize>().unwrap_or(0))
            .unwrap_or(0);
        insertions += lines_added;
        deletions += lines_removed;
        if per_file.len() < MAX_FILES {
            per_file.insert(
                path.clone(),
                DiffFile {
                    path,
                    lines_added,
                    lines_removed,
                    is_binary,
                    is_large_file: false,
                    is_truncated: false,
                    is_untracked: false,
                },
            );
        }
    }

    (
        DiffStats {
            changed_files,
            insertions,
            deletions,
            raw_output: output.to_string(),
        },
        per_file,
    )
}

fn parse_git_diff_hunk_paths(output: &str) -> BTreeSet<String> {
    if output.len() > MAX_DIFF_SIZE_BYTES {
        return BTreeSet::new();
    }
    let mut paths = BTreeSet::new();
    for file_diff in output
        .split("\ndiff --git ")
        .filter(|chunk| !chunk.trim().is_empty())
    {
        let first_line = file_diff
            .strip_prefix("diff --git ")
            .unwrap_or(file_diff)
            .lines()
            .next()
            .unwrap_or_default();
        let parts = first_line.split_whitespace().collect::<Vec<_>>();
        if parts.len() >= 2 && file_diff.contains("\n@@ ") {
            let path = parts[1].strip_prefix("b/").unwrap_or(parts[1]).to_string();
            paths.insert(path);
        }
    }
    paths
}

fn signed_count(count: usize, sign: char) -> String {
    format!("{sign}{count}")
}

fn plural(count: usize, singular: &str) -> String {
    if count == 1 {
        format!("{count} {singular}")
    } else {
        format!("{count} {singular}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn diff_renders_current_git_diff_like_ts_diff_dialog_default_source() {
        let root = temp_root("poem-cli-diff-current");
        init_repo(&root);
        fs::write(root.join("tracked.txt"), "alpha\nbeta changed\ngamma\n").unwrap();
        fs::write(root.join("new.txt"), "new file\n").unwrap();

        let context = CliContext::snapshot().with_workspace_root(root.clone());
        let output = render_diff(&context).unwrap();

        // 新格式：树形层级文本 UI
        assert!(output.contains("Uncommitted changes"));
        assert!(output.contains("git diff HEAD"));
        assert!(output.contains("2 files"));
        assert!(output.contains("+1"));
        assert!(output.contains("-1"));
        assert!(output.contains("new.txt"));
        assert!(output.contains("tracked.txt"));
        assert!(output.contains("untracked file"));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn diff_stats_reads_same_git_diff_head_source() {
        let root = temp_root("poem-cli-diff-stats");
        init_repo(&root);
        fs::write(root.join("tracked.txt"), "alpha\nbeta changed\ngamma\n").unwrap();

        let context = CliContext::snapshot().with_workspace_root(root.clone());
        let output = render_diff_stats(&context).unwrap();

        // 新格式：树形层级
        assert!(output.contains("Diff stats"));
        assert!(output.contains("1 file"));
        assert!(output.contains("+1"));
        assert!(output.contains("-1"));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn diff_reports_unavailable_source_without_fake_success_when_not_git() {
        let root = temp_root("poem-cli-diff-not-git");
        fs::create_dir_all(&root).unwrap();

        let context = CliContext::snapshot().with_workspace_root(root.clone());
        let output = render_diff(&context).unwrap();

        // 新格式：错误信息在子行
        assert!(output.contains("diff_unavailable=not_git_repository"));
        assert!(output.contains("Working tree is clean"));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn parse_shortstat_handles_ts_git_output_shape() {
        let stats =
            parse_shortstat(" 2 files changed, 10 insertions(+), 3 deletions(-)\n").unwrap();
        assert_eq!(stats.changed_files, 2);
        assert_eq!(stats.insertions, 10);
        assert_eq!(stats.deletions, 3);
    }

    #[test]
    fn parse_numstat_preserves_tabbed_paths_like_ts() {
        let (stats, files) = parse_git_numstat("1\t2\tsrc\todd.txt\n-\t-\timage.png\n");
        assert_eq!(stats.changed_files, 2);
        assert_eq!(stats.insertions, 1);
        assert_eq!(stats.deletions, 2);
        assert!(files.contains_key("src\todd.txt"));
        assert!(files.get("image.png").unwrap().is_binary);
    }

    fn init_repo(root: &Path) {
        fs::create_dir_all(root).unwrap();
        git(root, &["init"]);
        git(root, &["config", "user.email", "test@example.invalid"]);
        git(root, &["config", "user.name", "Test User"]);
        fs::write(root.join("tracked.txt"), "alpha\nbeta\ngamma\n").unwrap();
        git(root, &["add", "tracked.txt"]);
        git(root, &["commit", "-m", "initial"]);
    }

    fn git(root: &Path, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn temp_root(prefix: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("{prefix}-{nonce}"))
    }
}
