//! 添加目录到上下文命令。

use crate::{CliContext, CliError};
use poem_i18n::{t, t_with_params};
use std::path::{Path, PathBuf};

/// 渲染添加目录命令输出。
///
/// `context` 是 CLI 上下文；`path` 是要添加的目录路径。
pub fn render_add_dir(context: &mut CliContext, path: &str) -> Result<String, CliError> {
    let path = path.trim();
    if path.is_empty() {
        return Err(CliError::InvalidInput {
            reason: t("cli.addDir.requiresPath"),
        });
    }
    let dir_path = resolve_directory_input(path, &context.workspace_root);
    let metadata = match std::fs::metadata(&dir_path) {
        Ok(metadata) => metadata,
        Err(error) => {
            let kind = error.kind();
            if matches!(
                kind,
                std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
            ) {
                return Err(CliError::Config {
                    reason: t_with_params(
                        "cli.addDir.pathNotFound",
                        &[("path", &dir_path.display().to_string())],
                    ),
                });
            }
            return Err(CliError::Config {
                reason: t_with_params(
                    "cli.cannotReadDirectory",
                    &[
                        ("path", &dir_path.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            });
        }
    };
    if !metadata.is_dir() {
        return Err(CliError::Config {
            reason: format!(
                "{} is not a directory. Did you mean to add the parent directory {}?",
                path,
                dir_path.parent().unwrap_or_else(|| Path::new("")).display()
            ),
        });
    }
    let dir_path = dir_path.canonicalize().map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.cannotResolveDirectory",
            &[
                ("path", &dir_path.display().to_string()),
                ("error", &error.to_string()),
            ],
        ),
    })?;
    if let Some(working_dir) = already_accessible(context, &dir_path) {
        return Err(CliError::Config {
            reason: format!(
                "{} is already accessible within the existing working directory {}.",
                path,
                working_dir.display()
            ),
        });
    }
    apply_session_add_dir(context, &dir_path);
    Ok(format!(
        "add-dir: added\npath={}\nworkspace={}\nscope=session\nsession_additional_working_dirs={}",
        dir_path.display(),
        context.workspace_root.display(),
        context.additional_working_dirs.join(",")
    ))
}

fn resolve_directory_input(path: &str, workspace_root: &Path) -> PathBuf {
    let expanded = expand_tilde(path);
    let candidate = PathBuf::from(expanded);
    if candidate.is_absolute() {
        candidate
    } else {
        workspace_root.join(candidate)
    }
}

fn expand_tilde(path: &str) -> String {
    if path == "~" || path.starts_with("~/") || path.starts_with("~\\") {
        if let Some(home) = home_dir() {
            let suffix = path
                .strip_prefix('~')
                .expect("path checked to start with tilde");
            return home
                .join(suffix.trim_start_matches(['/', '\\']))
                .to_string_lossy()
                .to_string();
        }
    }
    path.to_string()
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn already_accessible(context: &CliContext, dir: &Path) -> Option<PathBuf> {
    working_roots(context).into_iter().find(|root| {
        let root = root.canonicalize().unwrap_or_else(|_| root.clone());
        path_in_working_path(dir, &root)
    })
}

fn apply_session_add_dir(context: &mut CliContext, dir: &Path) {
    let dir = dir.to_string_lossy().to_string();
    push_unique(&mut context.additional_working_dirs, &dir);
    append_unique_csv_config_value(
        &mut context.config,
        "permissions.session.additionalWorkingDirs",
        &dir,
    );
}

fn working_roots(context: &CliContext) -> Vec<PathBuf> {
    let mut roots = vec![context.workspace_root.clone()];
    roots.extend(context.additional_working_dirs.iter().map(PathBuf::from));
    roots.extend(context.additional_read_dirs.iter().map(PathBuf::from));
    roots
}

fn append_unique_csv_config_value(
    config: &mut std::collections::BTreeMap<String, String>,
    key: &str,
    value: &str,
) {
    let mut values = config
        .get(key)
        .map(|existing| {
            existing
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if !values.iter().any(|item| item == value) {
        values.push(value.to_string());
    }
    config.insert(key.to_string(), values.join(","));
}

fn push_unique(values: &mut Vec<String>, value: &str) {
    if !values.iter().any(|item| item == value) {
        values.push(value.to_string());
    }
}

fn path_in_working_path(path: &Path, working_dir: &Path) -> bool {
    path == working_dir || path.starts_with(working_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_dir_rejects_nonexistent() {
        let mut context = CliContext::snapshot();
        assert!(render_add_dir(&mut context, "/nonexistent/path").is_err());
    }

    #[test]
    fn add_dir_rejects_file() {
        let mut context = CliContext::snapshot();
        // 使用一个已知存在的文件路径
        let temp_file = std::env::temp_dir().join("poem-test-file");
        std::fs::write(&temp_file, "test").unwrap();
        assert!(render_add_dir(&mut context, temp_file.to_str().unwrap()).is_err());
        std::fs::remove_file(temp_file).ok();
    }

    #[test]
    fn add_dir_existing_directory_updates_session_state_like_ts_session_add() {
        let mut context = CliContext::snapshot();
        let temp_dir = std::env::temp_dir().join("poem-test-add-dir");
        std::fs::create_dir_all(&temp_dir).unwrap();
        let output = render_add_dir(&mut context, temp_dir.to_str().unwrap()).unwrap();
        assert!(output.contains("add-dir: added"));
        assert!(output.contains("scope=session"));
        let canonical = temp_dir
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .to_string();
        assert!(context.additional_working_dirs.contains(&canonical));
        assert_eq!(
            context
                .config
                .get("permissions.session.additionalWorkingDirs")
                .map(String::as_str),
            Some(canonical.as_str())
        );
        std::fs::remove_dir_all(temp_dir).ok();
    }

    #[test]
    fn add_dir_relative_path_resolves_from_workspace_root() {
        let _process_env = crate::test_env::lock();
        let mut context = CliContext::snapshot();
        let base = std::env::temp_dir().join("poem-test-add-dir-relative");
        let root = base.join("workspace");
        let target = base.join("target");
        let process_dir = base.join("process").join("cwd");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&process_dir).unwrap();
        context.workspace_root = root;

        let _cwd = crate::TestCurrentDirGuard::enter(&process_dir);
        let output = render_add_dir(&mut context, "..\\target").unwrap();

        let canonical = target.canonicalize().unwrap().to_string_lossy().to_string();
        assert!(output.contains("add-dir: added"));
        assert!(context.additional_working_dirs.contains(&canonical));
        std::fs::remove_dir_all(base).ok();
    }

    #[test]
    fn add_dir_rejects_directory_inside_workspace_like_ts_all_working_directories() {
        let mut context = CliContext::snapshot();
        let root = std::env::temp_dir().join("poem-test-add-dir-workspace");
        let child = root.join("child");
        std::fs::create_dir_all(&child).unwrap();
        context.workspace_root = root.canonicalize().unwrap();
        let error = render_add_dir(&mut context, child.to_str().unwrap()).unwrap_err();
        let output = error.to_string();
        assert!(output.contains("already accessible within the existing working directory"));
        assert!(context.additional_working_dirs.is_empty());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn add_dir_empty_path_requires_explicit_non_interactive_argument() {
        let mut context = CliContext::snapshot();
        let error = render_add_dir(&mut context, "   ").unwrap_err();
        assert!(error.to_string().contains("requires a directory path"));
    }
}
