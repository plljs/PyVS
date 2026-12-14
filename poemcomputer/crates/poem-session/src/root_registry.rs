//! Cross-frontend discovery. One atomic record per root avoids lost concurrent updates.
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};
pub fn register(root: &Path) -> Result<(), String> {
    // Dependency crates are not built with cfg(test) for another crate's tests.
    // Cargo's hashed test executable in deps also needs an isolated registry.
    if !is_test_process() && is_test_fixture_root(root) {
        return Ok(());
    }
    let root = if root.is_absolute() {
        root.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(root)
    };
    let directory = registry_directory();
    fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    let key = format!("{:x}", Sha256::digest(root.to_string_lossy().as_bytes()));
    let data = serde_json::to_string(&root).map_err(|e| e.to_string())?;
    crate::atomic_write::atomic_write_text(&directory.join(format!("{key}.json")), &data)
        .map_err(|e| e.to_string())
}
pub fn roots() -> Vec<PathBuf> {
    let directory = registry_directory();
    fs::read_dir(directory)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| fs::read_to_string(entry.path()).ok())
        .filter_map(|data| serde_json::from_str::<PathBuf>(&data).ok())
        .filter(|path| path.is_absolute())
        .filter(|path| is_test_process() || !is_test_fixture_root(path))
        .filter(|path| path.is_dir())
        .collect()
}

/// 当前进程是否是测试进程：本 crate 自己的单元测试（`cfg!(test)`），或把本 crate 当普通依赖
/// 编译进来的 cargo 测试可执行文件（例如 GUI/CLI 的测试）。后者 `cfg!(test)` 为假，
/// 必须靠可执行文件路径识别。
pub(crate) fn is_test_process() -> bool {
    cfg!(test) || is_cargo_test_process()
}

fn registry_directory() -> PathBuf {
    if is_test_process() {
        // Each test thread has its own discovery scope, including when this
        // crate is a normal dependency of the GUI/CLI test executable.
        thread_local! {
            static TEST_DIRECTORY: PathBuf = std::env::temp_dir()
                .join(format!("poem-test-session-registry-{}", uuid::Uuid::new_v4()));
        }
        return TEST_DIRECTORY.with(Clone::clone);
    }
    poem_config::cache_migration::global_cache_directory().join("session-roots")
}

fn is_cargo_test_process() -> bool {
    let Ok(executable) = std::env::current_exe() else {
        return false;
    };
    is_cargo_test_executable(&executable)
}

