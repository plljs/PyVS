//! 技能引用文件提取。
//!
//! 将外部技能的引用文件安全提取到磁盘。

use poem_i18n::t_with_params;
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// 提取结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtractResult {
    /// 提取成功，返回写入的目录路径。
    Success(PathBuf),
    /// 提取失败，技能仍可工作但没有 base-directory 前缀。
    Failed { reason: String },
}

/// 将技能引用文件提取到磁盘。
///
/// `skill_name` 是技能名称，用于构造提取目录；
/// `files` 是相对路径到内容的映射；
/// `extract_root` 是提取根目录。
///
/// 提取规则：
/// - 按父目录分组，每个子树只 mkdir 一次
/// - 使用安全写入（O_EXCL）防止符号链接攻击
/// - 写入失败时返回 `Failed`，技能仍可工作
pub fn extract_skill_files(
    skill_name: &str,
    files: &HashMap<String, String>,
    extract_root: &Path,
) -> ExtractResult {
    if files.is_empty() {
        return ExtractResult::Success(extract_root.join(skill_name));
    }

    let dir = extract_root.join(skill_name);

    // 按父目录分组
    let mut by_parent: HashMap<PathBuf, Vec<(PathBuf, String)>> = HashMap::new();
    for (rel_path, content) in files {
        match resolve_skill_file_path(&dir, rel_path) {
            Ok(target) => {
                let parent = target.parent().unwrap_or(Path::new(".")).to_path_buf();
                by_parent
                    .entry(parent)
                    .or_default()
                    .push((target, content.clone()));
            }
            Err(reason) => {
                return ExtractResult::Failed { reason };
            }
        }
    }

    // 创建目录并写入文件
    for (parent, entries) in &by_parent {
        if let Err(error) = fs::create_dir_all(parent) {
            return ExtractResult::Failed {
                reason: t_with_params(
                    "skills.createDirFailed",
                    &[
                        ("path", &parent.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            };
        }

        for (target, content) in entries {
            if let Err(error) = safe_write_file(target, content) {
                return ExtractResult::Failed {
                    reason: t_with_params(
                        "skills.writeFileFailed",
                        &[
                            ("path", &target.display().to_string()),
                            ("error", &error.to_string()),
                        ],
                    ),
                };
            }
        }
    }

    ExtractResult::Success(dir)
}

/// 安全写入文件。
///
/// 使用 O_EXCL（独占创建）模式写入文件，防止符号链接攻击。
/// 如果文件已存在，跳过写入（幂等）。
/// 文件权限设置为 0o600（仅所有者可读写）。
fn safe_write_file(path: &Path, content: &str) -> std::io::Result<()> {
    // 先检查文件是否已存在（幂等：已提取的文件不重复写入）
    if path.exists() {
        return Ok(());
    }

    // 确保父目录存在
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    // 使用独占创建模式
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true) // O_EXCL: 独占创建
        .open(path)?;

    file.write_all(content.as_bytes())?;

    // 在 Unix 上设置权限为 0o600
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o600);
        file.set_permissions(perms)?;
    }

    Ok(())
}

/// 标准化并验证技能相对路径，防止路径遍历攻击。
///
/// 对齐 TS `resolveSkillFilePath()`：
/// - 拒绝绝对路径
/// - 拒绝包含 `..` 的路径
/// - 标准化路径分隔符
pub fn resolve_skill_file_path(base_dir: &Path, rel_path: &str) -> Result<PathBuf, String> {
    let normalized = rel_path.replace('\\', "/");

    // 检查绝对路径
    if normalized.starts_with('/') || (normalized.len() > 1 && normalized.as_bytes()[1] == b':') {
        return Err(t_with_params(
            "skills.absolutePathNotAllowed",
            &[("path", rel_path)],
        ));
    }

    // 检查路径遍历
    for component in normalized.split('/') {
        if component == ".." {
            return Err(t_with_params(
                "skills.parentDirTraversalNotAllowed",
                &[("path", rel_path)],
            ));
        }
    }

    Ok(base_dir.join(&normalized))
}

