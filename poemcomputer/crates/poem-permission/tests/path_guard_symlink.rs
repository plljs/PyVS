use poem_permission::{PathGuard, PermissionError};
use std::path::PathBuf;

fn temporary_directory(label: &str) -> PathBuf {
    let unique = format!(
        "poem-path-guard-integration-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock must be after epoch")
            .as_nanos()
    );
    let path = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&path).expect("temporary directory must be created");
    path
}

#[test]
fn missing_target_under_real_root_is_allowed() {
    let root = temporary_directory("missing-inside");
    let guard = PathGuard::new([root.clone()]).expect("guard must be created");
    let target = root.join("new/deep/file.txt");

    let guarded = guard
        .guard_resolve(&target)
        .expect("missing target below a real root must be allowed");
    assert_eq!(guarded.normalized, target);
    // Windows: PathGuard pins parent directories without FILE_SHARE_DELETE, so the pins must be
    // released before the temporary root can be removed.
    drop(guarded);
    drop(guard);
    std::fs::remove_dir_all(root).expect("temporary directory must be removed");
}

#[cfg(unix)]
#[test]
fn symlinked_parent_cannot_escape_for_missing_target() {
    use std::os::unix::fs::symlink;

    let base = temporary_directory("unix-escape");
    let root = base.join("root");
    let outside = base.join("outside");
    std::fs::create_dir_all(&root).expect("root must be created");
    std::fs::create_dir_all(&outside).expect("outside must be created");
    symlink(&outside, root.join("link")).expect("symlink must be created");

    let guard = PathGuard::new([root.clone()]).expect("guard must be created");
    assert!(matches!(
        guard.guard_resolve(root.join("link/new/file.txt")),
        Err(PermissionError::OutsideAllowedRoots { .. })
    ));
    std::fs::remove_dir_all(base).expect("temporary directory must be removed");
}

#[cfg(windows)]
#[test]
fn windows_reparse_parent_cannot_escape_for_missing_target() {
    use std::os::windows::fs::symlink_dir;

    let base = temporary_directory("windows-escape");
    let root = base.join("root");
    let outside = base.join("outside");
    std::fs::create_dir_all(&root).expect("root must be created");
    std::fs::create_dir_all(&outside).expect("outside must be created");
    if symlink_dir(&outside, root.join("link")).is_err() {
        std::fs::remove_dir_all(base).expect("temporary directory must be removed");
        return;
    }

    let guard = PathGuard::new([root.clone()]).expect("guard must be created");
    assert!(matches!(
        guard.guard_resolve(root.join("link/new/file.txt")),
        Err(PermissionError::OutsideAllowedRoots { .. })
    ));
    std::fs::remove_dir_all(base).expect("temporary directory must be removed");
}
