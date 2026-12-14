use crate::{MemoryEntry, MemoryError};
use poem_i18n::t;
use poem_permission::PathGuard;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// 记忆扫描器。
///
/// 扫描器在受保护目录中查找 POEMAI.md 记忆文件。
#[derive(Debug, Clone)]
pub struct MemoryScanner {
    /// 路径守卫。
    guard: PathGuard,
}

impl MemoryScanner {
    /// 创建扫描器。
    ///
    /// `guard` 是路径守卫。
    pub fn new(guard: PathGuard) -> Self {
        Self { guard }
    }

    /// 扫描记忆文件。
    ///
    /// `root` 是扫描根目录；`cancelled` 和 `timeout` 控制取消超时。
    pub fn scan(
        &self,
        root: impl Into<PathBuf>,
        cancelled: bool,
        timeout: Duration,
    ) -> Result<Vec<MemoryEntry>, MemoryError> {
        if cancelled {
            return Err(MemoryError::Cancelled);
        }
        let started_at = Instant::now();
        let root = self.guard.guard(root.into())?.normalized;
        let mut entries = Vec::new();
        visit(&root, &mut |path| {
            if started_at.elapsed() > timeout {
                return;
            }
            if is_memory_file_path(path)
                && let Ok(content) = fs::read_to_string(path)
                && let Ok(entry) = MemoryEntry::new(path, content)
            {
                entries.push(entry);
            }
        })
        .map_err(|source| MemoryError::Io {
            context: t("memory.scanDirFailed"),
            source,
        })?;
        if started_at.elapsed() > timeout {
            return Err(MemoryError::TimedOut);
        }
        Ok(entries)
    }
}

/// 递归访问路径。
fn visit(root: &Path, visitor: &mut dyn FnMut(&Path)) -> std::io::Result<()> {
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        if path.is_dir() {
            visit(&path, visitor)?;
        } else if path.is_file() {
            visitor(&path);
        }
    }
    Ok(())
}

/// 判断路径是否是 TS `utils/poemmd.ts` 中的记忆文件。
///
/// 对齐 TS `isMemoryFilePath`：`POEMAI.md` / `POEMAI.local.md` 可出现在任意目录；
/// `.poem/rules/` 下的 Markdown 文件也属于项目规则记忆。
pub fn is_memory_file_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };

    if name == "POEMAI.md" || name == "POEMAI.local.md" {
        return true;
    }

    if !name.ends_with(".md") {
        return false;
    }

    let mut saw_rules = false;
    for component in path.components().rev() {
        let Some(part) = component.as_os_str().to_str() else {
            return false;
        };
        if !saw_rules {
            if part == "rules" {
                saw_rules = true;
            }
            continue;
        }
        return part == ".poem";
    }

    false
}

#[cfg(test)]
mod tests {
    use super::{MemoryScanner, is_memory_file_path};
    use poem_permission::PathGuard;
    use std::fs;
    use std::path::Path;
    use std::time::Duration;
    use tempfile::tempdir;

    #[test]
    fn recognizes_ts_poemmd_memory_file_paths() {
        assert!(is_memory_file_path(Path::new("POEMAI.md")));
        assert!(is_memory_file_path(Path::new("nested/POEMAI.local.md")));
        assert!(is_memory_file_path(Path::new(".poem/rules/style.md")));
        assert!(is_memory_file_path(Path::new(
            "nested/.poem/rules/style.md"
        )));

        assert!(!is_memory_file_path(Path::new("rules.md")));
        assert!(!is_memory_file_path(Path::new(".poem/rules/style.txt")));
        assert!(!is_memory_file_path(Path::new(".poem/not-rules/style.md")));
    }

    #[test]
    fn scans_poemmd_local_and_rules_files() {
        let temp = tempdir().unwrap();
        let root = temp.path();
        fs::write(root.join("POEMAI.md"), "project memory").unwrap();
        fs::write(root.join("POEMAI.local.md"), "local memory").unwrap();

        let rules = root.join(".poem").join("rules");
        fs::create_dir_all(&rules).unwrap();
        fs::write(rules.join("style.md"), "rule memory").unwrap();
        fs::write(rules.join("ignored.txt"), "not memory").unwrap();
        fs::write(root.join("rules.md"), "also not memory").unwrap();

        let scanner = MemoryScanner::new(PathGuard::new([root.to_path_buf()]).unwrap());
        let entries = scanner.scan(root, false, Duration::from_secs(1)).unwrap();
        let mut contents = entries
            .iter()
            .map(|entry| entry.content.as_str())
            .collect::<Vec<_>>();
        contents.sort_unstable();

        assert_eq!(
            contents,
            vec!["local memory", "project memory", "rule memory"]
        );
    }

    #[test]
    fn cancelled_scan_fails_before_touching_filesystem() {
        let temp = tempdir().unwrap();
        let scanner = MemoryScanner::new(PathGuard::new([temp.path().to_path_buf()]).unwrap());
        let result = scanner.scan(temp.path(), true, Duration::from_secs(1));
        assert!(matches!(result, Err(crate::MemoryError::Cancelled)));
    }
}
