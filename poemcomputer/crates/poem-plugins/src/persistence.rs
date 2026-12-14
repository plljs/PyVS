//! Short cross-process transactions for host-owned plugin metadata.
use std::{
    fs::{File, OpenOptions},
    path::Path,
    time::{Duration, Instant},
};

/// Hold the returned handle for the whole read/modify/write transaction.
/// The OS releases the lock on process exit; the lock file must not be removed.
pub fn exclusive_lock(path: &Path) -> Result<File, String> {
    let parent = path.parent().ok_or("Invalid plugin metadata lock path")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    for candidate in [parent, path] {
        if std::fs::symlink_metadata(candidate).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err("Plugin metadata locks cannot use symlinks".into());
        }
    }
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
        .map_err(|e| e.to_string())?;
    let started = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock)
                if started.elapsed() < Duration::from_secs(3) =>
            {
                std::thread::sleep(Duration::from_millis(5))
            }
            Err(error) => {
                return Err(format!(
                    "Plugin metadata transaction is unavailable: {error}"
                ));
            }
        }
    }
}

/// A tiny durable revocation token, independent of the potentially large grant file.
fn token_path(store: &Path, key: &str) -> Result<std::path::PathBuf, String> {
    use sha2::{Digest, Sha256};
    Ok(store
        .parent()
        .ok_or("Invalid grant store path")?
        .join("plugin-host-revocations")
        .join(format!("{:x}.epoch", Sha256::digest(key.as_bytes()))))
}
pub fn revocation_token(store: &Path, key: &str) -> Result<String, String> {
    let path = token_path(store, key)?;
    if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err("Revocation token cannot be a symlink".into());
    }
    use std::io::Read;
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(error) => return Err(error.to_string()),
    };
    let mut bytes = String::new();
    file.take(65)
        .read_to_string(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() != 64 || !bytes.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid permission revocation token".into());
    }
    Ok(bytes)
}
/// Call under the grant transaction lock, before publishing a revoking store change.
/// A failed store commit may conservatively invalidate in-flight calls.
pub fn revoke(store: &Path, key: &str) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    use std::io::Write;
    let path = token_path(store, key)?;
    let parent = path.parent().unwrap();
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    if std::fs::symlink_metadata(parent)
        .map_err(|e| e.to_string())?
        .file_type()
        .is_symlink()
    {
        return Err("Revocation directory cannot be a symlink".into());
    }
    // NamedTempFile provides a fresh random name without relying on clock precision.
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    let previous = revocation_token(store, key)?;
    let token = format!(
        "{:x}",
        Sha256::digest(
            [
                file.path().as_os_str().as_encoded_bytes(),
                previous.as_bytes()
            ]
            .concat()
        )
    );
    file.write_all(token.as_bytes())
        .map_err(|e| e.to_string())?;
    file.as_file().sync_all().map_err(|e| e.to_string())?;
    file.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn child(root: &Path, mode: &str) -> std::process::Child {
        std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "persistence::tests::process_fixture",
                "--nocapture",
            ])
            .env("POEM_PERSISTENCE_FIXTURE_ROOT", root)
            .env("POEM_PERSISTENCE_FIXTURE_MODE", mode)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    }
    #[test]
    fn process_fixture() {
        let Some(root) = std::env::var_os("POEM_PERSISTENCE_FIXTURE_ROOT") else {
            return;
        };
        let root = std::path::PathBuf::from(root);
        match std::env::var("POEM_PERSISTENCE_FIXTURE_MODE")
            .unwrap()
            .as_str()
        {
            "increment" => {
                for _ in 0..10 {
                    let _lock = exclusive_lock(&root.join("counter.lock")).unwrap();
                    let path = root.join("counter");
                    let value = std::fs::read_to_string(&path)
                        .unwrap_or_else(|_| "0".into())
                        .parse::<u32>()
                        .unwrap();
                    std::thread::sleep(Duration::from_millis(2));
                    std::fs::write(path, (value + 1).to_string()).unwrap();
                }
            }
            "hold" => {
                let _lock = exclusive_lock(&root.join("counter.lock")).unwrap();
                std::fs::write(root.join("ready"), "ready").unwrap();
                std::thread::sleep(Duration::from_secs(20));
            }
            "observe" => {
                let store = root.join("grants.json");
                let before = revocation_token(&store, "owner").unwrap();
                std::fs::write(root.join("ready"), "ready").unwrap();
                let start = Instant::now();
                while revocation_token(&store, "owner").unwrap() == before {
                    assert!(start.elapsed() < Duration::from_secs(5));
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            _ => panic!("unknown fixture mode"),
        }
    }
    fn ready(root: &Path) {
        let start = Instant::now();
        while !root.join("ready").exists() {
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "child process did not initialize"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    #[test]
    fn independent_processes_serialize_read_modify_write() {
        let root = tempfile::tempdir().unwrap();
        let workers: Vec<_> = (0..4).map(|_| child(root.path(), "increment")).collect();
        for worker in workers {
            let output = worker.wait_with_output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        assert_eq!(
            std::fs::read_to_string(root.path().join("counter")).unwrap(),
            "40"
        );
    }
    #[test]
    fn killed_process_releases_lock_and_other_process_observes_revocation() {
        let root = tempfile::tempdir().unwrap();
        let mut worker = child(root.path(), "hold");
        ready(root.path());
        worker.kill().unwrap();
        worker.wait().unwrap();
        drop(exclusive_lock(&root.path().join("counter.lock")).unwrap());
        std::fs::remove_file(root.path().join("ready")).unwrap();
        let observer = child(root.path(), "observe");
        ready(root.path());
        revoke(&root.path().join("grants.json"), "owner").unwrap();
        assert!(observer.wait_with_output().unwrap().status.success());
        let first = revocation_token(&root.path().join("grants.json"), "owner").unwrap();
        revoke(&root.path().join("grants.json"), "owner").unwrap();
        assert_ne!(
            first,
            revocation_token(&root.path().join("grants.json"), "owner").unwrap()
        );
    }
}
