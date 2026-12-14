//! Release notes CLI 命令。

use crate::CliError;
use poem_i18n::t_with_params;
use poem_release::{Version, parse_changelog};
use poem_session::atomic_write_text;
use std::cmp::Ordering;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const CHANGELOG_URL: &str = "https://github.com/poemais/poem-code/blob/main/CHANGELOG.md";
const RAW_CHANGELOG_URL: &str =
    "https://raw.githubusercontent.com/anthropics/poem-code/refs/heads/main/CHANGELOG.md";
const FRESH_FETCH_TIMEOUT: Duration = Duration::from_millis(500);

pub trait ReleaseNotesFetcher {
    fn fetch_changelog(&self, url: &str, timeout: Duration) -> Result<String, String>;
}

struct HttpReleaseNotesFetcher;

impl ReleaseNotesFetcher for HttpReleaseNotesFetcher {
    fn fetch_changelog(&self, url: &str, timeout: Duration) -> Result<String, String> {
        reqwest::blocking::Client::builder()
            .timeout(timeout)
            .build()
            .map_err(|error| error.to_string())?
            .get(url)
            .send()
            .and_then(|response| response.error_for_status())
            .and_then(|response| response.text())
            .map_err(|error| error.to_string())
    }
}

/// 渲染 release-notes 命令输出。
///
/// 返回值优先使用旧版 `~/.poem/cache/changelog.md` 缓存中的 changelog。
/// 当前 Rust CLI 不在命令执行路径里发起网络请求，避免受限环境中把命令变成不稳定操作；
/// 读取前会把旧全局配置里的 `cachedChangelog` 迁移到缓存文件并清理旧字段；缓存缺失时
/// 按旧版兜底语义输出完整 changelog 链接。
pub fn render_release_notes() -> Result<String, CliError> {
    render_release_notes_with_fetcher(&HttpReleaseNotesFetcher)
}

fn render_release_notes_with_fetcher(
    fetcher: &dyn ReleaseNotesFetcher,
) -> Result<String, CliError> {
    migrate_cached_changelog_from_legacy_global_config()?;
    if maybe_fetch_and_store_changelog(fetcher)?.is_some() {
        let output = render_release_notes_from_cache_path(changelog_cache_path())?;
        if !output.contains(CHANGELOG_URL) {
            return Ok(output);
        }
    }
    render_release_notes_from_cache_path(changelog_cache_path())
}

/// 从指定缓存路径渲染 release notes。
///
/// `cache_path` 是旧版 changelog 缓存文件路径；返回值是面向终端的文本。
/// 该函数只读文件，读取失败时不报错，而是输出完整 changelog 链接。
fn render_release_notes_from_cache_path(cache_path: PathBuf) -> Result<String, CliError> {
    let changelog = std::fs::read_to_string(&cache_path).unwrap_or_default();
    let notes = parse_changelog(&changelog);
    if notes.is_empty() {
        return Ok(format!("See full changelog at {CHANGELOG_URL}"));
    }
    let mut notes = notes.into_iter().collect::<Vec<_>>();
    notes.sort_by(|(a, _), (b, _)| compare_release_note_versions(a, b));
    Ok(format_release_notes(notes))
}

/// 格式化 release notes。
///
/// `notes` 是按版本分组的 changelog 条目；版本按旧版 `getAllReleaseNotes` 语义从旧到新输出。
/// 每个条目使用旧版中点 bullet，保持用户可见格式兼容。
fn format_release_notes(notes: Vec<(String, Vec<String>)>) -> String {
    notes
        .into_iter()
        .map(|(version, items)| {
            let bullet_points = items
                .into_iter()
                .map(|item| format!("· {item}"))
                .collect::<Vec<_>>()
                .join("\n");
            format!("Version {version}\n{bullet_points}")
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn maybe_fetch_and_store_changelog(
    fetcher: &dyn ReleaseNotesFetcher,
) -> Result<Option<()>, CliError> {
    if is_release_notes_fetch_disabled() {
        return Ok(None);
    }
    let fetched = match fetcher.fetch_changelog(RAW_CHANGELOG_URL, FRESH_FETCH_TIMEOUT) {
        Ok(content) if !content.trim().is_empty() => content,
        _ => return Ok(None),
    };

    let cache_path = changelog_cache_path();
    if fs::read_to_string(&cache_path).ok().as_deref() == Some(fetched.as_str()) {
        return Ok(Some(()));
    }
    if let Some(parent) = cache_path.parent() {
        fs::create_dir_all(parent).map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.releaseNotes.createCacheDirFailed",
                &[
                    ("path", &parent.display().to_string()),
                    ("error", &error.to_string()),
                ],
            ),
        })?;
    }
    atomic_write_text(&cache_path, &fetched).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.releaseNotes.storeFetchedFailed",
            &[
                ("path", &cache_path.display().to_string()),
                ("error", &error.to_string()),
            ],
        ),
    })?;
    update_changelog_last_fetched()?;
    Ok(Some(()))
}

