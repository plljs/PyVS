use poem_sandbox::SandboxPolicy;

#[test]
fn executable_file_roots_do_not_create_metadata_children() {
    let root = tempfile::tempdir().unwrap();
    let executable = root.path().join("python.exe");
    let workspace = root.path().join("workspace");
    std::fs::write(&executable, b"fixture").unwrap();
    std::fs::create_dir(&workspace).unwrap();
    let policy = SandboxPolicy::relaxed()
        .with_writable_root(executable.to_string_lossy())
        .with_writable_root(workspace.to_string_lossy());

    let protected = policy.protected_write_paths();
    assert!(protected.iter().all(|path| !path.starts_with(&executable)));
    assert!(protected.contains(&workspace.join(".git/hooks")));
    assert!(protected.contains(&workspace.join(".poem")));
}
