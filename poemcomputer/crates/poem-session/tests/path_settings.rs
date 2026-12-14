use std::{fs, path::PathBuf};
#[test]
fn gui_path_settings_resolve_for_shared_runtime_categories() {
    let root = std::env::temp_dir().join(format!("poem-path-settings-{}", uuid::Uuid::new_v4()));
    let config = root.join("config");
    let workspace = root.join("workspace");
    let temporary = root.join("custom-temp");
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(&workspace).unwrap();
    fs::create_dir_all(&temporary).unwrap();
    unsafe {
        std::env::set_var("POEM_CONFIG_DIR", &config);
        std::env::set_var("USERPROFILE", root.join("home"));
        std::env::set_var("HOME", root.join("home"));
        std::env::set_var("APPDATA", root.join("appdata"));
    }
    fs::write(
        poem_config::user_settings_file_path(),
        serde_json::json!({"runtimePreferences":{"temporaryDirectory":temporary}}).to_string(),
    )
    .unwrap();
    assert_eq!(
        poem_config::cache_migration::temporary_directory(),
        temporary
    );
    for category in [
        "workspace-cache",
        "workspace-plugins",
        "global-cache",
        "global-logs",
        "mcp-cache",
        "global-credentials",
        "gui-state",
        "api-profiles",
        "global-settings",
    ] {
        let destination = root.join(format!("custom-{category}"));
        poem_config::cache_migration::migrate_directory(&workspace, category, &destination)
            .unwrap();
        let resolved =
            poem_config::cache_migration::resolve_directory(&workspace, category).unwrap();
        assert_eq!(
            resolved.canonicalize().unwrap(),
            destination.canonicalize().unwrap()
        );
    }
    assert_eq!(
        poem_config::user_settings_file_path()
            .parent()
            .unwrap()
            .canonicalize()
            .unwrap(),
        root.join("custom-global-settings").canonicalize().unwrap()
    );
    assert_eq!(
        poem_config::cache_migration::temporary_directory(),
        temporary
    );
    let cache = poem_config::cache_migration::workspace_cache_directory(&workspace);
    assert_eq!(
        cache.canonicalize().unwrap(),
        root.join("custom-workspace-cache").canonicalize().unwrap()
    );
    let plugins = poem_config::cache_migration::workspace_plugins_directory(&workspace);
    assert_eq!(
        plugins.canonicalize().unwrap(),
        root.join("custom-workspace-plugins")
            .canonicalize()
            .unwrap()
    );
    let _ = PathBuf::from(root);
}
