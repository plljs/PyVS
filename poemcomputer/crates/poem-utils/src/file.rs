//! 文件工具函数。
//!
//! 本模块对齐 TS 文件工具，提供文件操作工具。

use std::path::{Path, PathBuf};

/// 读取文件内容。
pub fn read_to_string(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| e.to_string())
}

/// 读取文件内容为字节数组。
pub fn read_to_bytes(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| e.to_string())
}

/// 写入文件内容。
pub fn write(path: &Path, content: &str) -> Result<(), String> {
    std::fs::write(path, content).map_err(|e| e.to_string())
}

/// 写入字节数组到文件。
pub fn write_bytes(path: &Path, content: &[u8]) -> Result<(), String> {
    std::fs::write(path, content).map_err(|e| e.to_string())
}

/// 追加内容到文件。
pub fn append(path: &Path, content: &str) -> Result<(), String> {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| e.to_string())?;
    file.write_all(content.as_bytes())
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// 创建目录。
pub fn create_dir(path: &Path) -> Result<(), String> {
    std::fs::create_dir_all(path).map_err(|e| e.to_string())
}

/// 删除文件。
pub fn remove_file(path: &Path) -> Result<(), String> {
    std::fs::remove_file(path).map_err(|e| e.to_string())
}

/// 删除目录。
pub fn remove_dir(path: &Path) -> Result<(), String> {
    std::fs::remove_dir_all(path).map_err(|e| e.to_string())
}

/// 复制文件。
pub fn copy(from: &Path, to: &Path) -> Result<u64, String> {
    std::fs::copy(from, to).map_err(|e| e.to_string())
}

/// 重命名文件。
pub fn rename(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::rename(from, to).map_err(|e| e.to_string())
}

/// 获取文件大小。
pub fn size(path: &Path) -> Result<u64, String> {
    let metadata = std::fs::metadata(path).map_err(|e| e.to_string())?;
    Ok(metadata.len())
}

/// 获取文件修改时间。
pub fn modified(path: &Path) -> Result<std::time::SystemTime, String> {
    let metadata = std::fs::metadata(path).map_err(|e| e.to_string())?;
    metadata.modified().map_err(|e| e.to_string())
}

/// 判断文件是否存在。
pub fn exists(path: &Path) -> bool {
    path.exists()
}

/// 判断路径是否为文件。
pub fn is_file(path: &Path) -> bool {
    path.is_file()
}

/// 判断路径是否为目录。
pub fn is_dir(path: &Path) -> bool {
    path.is_dir()
}

/// 列出目录内容。
pub fn read_dir(path: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(path).map_err(|e| e.to_string())?;
    let mut result = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        result.push(entry.path());
    }
    Ok(result)
}

/// 递归列出目录内容。
pub fn read_dir_recursive(path: &Path) -> Result<Vec<PathBuf>, String> {
    let mut result = Vec::new();
    read_dir_recursive_impl(path, &mut result)?;
    Ok(result)
}

fn read_dir_recursive_impl(path: &Path, result: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = std::fs::read_dir(path).map_err(|e| e.to_string())?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        result.push(path.clone());
        if path.is_dir() {
            read_dir_recursive_impl(&path, result)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_file_operations() {
        let temp_dir = std::env::temp_dir().join("poem_utils_file_test");
        let _ = create_dir(&temp_dir);
        let file = temp_dir.join("test.txt");

        write(&file, "hello").unwrap();
        assert_eq!(read_to_string(&file).unwrap(), "hello");

        append(&file, " world").unwrap();
        assert_eq!(read_to_string(&file).unwrap(), "hello world");

        assert!(exists(&file));
        assert!(is_file(&file));

        let _ = remove_file(&file);
        let _ = remove_dir(&temp_dir);
    }
}
