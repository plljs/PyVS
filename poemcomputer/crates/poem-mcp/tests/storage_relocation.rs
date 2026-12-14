use poem_mcp::disk_cache::{DiskCache, DiskCacheConfig, FileSystemDiskCache};
use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};
#[test]
fn cache_roundtrip_legacy_name_and_retained_object_follow_migration() {
    let root = std::env::temp_dir().join(format!(
        "poem-mcp-relocation-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let workspace = root.join("workspace");
    fs::create_dir_all(&workspace).unwrap();
    unsafe {
        std::env::set_var("POEM_CONFIG_DIR", root.join("config"));
        std::env::set_var("POEM_CODE_PLUGIN_CACHE_DIR", root.join("cache"));
    }
    let cache = FileSystemDiskCache::with_init(DiskCacheConfig {
        root_dir: root.join("cache"),
        ..Default::default()
    })
    .unwrap();
    let path = cache.write_json("tools", "{\"value\":1}").unwrap().unwrap();
    assert_eq!(path.file_name().unwrap(), "tools.json");
    assert_eq!(
        cache.read_json("tools").unwrap().as_deref(),
        Some("{\"value\":1}")
    );
    fs::write(root.join("cache/old.json.json"), "legacy").unwrap();
    assert_eq!(cache.read_json("old").unwrap().as_deref(), Some("legacy"));
    assert!(cache.exists("old").unwrap());
    let first = root.join("relocated");
    poem_config::cache_migration::migrate_directory(&workspace, "custom-plugins", &first).unwrap();
    assert_eq!(
        cache.read_json("tools").unwrap().as_deref(),
        Some("{\"value\":1}")
    );
    let written = cache.write_json("after", "new value").unwrap().unwrap();
    assert!(written.starts_with(first.canonicalize().unwrap()));
    assert!(cache.delete("old").unwrap());
    assert!(!first.join("old.json.json").exists());
    let second = root.join("relocated-again");
    poem_config::cache_migration::migrate_directory(&workspace, "custom-plugins", &second).unwrap();
    let written = cache.write_json("final", "final value").unwrap().unwrap();
    assert!(written.starts_with(second.canonicalize().unwrap()));
    assert!(!first.join("final.json").exists());
    assert_eq!(cache.stats().cache_path, second.canonicalize().unwrap());
}
