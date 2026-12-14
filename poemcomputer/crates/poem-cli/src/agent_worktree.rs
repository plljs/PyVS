//! Git worktree isolation for Agent launches (`isolation: "worktree"`).
//!
//! The worktree is created under `<workspace>/.poem/worktrees/<sanitized agent name>`
//! on a new branch `poem-agent-<sanitized agent name>`. Git is invoked with an
//! argument array (never a shell string) and every invocation is bounded by a
//! timeout. When the agent finishes, the worktree is removed only if it has no
//! uncommitted changes; otherwise it is kept and its path and branch are reported.

use poem_i18n::{t, t_with_params};
use poem_tools::ToolError;
use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const GIT_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_COMPONENT_LEN: usize = 64;

/// Result of finishing a worktree lease.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeOutcome {
    /// The worktree had no changes and was removed.
    Removed,
    /// The worktree is kept on disk so the parent can inspect or merge it.
    Kept {
        path: PathBuf,
        branch: String,
        reason: String,
    },
}

#[derive(Debug)]
struct LeaseInner {
    repo_root: PathBuf,
    path: PathBuf,
    branch: String,
    child_cwd: PathBuf,
}

/// A worktree created for one agent launch.
///
/// Call [`AgentWorktreeLease::finish`] when the agent has completed to decide
/// between removal and keeping. If the lease is dropped without `finish` (for
/// example on an early error return), the same cleanup rule is applied.
#[derive(Debug)]
pub struct AgentWorktreeLease {
    inner: Option<LeaseInner>,
}

impl AgentWorktreeLease {
    /// Creates a worktree for `agent_name` inside the git repository containing
    /// `workspace_root`. Fails closed when the workspace is not a git work tree,
    /// git is unavailable, or creation fails.
    pub fn create(workspace_root: &Path, agent_name: &str) -> Result<Self, ToolError> {
        let inside = run_git(
            workspace_root,
            &[OsStr::new("rev-parse"), OsStr::new("--is-inside-work-tree")],
        )
        .map_err(|reason| ToolError::InvalidInput {
            reason: t_with_params(
                "cli.agentWorktree.requiresGitRepoWithReason",
                &[("reason", reason.as_str())],
            ),
        })?;
        if inside.trim() != "true" {
            return Err(ToolError::InvalidInput {
                reason: t("cli.agentWorktree.requiresGitRepo"),
            });
        }

        let component = sanitize_agent_component(agent_name);
        let path = workspace_root
            .join(".poem")
            .join("worktrees")
            .join(&component);
        let branch = format!("poem-agent-{component}");
        if path.exists() {
            return Err(ToolError::InvalidInput {
                reason: t_with_params(
                    "cli.agentWorktree.targetExists",
                    &[("path", path.display().to_string().as_str())],
                ),
            });
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| ToolError::InvalidInput {
                reason: t_with_params(
                    "cli.agentWorktree.createParentFailed",
                    &[
                        ("path", parent.display().to_string().as_str()),
                        ("error", error.to_string().as_str()),
                    ],
                ),
            })?;
        }
        run_git(
            workspace_root,
            &[
                OsStr::new("worktree"),
                OsStr::new("add"),
                OsStr::new("-b"),
                OsStr::new(&branch),
                path.as_os_str(),
                OsStr::new("HEAD"),
            ],
        )
        .map_err(|reason| ToolError::InvalidInput {
            reason: t_with_params(
                "cli.agentWorktree.createFailed",
                &[
                    ("path", path.display().to_string().as_str()),
                    ("reason", reason.as_str()),
                ],
            ),
        })?;

        // The child must see only the parent's subdirectory of the repo, not the
        // whole repository, so map the workspace's repo-relative prefix into the worktree.
        let prefix = run_git(
            workspace_root,
            &[OsStr::new("rev-parse"), OsStr::new("--show-prefix")],
        )
        .map_err(|reason| ToolError::InvalidInput {
            reason: t_with_params(
                "cli.agentWorktree.resolvePrefixFailed",
                &[("reason", reason.as_str())],
            ),
        })?;
        let child_cwd = prefix
            .trim_matches('/')
            .split('/')
            .filter(|segment| !segment.is_empty())
            .fold(path.clone(), |acc, segment| acc.join(segment));

        Ok(Self {
            inner: Some(LeaseInner {
                repo_root: workspace_root.to_path_buf(),
                path,
                branch,
                child_cwd,
            }),
        })
    }

    /// Directory the agent should run in: the workspace's position inside the worktree.
    pub fn child_cwd(&self) -> &Path {
        &self
            .inner
            .as_ref()
            .expect("lease already finished")
            .child_cwd
    }

    /// Root of the created worktree.
    pub fn path(&self) -> &Path {
        &self.inner.as_ref().expect("lease already finished").path
    }

    /// Branch created for the worktree.
    pub fn branch(&self) -> &str {
        &self.inner.as_ref().expect("lease already finished").branch
    }

    /// Removes the worktree when it is clean, otherwise keeps it.
    pub fn finish(mut self) -> WorktreeOutcome {
        let inner = self.inner.take().expect("lease already finished");
        cleanup(inner)
    }
}