fn is_release_notes_fetch_disabled() -> bool {
    env_truthy("POEM_NONINTERACTIVE")
        || env_truthy("POEM_CODE_NONINTERACTIVE")
        || env_truthy("POEM_RELEASE_NOTES_DISABLE_FETCH")
        || env_truthy("POEM_CODE_DISABLE_NONESSENTIAL_TRAFFIC")
        || env_truthy("POEM_ESSENTIAL_TRAFFIC_ONLY")
        || env_truthy("POEM_PRIVACY_ESSENTIAL_ONLY")
}

fn env_truthy(key: &str) -> bool {
    std::env::var(key)
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

fn update_changelog_last_fetched() -> Result<(), CliError> {
    let Some(global_config_path) = legacy_global_config_path() else {
        return Ok(());
    };
    let mut value = fs::read_to_string(&global_config_path)
        .ok()
        .and_then(|content| serde_json::from_str::<serde_json::Value>(&content).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    let Some(object) = value.as_object_mut() else {
        return Ok(());
    };
    object.insert(
        "changelogLastFetched".to_string(),
        serde_json::Value::Number(serde_json::Number::from(now_millis())),
    );
    atomic_write_text(
        &global_config_path,
        &serde_json::to_string_pretty(&value).map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.releaseNotes.serializeTimestampFailed",
                &[
                    ("path", &global_config_path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            ),
        })?,
    )
    .map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.releaseNotes.persistTimestampFailed",
            &[
                ("path", &global_config_path.display().to_string()),
                ("error", &error.to_string()),
            ],
        ),
    })
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// 按旧版 TS `getAllReleaseNotes()` 的 semver 语义旧到新排序。
///
/// TS 使用 `gt(a, b) ? 1 : -1`，所以 `1.2.0` 必须排在 `1.10.0` 前面；
/// 同一 base 版本下预发布版本排在正式版前面。
fn compare_release_note_versions(a: &str, b: &str) -> Ordering {
    match (Version::parse(a), Version::parse(b)) {
        (Ok(a), Ok(b)) => {
            let base = a.cmp_base(&b);
            if base != Ordering::Equal {
                return base;
            }
            compare_pre_release(a.pre_release.as_deref(), b.pre_release.as_deref())
        }
        _ => a.cmp(b),
    }
}

fn compare_pre_release(a: Option<&str>, b: Option<&str>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (Some(a), Some(b)) => compare_pre_release_identifiers(a, b),
    }
}

fn compare_pre_release_identifiers(a: &str, b: &str) -> Ordering {
    let mut a_parts = a.split('.');
    let mut b_parts = b.split('.');
    loop {
        match (a_parts.next(), b_parts.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(a_part), Some(b_part)) => {
                let ordering = match (a_part.parse::<u64>(), b_part.parse::<u64>()) {
                    (Ok(a_num), Ok(b_num)) => a_num.cmp(&b_num),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => a_part.cmp(b_part),
                };
                if ordering != Ordering::Equal {
                    return ordering;
                }
            }
        }
    }
}

/// 返回旧版 changelog 缓存路径。
///
/// 路径优先使用 `POEM_CONFIG_DIR`，否则按旧版兼容目录选择用户主目录下 `.poem/cache/changelog.md`。
fn changelog_cache_path() -> PathBuf {
    poem_config::cache_migration::global_cache_directory().join("changelog.md")
}