/// 路径形如 `.../deps/<名称>-<16 位十六进制>`（cargo 测试可执行文件）。发布与调试用的
/// 正式二进制位于 `target/{release,debug}/` 而不在 `deps/`，不会被误判为测试进程，
/// 因此生产环境的会话加密不会被这个判断关掉。
fn is_cargo_test_executable(executable: &Path) -> bool {
    executable
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name == "deps")
        && executable
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(|stem| stem.rsplit_once('-'))
            .is_some_and(|(_, hash)| {
                hash.len() == 16 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
}

/// Legacy test runs registered generated fixtures before test isolation existed.
/// Only recognize our specific fixture prefixes under Temp, never all Temp
/// workspaces. Explicitly opening a workspace remains supported by the GUI.
pub fn is_test_fixture_root(root: &Path) -> bool {
    fn normalize(path: &Path) -> String {
        path.to_string_lossy()
            .replace('\\', "/")
            .trim_start_matches("//?/")
            .to_ascii_lowercase()
    }
    let root = normalize(root);
    let temp = normalize(&std::env::temp_dir());
    let Some(relative) = root.strip_prefix(&format!("{}/", temp.trim_end_matches('/'))) else {
        return false;
    };
    let directory = relative.split('/').next().unwrap_or_default();
    let prefixes = [
        "poem-cli-query-",
        "poem-cli-tui-",
        "poem-cli-session-",
        "poem-cli-resume-",
        "poem-cli-cancel-history-",
        "poem-cli-submit-history-",
        "poem-cli-branch-canonical-preserve-",
        "poem-gui-core-",
        "poem-gui-assistant-draft-",
        "poem-gui-runtime-parity-workspace-",
        "poem-session-",
        "poem-agent-trace-",
        "poem-agent-recovery-success-",
        "poem-agent-mailbox-wake-",
        "poem-child-sse-",
        "poem-optional-mcp-degraded-",
        "poem-reference-",
        "poem-resume-list-",
        "poem-subagent-history-",
    ];
    if !prefixes.iter().any(|prefix| directory.starts_with(prefix)) {
        return false;
    }
    let directory = directory.strip_suffix(".json").unwrap_or(directory);
    // Fixture suffixes are a generated timestamp/PID or UUID.
    directory.rsplit_once('-').is_some_and(|(_, suffix)| {
        (suffix.len() >= 4 && suffix.bytes().all(|byte| byte.is_ascii_digit()))
            || directory
                .get(directory.len().saturating_sub(36)..)
                .is_some_and(|suffix| uuid::Uuid::parse_str(suffix).is_ok())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_generated_fixtures_without_hiding_user_temp_workspaces() {
        let temp = std::env::temp_dir();
        assert!(is_test_fixture_root(
            &temp.join("poem-cli-query-1792027022604546200/.poemai/sessions")
        ));
        assert!(is_test_fixture_root(&temp.join(
            "poem-gui-core-history-12345678-1234-4234-8234-123456789abc/.poemai/sessions"
        )));
        assert!(!is_test_fixture_root(
            &temp.join("my-project/.poemai/sessions")
        ));
        assert!(!is_test_fixture_root(
            &temp.join("poem-cli-query-my-project/.poemai/sessions")
        ));
        assert!(!is_test_fixture_root(
            &temp.join("poem-session-personal/.poemai/sessions")
        ));
    }

    #[test]
    fn test_registration_is_isolated_and_still_discoverable() {
        let workspace = tempfile::tempdir().unwrap();
        let before = roots();
        register(workspace.path()).unwrap();
        assert!(roots().contains(&workspace.path().to_path_buf()));
        assert_ne!(
            registry_directory(),
            poem_config::cache_migration::global_cache_directory().join("session-roots")
        );
        assert_eq!(roots().len(), before.len() + 1);
        // Remove only this test's own isolated registry.
        std::fs::remove_dir_all(registry_directory()).unwrap();
    }
}

/// Logical deletion applies to duplicate roots without destroying their bytes.
fn deletion_path(id: &str) -> Result<PathBuf, String> {
    validate_storage_session_id(id)?;
    Ok(registry_directory()
        .join("deleted")
        .join(format!("{id}.json")))
}
pub fn is_deleted(id: &str) -> bool {
    deletion_path(id).is_ok_and(|path| path.is_file())
}
pub fn mark_deleted(id: &str) -> Result<(), String> {
    let path = deletion_path(id)?;
    fs::create_dir_all(path.parent().unwrap()).map_err(|error| error.to_string())?;
    crate::atomic_write::atomic_write_text(
        &path,
        &serde_json::json!({"sessionId":id,"deleted":true}).to_string(),
    )
    .map_err(|error| error.to_string())
}
pub fn restore_deleted(id: &str) -> Result<(), String> {
    match fs::remove_file(deletion_path(id)?) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}
pub(crate) fn require_active(id: &poem_protocol::SessionId) -> Result<(), crate::SessionError> {
    if is_deleted(id.as_str()) {
        return Err(crate::SessionError::InvalidInput {
            reason: format!(
                "session {} is deleted; explicitly import a backup to restore it",
                id.as_str()
            ),
        });
    }
    Ok(())
}

/// Durable epoch survives deletion/import; stale executors never become current again.
fn generation_path(id: &str) -> Result<PathBuf, String> {
    validate_storage_session_id(id)?;
    let root = if is_test_process() {
        std::env::temp_dir().join(format!("poem-test-session-epochs-{}", std::process::id()))
    } else {
        poem_config::cache_migration::global_cache_directory().join("session-epochs")
    };
    Ok(root.join(format!("{id}.json")))
}
pub fn generation(id: &str) -> Result<String, String> {
    match fs::read_to_string(generation_path(id)?) {
        Ok(value) => serde_json::from_str::<String>(&value)
            .map_err(|e| format!("invalid session epoch: {e}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok("0".into()),
        Err(error) => Err(error.to_string()),
    }
}
pub fn advance_generation(id: &str) -> Result<String, String> {
    let next = uuid::Uuid::new_v4().to_string();
    crate::atomic_write::atomic_write_text(
        generation_path(id)?,
        &serde_json::to_string(&next).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    Ok(next)
}
pub fn generation_is_current(id: &str, expected: &str) -> bool {
    !is_deleted(id) && generation(id).is_ok_and(|current| current == expected)
}

/// Validate a single portable filesystem component before joining a session ID.
pub fn validate_storage_session_id(id: &str) -> Result<(), String> {
    let stem = id.split('.').next().unwrap_or("").to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && matches!(stem.as_bytes()[3], b'1'..=b'9'));
    if id.is_empty()
        || id.len() > 255
        || id == "."
        || id == ".."
        || id.ends_with(['.', ' '])
        || id.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
        || device
    {
        return Err("invalid session storage component".into());
    }
    Ok(())
}

#[cfg(test)]
mod test_process_detection {
    use super::is_cargo_test_executable;
    use std::path::Path;

    #[test]
    fn only_hashed_deps_executables_count_as_test_processes() {
        assert!(is_cargo_test_executable(Path::new(
            "/w/target/debug/deps/poem_gui_core-0123456789abcdef"
        )));
        assert!(is_cargo_test_executable(Path::new(
            r"D:\w	arget\debug\deps\poem_cli-58b750a151cb93a0.exe"
        )));
        // 正式二进制：不在 deps 目录。
        assert!(!is_cargo_test_executable(Path::new(
            "/w/target/release/poem-cli-app"
        )));
        assert!(!is_cargo_test_executable(Path::new(
            "/w/target/debug/poem-cli-app"
        )));
        assert!(!is_cargo_test_executable(Path::new(
            "/usr/local/bin/poem-gui-app"
        )));
        // 在 deps 里但没有 16 位十六进制后缀。
        assert!(!is_cargo_test_executable(Path::new(
            "/w/target/debug/deps/poem_cli"
        )));
        assert!(!is_cargo_test_executable(Path::new(
            "/w/target/debug/deps/poem_cli-xyz"
        )));
        assert!(!is_cargo_test_executable(Path::new(
            "/w/target/debug/deps/poem_cli-0123456789abcdeg"
        )));
    }
}