impl Drop for AgentWorktreeLease {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.take() {
            let outcome = cleanup(inner);
            tracing::warn!(?outcome, "{}", t("cli.log.worktreeLeaseDropped"));
        }
    }
}

fn cleanup(inner: LeaseInner) -> WorktreeOutcome {
    let kept = |reason: String| WorktreeOutcome::Kept {
        path: inner.path.clone(),
        branch: inner.branch.clone(),
        reason,
    };
    // Fail closed: if the state cannot be verified, keep the worktree.
    let status = match run_git(
        &inner.path,
        &[OsStr::new("status"), OsStr::new("--porcelain")],
    ) {
        Ok(status) => status,
        Err(error) => {
            return kept(t_with_params(
                "cli.agentWorktree.verifyFailed",
                &[("error", error.as_str())],
            ));
        }
    };
    if !status.trim().is_empty() {
        return kept(t("cli.agentWorktree.uncommittedChanges"));
    }
    // The status check above proved there are no tracked or untracked changes,
    // so `--force` only drops ignored build output inside the agent's own worktree.
    match run_git(
        &inner.repo_root,
        &[
            OsStr::new("worktree"),
            OsStr::new("remove"),
            OsStr::new("--force"),
            inner.path.as_os_str(),
        ],
    ) {
        Ok(_) => {}
        Err(error) => {
            return kept(t_with_params(
                "cli.agentWorktree.removalFailed",
                &[("error", error.as_str())],
            ));
        }
    }
    // `branch -d` refuses to delete a branch with commits not merged into HEAD,
    // so commits made by the agent keep their branch.
    if let Err(error) = run_git(
        &inner.repo_root,
        &[
            OsStr::new("branch"),
            OsStr::new("-d"),
            OsStr::new(&inner.branch),
        ],
    ) {
        tracing::info!(branch = %inner.branch, error = %error, "{}", t("cli.log.worktreeBranchKept"));
    }
    WorktreeOutcome::Removed
}

/// Maps an agent name to a path- and branch-safe component.
///
/// Only ASCII letters, digits, `-` and `_` are kept (everything else becomes `-`),
/// so Windows reserved characters and trailing dots cannot survive. Windows device
/// names such as `CON` or `COM1` are prefixed.
pub fn sanitize_agent_component(name: &str) -> String {
    let mapped: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(MAX_COMPONENT_LEN)
        .collect();
    let trimmed = mapped.trim_matches('-');
    if trimmed.is_empty() {
        return "agent".to_string();
    }
    const RESERVED: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if RESERVED
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(trimmed))
    {
        return format!("agent-{trimmed}");
    }
    trimmed.to_string()
}

/// Runs git with an argument array, a bounded timeout, and no terminal prompts.
fn run_git(cwd: &Path, args: &[&OsStr]) -> Result<String, String> {
    let mut child = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            t_with_params(
                "cli.agentWorktree.gitCouldNotRun",
                &[("error", error.to_string().as_str())],
            )
        })?;
    let stdout_reader = child.stdout.take().map(read_to_end_in_thread);
    let stderr_reader = child.stderr.take().map(read_to_end_in_thread);

    let deadline = Instant::now() + GIT_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(t_with_params(
                        "cli.agentWorktree.gitTimedOut",
                        &[("secs", GIT_TIMEOUT.as_secs().to_string().as_str())],
                    ));
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => {
                return Err(t_with_params(
                    "cli.agentWorktree.gitWaitFailed",
                    &[("error", error.to_string().as_str())],
                ));
            }
        }
    };
    let stdout = join_reader(stdout_reader);
    let stderr = join_reader(stderr_reader);
    if status.success() {
        Ok(String::from_utf8_lossy(&stdout).trim().to_string())
    } else {
        let stderr = String::from_utf8_lossy(&stderr).trim().to_string();
        Err(if stderr.is_empty() {
            t_with_params(
                "cli.agentWorktree.gitExited",
                &[("status", status.to_string().as_str())],
            )
        } else {
            stderr
        })
    }
}

fn read_to_end_in_thread<R: Read + Send + 'static>(mut reader: R) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut buffer = Vec::new();
        let _ = reader.read_to_end(&mut buffer);
        buffer
    })
}