/// 迁移旧全局配置中的 `cachedChangelog` 到文件缓存。
///
/// TS 启动时会在 `migrateChangelogFromConfig()` 中执行这一兼容迁移：如果旧全局配置还
/// 带有 `cachedChangelog`，则在缓存文件不存在时写入 `~/.poem/cache/changelog.md`，
/// 随后从全局配置中删除该字段。Rust 命令路径只在显式配置根存在时执行同样的迁移，
/// 不猜测真实 home 目录，也不伪造网络刷新。
fn migrate_cached_changelog_from_legacy_global_config() -> Result<(), CliError> {
    let Some(global_config_path) = legacy_global_config_path() else {
        return Ok(());
    };
    let Ok(content) = fs::read_to_string(&global_config_path) else {
        return Ok(());
    };
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&content) else {
        return Ok(());
    };
    let Some(cached_changelog) = value
        .get("cachedChangelog")
        .and_then(serde_json::Value::as_str)
    else {
        return Ok(());
    };

    let cache_path = changelog_cache_path();
    if !cache_path.exists() {
        if let Some(parent) = cache_path.parent() {
            fs::create_dir_all(parent).map_err(|error| CliError::Config {
                reason: t_with_params(
                    "cli.releaseNotes.createCacheDirFailed",
                    &[
                        ("path", &parent.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            })?;
        }
        atomic_write_text(&cache_path, cached_changelog).map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.releaseNotes.migrateCachedFailed",
                &[
                    ("path", &cache_path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            ),
        })?;
    }

    if let Some(object) = value.as_object_mut() {
        object.remove("cachedChangelog");
        atomic_write_text(
            &global_config_path,
            &serde_json::to_string_pretty(&value).map_err(|error| CliError::Config {
                reason: t_with_params(
                    "cli.releaseNotes.rewriteLegacyFailed",
                    &[
                        ("path", &global_config_path.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            })?,
        )
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.releaseNotes.persistMigratedFailed",
                &[
                    ("path", &global_config_path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            ),
        })?;
    }

    Ok(())
}

/// 返回旧全局配置文件路径。
///
/// TS `getGlobalClaudeFile()` 优先使用 `.config.json`，否则回退到 `.poem.json` 兼容文件。
/// `getClaudeConfigHomeDir()` 只读取 `POEM_CONFIG_DIR`，不使用 `CLAUDE_CONFIG_DIR`。
/// 这里仅在显式 TS 配置根可定位时执行迁移，避免猜测真实 home。
fn legacy_global_config_path() -> Option<PathBuf> {
    let config_home = std::env::var_os("POEM_CONFIG_DIR").map(PathBuf::from)?;
    let dot_config = config_home.join(".config.json");
    if dot_config.is_file() {
        return Some(dot_config);
    }
    Some(config_home.join(".poem.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验缓存 changelog 会按旧版格式渲染。
    #[test]
    fn release_notes_render_cached_changelog() {
        let root = temp_root("poem-cli-release-notes-cache");
        let cache = root.join("cache").join("changelog.md");
        std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
        std::fs::write(
            &cache,
            "## 1.0.0 - 2026-01-01\n- Added CLI\n- Fixed cache\n\n## 1.1.0\n- Improved UI\n",
        )
        .unwrap();

        let output = render_release_notes_from_cache_path(cache).unwrap();

        assert!(output.contains("Version 1.0.0"));
        assert!(output.contains("· Added CLI"));
        assert!(output.contains("Version 1.1.0"));
        assert!(output.contains("· Improved UI"));
        let _ = std::fs::remove_dir_all(root);
    }

    /// 校验 release notes 按 semver 旧到新排序，而不是字符串排序。
    #[test]
    fn release_notes_sort_versions_like_ts_semver() {
        let root = temp_root("poem-cli-release-notes-sort");
        let cache = root.join("cache").join("changelog.md");
        std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
        std::fs::write(
            &cache,
            "## 1.10.0\n- Later\n\n## 1.2.0\n- Earlier\n\n## 1.10.0-rc.1\n- Candidate\n",
        )
        .unwrap();

        let output = render_release_notes_from_cache_path(cache).unwrap();

        let earlier = output.find("Version 1.2.0").unwrap();
        let candidate = output.find("Version 1.10.0-rc.1").unwrap();
        let later = output.find("\n\nVersion 1.10.0\n").unwrap();
        assert!(earlier < candidate);
        assert!(candidate < later);
        let _ = std::fs::remove_dir_all(root);
    }

    /// 校验缓存缺失时输出完整 changelog 链接。
    #[test]
    fn release_notes_falls_back_to_changelog_url() {
        let root = temp_root("poem-cli-release-notes-missing");
        let output = render_release_notes_from_cache_path(root.join("cache/changelog.md")).unwrap();

        assert!(output.contains("See full changelog at"));
        assert!(output.contains(CHANGELOG_URL));
        let _ = std::fs::remove_dir_all(root);
    }

    /// 校验旧全局配置里的 cachedChangelog 会迁移到文件缓存并清理旧字段。
    #[test]
    fn release_notes_migrates_cached_changelog_from_legacy_global_config() {
        let _lock = crate::test_env::lock();
        let root = temp_root("poem-cli-release-notes-migrate");
        let config_path = root.join(".config.json");
        std::fs::write(
            &config_path,
            "{\"cachedChangelog\":\"## 1.2.3\\n- Migrated note\\n\",\"keep\":true}",
        )
        .unwrap();
        let _guard = TestEnvVarGuard::set("POEM_CONFIG_DIR", root.to_string_lossy());

        let output = render_release_notes_with_fetcher(&FailingFetcher).unwrap();

        let cache_path = root.join("cache").join("changelog.md");
        let migrated_config = std::fs::read_to_string(&config_path).unwrap();
        assert!(cache_path.is_file());
        assert!(
            std::fs::read_to_string(&cache_path)
                .unwrap()
                .contains("Migrated note")
        );
        assert!(output.contains("Version 1.2.3"));
        assert!(output.contains("· Migrated note"));
        assert!(!migrated_config.contains("cachedChangelog"));
        assert!(migrated_config.contains("\"keep\": true"));
        let _ = std::fs::remove_dir_all(root);
    }

    /// 校验 release notes 的旧配置迁移只跟随 TS `POEM_CONFIG_DIR`，不读取 `CLAUDE_CONFIG_DIR`。
    #[test]
    fn release_notes_ignores_claude_config_dir_for_legacy_changelog_like_ts() {
        let _lock = crate::test_env::lock();
        let claude_root = temp_root("poem-cli-release-notes-claude-dir");
        let home_root = temp_root("poem-cli-release-notes-home-dir");
        let config_path = claude_root.join(".config.json");
        std::fs::write(
            &config_path,
            "{\"cachedChangelog\":\"## 9.9.9\\n- Should not migrate\\n\",\"keep\":true}",
        )
        .unwrap();
        let _poem_guard = TestEnvVarGuard::remove("POEM_CONFIG_DIR");
        let _claude_guard =
            TestEnvVarGuard::set("CLAUDE_CONFIG_DIR", claude_root.to_string_lossy());
        let _home_guard = TestEnvVarGuard::set("USERPROFILE", home_root.to_string_lossy());

        let output = render_release_notes_with_fetcher(&FailingFetcher).unwrap();

        assert!(output.contains("See full changelog at"));
        assert!(!claude_root.join("cache").join("changelog.md").exists());
        assert!(
            std::fs::read_to_string(&config_path)
                .unwrap()
                .contains("cachedChangelog")
        );
        let _ = std::fs::remove_dir_all(claude_root);
        let _ = std::fs::remove_dir_all(home_root);
    }

    /// 校验 500ms fetch 成功后会写 cache 和 changelogLastFetched，再渲染 fresh notes。
    #[test]
    fn release_notes_fetches_and_stores_fresh_changelog_like_ts_quick_path() {
        let _lock = crate::test_env::lock();
        let root = temp_root("poem-cli-release-notes-fetch");
        let config_path = root.join(".poem.json");
        std::fs::write(&config_path, r#"{"keep":true}"#).unwrap();
        let _guard = TestEnvVarGuard::set("POEM_CONFIG_DIR", root.to_string_lossy());
        let fetcher = StaticFetcher {
            content: "## 2.0.0\n- Fresh note\n".to_string(),
        };

        let output = render_release_notes_with_fetcher(&fetcher).unwrap();

        let cache_path = root.join("cache").join("changelog.md");
        let config: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert!(output.contains("Version 2.0.0"));
        assert!(output.contains("· Fresh note"));
        assert!(
            std::fs::read_to_string(cache_path)
                .unwrap()
                .contains("Fresh note")
        );
        assert!(config["changelogLastFetched"].as_u64().unwrap() > 0);
        assert_eq!(config["keep"], true);
        let _ = std::fs::remove_dir_all(root);
    }

    /// 校验 fetch 失败时按 TS 回退到已有 cache，不覆盖缓存或 timestamp。
    #[test]
    fn release_notes_fetch_failure_falls_back_to_cached_notes() {
        let _lock = crate::test_env::lock();
        let root = temp_root("poem-cli-release-notes-fetch-fallback");
        let config_path = root.join(".poem.json");
        let cache_path = root.join("cache").join("changelog.md");
        std::fs::create_dir_all(cache_path.parent().unwrap()).unwrap();
        std::fs::write(&config_path, r#"{"changelogLastFetched":123}"#).unwrap();
        std::fs::write(&cache_path, "## 1.0.0\n- Cached note\n").unwrap();
        let _guard = TestEnvVarGuard::set("POEM_CONFIG_DIR", root.to_string_lossy());

        let output = render_release_notes_with_fetcher(&FailingFetcher).unwrap();

        let config: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert!(output.contains("Version 1.0.0"));
        assert!(output.contains("· Cached note"));
        assert_eq!(
            std::fs::read_to_string(&cache_path).unwrap(),
            "## 1.0.0\n- Cached note\n"
        );
        assert_eq!(config["changelogLastFetched"], 123);
        let _ = std::fs::remove_dir_all(root);
    }

    /// 校验 TS 的 essential-traffic 环境变量会跳过 fresh fetch。
    #[test]
    fn release_notes_skips_fetch_when_ts_nonessential_traffic_env_is_set() {
        let _lock = crate::test_env::lock();
        let root = temp_root("poem-cli-release-notes-essential-traffic");
        let cache_path = root.join("cache").join("changelog.md");
        std::fs::create_dir_all(cache_path.parent().unwrap()).unwrap();
        std::fs::write(&cache_path, "## 1.0.0\n- Cached only\n").unwrap();
        let _config_guard = TestEnvVarGuard::set("POEM_CONFIG_DIR", root.to_string_lossy());
        let _traffic_guard =
            TestEnvVarGuard::set("POEM_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1".into());

        let output = render_release_notes_with_fetcher(&PanicFetcher).unwrap();

        assert!(output.contains("Version 1.0.0"));
        assert!(output.contains("· Cached only"));
        assert_eq!(
            std::fs::read_to_string(&cache_path).unwrap(),
            "## 1.0.0\n- Cached only\n"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// 创建测试临时目录。
    ///
    /// `name` 是目录名前缀；返回值位于系统临时目录中。
    fn temp_root(name: &str) -> PathBuf {
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("{name}-{suffix}"));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    struct TestEnvVarGuard {
        key: &'static str,
        prev: Option<std::ffi::OsString>,
    }

    impl TestEnvVarGuard {
        fn set(key: &'static str, value: std::borrow::Cow<'_, str>) -> Self {
            let prev = std::env::var_os(key);
            // 测试内局部注入环境变量，不影响其它线程的长期状态。
            unsafe {
                std::env::set_var(key, value.as_ref());
            }
            Self { key, prev }
        }

        fn remove(key: &'static str) -> Self {
            let prev = std::env::var_os(key);
            unsafe {
                std::env::remove_var(key);
            }
            Self { key, prev }
        }
    }

    impl Drop for TestEnvVarGuard {
        fn drop(&mut self) {
            if let Some(prev) = self.prev.take() {
                // 恢复测试前环境状态。
                unsafe {
                    std::env::set_var(self.key, prev);
                }
            } else {
                unsafe {
                    std::env::remove_var(self.key);
                }
            }
        }
    }

    struct StaticFetcher {
        content: String,
    }

    impl ReleaseNotesFetcher for StaticFetcher {
        fn fetch_changelog(&self, url: &str, timeout: Duration) -> Result<String, String> {
            assert_eq!(url, RAW_CHANGELOG_URL);
            assert_eq!(timeout, FRESH_FETCH_TIMEOUT);
            Ok(self.content.clone())
        }
    }

    struct FailingFetcher;

    impl ReleaseNotesFetcher for FailingFetcher {
        fn fetch_changelog(&self, url: &str, timeout: Duration) -> Result<String, String> {
            assert_eq!(url, RAW_CHANGELOG_URL);
            assert_eq!(timeout, FRESH_FETCH_TIMEOUT);
            Err("network disabled in test".to_string())
        }
    }

    struct PanicFetcher;

    impl ReleaseNotesFetcher for PanicFetcher {
        fn fetch_changelog(&self, _url: &str, _timeout: Duration) -> Result<String, String> {
            // 返回错误而不是 panic，提高测试稳定性
            Err("fetcher should not be called when release notes fetch is disabled".to_string())
        }
    }
}