/// 为技能内容添加 base directory 前缀。
///
/// 对齐 TS `prependBaseDir()`：如果技能有引用文件被提取到磁盘，
/// 在注入内容前添加 "Base directory for this skill: <dir>" 行。
pub fn prepend_base_dir(content: &str, base_dir: &Path) -> String {
    let prefix = format!("Base directory for this skill: {}\n\n", base_dir.display());
    format!("{}{}", prefix, content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn resolve_skill_file_path_normal() {
        let base = Path::new("/tmp/skills/demo");
        let result = resolve_skill_file_path(base, "scripts/run.sh");
        assert_eq!(
            result.unwrap(),
            PathBuf::from("/tmp/skills/demo/scripts/run.sh")
        );
    }

    #[test]
    fn resolve_skill_file_path_rejects_absolute() {
        let base = Path::new("/tmp/skills/demo");
        let result = resolve_skill_file_path(base, "/etc/passwd");
        assert!(result.is_err());
    }

    #[test]
    fn resolve_skill_file_path_rejects_traversal() {
        let base = Path::new("/tmp/skills/demo");
        let result = resolve_skill_file_path(base, "../../../etc/passwd");
        assert!(result.is_err());
    }

    #[test]
    fn resolve_skill_file_path_rejects_traversal_in_middle() {
        let base = Path::new("/tmp/skills/demo");
        let result = resolve_skill_file_path(base, "foo/../../etc/passwd");
        assert!(result.is_err());
    }

    #[test]
    fn resolve_skill_file_path_normalizes_backslashes() {
        let base = Path::new("/tmp/skills/demo");
        let result = resolve_skill_file_path(base, "scripts\\run.sh");
        assert!(result.is_ok());
    }

    #[test]
    fn extract_skill_files_creates_directory_and_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut files = HashMap::new();
        files.insert(
            "helper.sh".to_string(),
            "#!/bin/bash\necho hello".to_string(),
        );
        files.insert("README.md".to_string(), "# Helper".to_string());

        let result = extract_skill_files("my-skill", &files, root);
        match result {
            ExtractResult::Success(dir) => {
                assert!(dir.join("helper.sh").exists());
                assert!(dir.join("README.md").exists());
                let content = fs::read_to_string(dir.join("helper.sh")).unwrap();
                assert_eq!(content, "#!/bin/bash\necho hello");
            }
            ExtractResult::Failed { reason } => {
                panic!("提取失败: {}", reason);
            }
        }
    }

    #[test]
    fn extract_skill_files_creates_subdirectories() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut files = HashMap::new();
        files.insert("scripts/run.sh".to_string(), "echo run".to_string());

        let result = extract_skill_files("my-skill", &files, root);
        match result {
            ExtractResult::Success(dir) => {
                assert!(dir.join("scripts/run.sh").exists());
            }
            ExtractResult::Failed { reason } => {
                panic!("提取失败: {}", reason);
            }
        }
    }

    #[test]
    fn extract_skill_files_empty_files_returns_success() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let files = HashMap::new();

        let result = extract_skill_files("my-skill", &files, root);
        assert!(matches!(result, ExtractResult::Success(_)));
    }

    #[test]
    fn extract_skill_files_idempotent() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut files = HashMap::new();
        files.insert("test.txt".to_string(), "first".to_string());

        // 第一次提取
        let result1 = extract_skill_files("my-skill", &files, root);
        assert!(matches!(result1, ExtractResult::Success(_)));

        // 第二次提取（文件已存在，应该跳过）
        files.insert("test.txt".to_string(), "second".to_string());
        let result2 = extract_skill_files("my-skill", &files, root);
        assert!(matches!(result2, ExtractResult::Success(_)));

        // 内容应该是第一次的（幂等）
        let dir = root.join("my-skill");
        let content = fs::read_to_string(dir.join("test.txt")).unwrap();
        assert_eq!(content, "first");
    }

    #[test]
    fn prepend_base_dir_adds_prefix() {
        let content = "Some skill content";
        let base = Path::new("/home/user/.poem/skills/demo");
        let result = prepend_base_dir(content, base);
        assert!(result.starts_with("Base directory for this skill:"));
        assert!(result.contains("Some skill content"));
    }
}