fn join_reader(handle: Option<thread::JoinHandle<Vec<u8>>>) -> Vec<u8> {
    handle
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_available() -> bool {
        match Command::new("git")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
        {
            Ok(status) => status.success(),
            Err(_) => false,
        }
    }

    /// Initializes a repo with one commit, or returns `None` (with a skip note) when git is missing.
    fn init_repo(label: &str) -> Option<tempfile::TempDir> {
        if !git_available() {
            eprintln!("skipping {label}: git is not available on PATH");
            return None;
        }
        let dir = tempfile::Builder::new()
            .prefix(&format!("poem-wt-{label}-"))
            .tempdir()
            .ok()?;
        let run = |args: &[&str]| {
            let output = Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .output()
                .expect("run git");
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        run(&["init", "-q"]);
        run(&["config", "user.email", "test@example.invalid"]);
        run(&["config", "user.name", "test"]);
        run(&["config", "commit.gpgsign", "false"]);
        std::fs::write(dir.path().join("README.md"), "seed\n").unwrap();
        run(&["add", "README.md"]);
        run(&["commit", "-q", "-m", "seed"]);
        Some(dir)
    }

    #[test]
    fn sanitize_agent_component_removes_windows_reserved_characters_and_names() {
        assert_eq!(sanitize_agent_component("reviewer-1"), "reviewer-1");
        assert_eq!(sanitize_agent_component(r"a/b\c:d*e?"), "a-b-c-d-e");
        assert_eq!(sanitize_agent_component("CON"), "agent-CON");
        assert_eq!(sanitize_agent_component("lpt1"), "agent-lpt1");
        assert_eq!(sanitize_agent_component("..."), "agent");
        assert_eq!(sanitize_agent_component("   "), "agent");
        assert!(sanitize_agent_component(&"x".repeat(200)).len() <= MAX_COMPONENT_LEN);
    }

    #[test]
    fn worktree_create_places_child_under_poem_worktrees_on_new_branch() {
        let Some(repo) = init_repo("create") else {
            return;
        };
        let lease = AgentWorktreeLease::create(repo.path(), "research-1").unwrap();

        assert_eq!(
            lease.path(),
            repo.path()
                .join(".poem")
                .join("worktrees")
                .join("research-1")
        );
        assert_eq!(lease.branch(), "poem-agent-research-1");
        assert!(lease.path().join("README.md").is_file());
        assert_eq!(lease.child_cwd(), lease.path());

        // Clean up through the normal path so the test leaves no registered worktree behind.
        assert_eq!(lease.finish(), WorktreeOutcome::Removed);
    }

    #[test]
    fn worktree_without_changes_is_removed_on_finish() {
        let Some(repo) = init_repo("clean") else {
            return;
        };
        let lease = AgentWorktreeLease::create(repo.path(), "clean-agent").unwrap();
        let path = lease.path().to_path_buf();

        assert_eq!(lease.finish(), WorktreeOutcome::Removed);
        assert!(!path.exists(), "clean worktree directory should be removed");
    }

    #[test]
    fn worktree_with_changes_is_kept_and_reported() {
        let Some(repo) = init_repo("dirty") else {
            return;
        };
        let lease = AgentWorktreeLease::create(repo.path(), "dirty-agent").unwrap();
        let path = lease.path().to_path_buf();
        std::fs::write(path.join("new-file.txt"), "agent output\n").unwrap();

        match lease.finish() {
            WorktreeOutcome::Kept {
                path: kept,
                branch,
                reason,
            } => {
                assert_eq!(kept, path);
                assert_eq!(branch, "poem-agent-dirty-agent");
                assert!(reason.contains("uncommitted"), "{reason}");
            }
            other => panic!("expected kept worktree, got {other:?}"),
        }
        assert!(
            path.join("new-file.txt").is_file(),
            "changed worktree must survive"
        );
    }

    #[test]
    fn worktree_create_fails_closed_for_non_git_workspace() {
        let dir = tempfile::Builder::new()
            .prefix("poem-wt-nongit-")
            .tempdir()
            .unwrap();
        if !git_available() {
            eprintln!("skipping non-git failure check details: git is not available");
        }
        // The temp directory is outside any repository on a normal machine, but a
        // parent repo could still exist. Only assert the failure when it is truly non-git.
        let inside_repo = Command::new("git")
            .args(["rev-parse", "--is-inside-work-tree"])
            .current_dir(dir.path())
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false);
        if inside_repo {
            eprintln!("skipping non-git failure: temp directory is inside another repository");
            return;
        }

        let error = AgentWorktreeLease::create(dir.path(), "x").unwrap_err();
        assert!(matches!(error, ToolError::InvalidInput { .. }));
        assert!(
            !dir.path().join(".poem").exists(),
            "no worktree directory may be created"
        );
    }
}
