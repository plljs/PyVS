//! 配置加载器。
//!
//! 实现配置文件发现、读取、认证凭据加载和多层合并。
//! 按默认值 → 配置文件/认证凭据/flag settings → 环境变量 → CLI 参数 → managed 策略合并。

use crate::schema::{
    ApiConfig, AutoModePromptConfig, ConfigError, ConfigOverrides, EnvConfig, PermissionsConfig,
    ProjectConfig, ResolvedConfig, ResolvedSettingSourceKind, ResolvedSettingsSource,
    SettingSource,
};
use poem_i18n::t_with_params;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::thread;

/// 加载运行配置。
///
/// `cwd` 是当前工作目录；`explicit_config` 是可选显式配置路径；
/// `env_config` 是环境变量覆盖；`overrides` 是 CLI 覆盖。
/// 返回值按默认值、配置文件/认证凭据/flag settings、环境变量、CLI 参数、managed 策略合并。
///
/// # 性能优化
/// - 并行加载不相关的配置源（managed settings、project config、user settings）
/// - 使用缓存避免重复加载相同 cwd 的配置
pub fn load_runtime_config(
    cwd: &Path,
    explicit_config: Option<&Path>,
    env_config: EnvConfig,
    overrides: ConfigOverrides,
) -> Result<ResolvedConfig, ConfigError> {
    // 权限设置可以被 GUI、TUI、CLI 或其他进程随时编辑，所以不能用 TTL 缓存（外部
    // 编辑会在 TTL 内不可见）。这里的缓存以"全部输入文件的签名"为准：每次调用
    // 先 stat 所有可能参与解析的文件，任何一个文件的存在性/mtime/大小变化，或入参、
    // 相关环境变量变化，都会重新读取磁盘。签名在加载之前采集，加载期间发生的修改
    // 只会让下一次调用未命中，不会读到旧值。
    let stamp = runtime_input_stamp(cwd, explicit_config, &overrides);
    if let Some(hit) = runtime_cache_lookup(cwd, explicit_config, &env_config, &overrides, &stamp) {
        return Ok(hit);
    }
    let started = std::time::Instant::now();
    let result =
        load_runtime_config_uncached(cwd, explicit_config, env_config.clone(), overrides.clone());
    eprintln!(
        "[{}] [poem-config] runtime config reloaded from disk cwd={} files={} cacheable={} ok={} elapsed={}ms",
        chrono::Local::now().format("%H:%M:%S%.3f"),
        cwd.display(),
        stamp
            .files
            .iter()
            .filter(|(_, meta)| meta.is_some())
            .count(),
        stamp.cacheable,
        result.is_ok(),
        started.elapsed().as_millis()
    );
    if let Ok(config) = &result
        && stamp.cacheable
    {
        runtime_cache_store(
            cwd,
            explicit_config,
            env_config,
            overrides,
            stamp,
            config.clone(),
        );
    }
    result
}

/// 一个输入文件的签名：路径 + （mtime, 长度）；`None` 表示文件不存在。
type FileStamp = (PathBuf, Option<(std::time::SystemTime, u64)>);

struct InputStamp {
    files: Vec<FileStamp>,
    process_env: Vec<Option<std::ffi::OsString>>,
    /// 存在刚刚修改过的文件时为 false：mtime 精度不足以区分同一时刻内的两次写入
    /// （同 git 的 racy-clean 问题），这种状态不缓存。
    cacheable: bool,
}

/// 影响文件发现或信任判断、但不经过 `EnvConfig` 的进程环境变量。
const RUNTIME_ENV_KEYS: &[&str] = &[
    "POEM_CONFIG_DIR",
    "CLAUDE_CONFIG_DIR",
    "USERPROFILE",
    "HOME",
    "USER_TYPE",
    "POEM_CODE_MANAGED_SETTINGS_PATH",
    "POEM_CODE_USE_COWORK_PLUGINS",
    "POEM_TREAT_INSTALL_DIR_AS_WORKSPACE",
    "POEM_CODE_CUSTOM_OAUTH_URL",
    "USE_LOCAL_OAUTH",
    "USE_STAGING_OAUTH",
];

/// 距今不足该时长的 mtime 视为"可能与后续写入无法区分"。
const RACY_WINDOW: std::time::Duration = std::time::Duration::from_secs(2);

fn runtime_input_stamp(
    cwd: &Path,
    explicit_config: Option<&Path>,
    overrides: &ConfigOverrides,
) -> InputStamp {
    let now = std::time::SystemTime::now();
    let mut files: Vec<FileStamp> = Vec::new();
    let mut cacheable = true;
    let mut add = |path: PathBuf| {
        let meta = fs::metadata(&path)
            .ok()
            .map(|meta| (meta.modified().unwrap_or(std::time::UNIX_EPOCH), meta.len()));
        if let Some((modified, _)) = meta
            && modified + RACY_WINDOW > now
        {
            cacheable = false;
        }
        files.push((path, meta));
    };

    // 用户级、全局信任文件（含旧版 .config.json 候选）、存储位置重定向。
    add(user_settings_file_path());
    add(crate::workspace_trust::global_config_path());
    add(default_config_home_dir().join(".config.json"));
    add(default_config_home_dir().join("storage-location.json"));

    // managed 策略：基础文件、drop-in 目录本身（增删文件会改变目录 mtime）及其中每个文件。
    let managed_root = managed_file_path();
    add(managed_root.join("managed-settings.json"));
    let drop_in = managed_root.join("managed-settings.d");
    add(drop_in.clone());
    if let Ok(entries) = fs::read_dir(&drop_in) {
        let mut paths: Vec<PathBuf> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            add(path);
        }
    }

    // 工作区：沿 cwd 的每一级祖先，登记所有可能被发现逻辑读取的候选文件。
    for dir in cwd.ancestors() {
        add(dir.join(".poemrc.json"));
        add(dir.join(".poem").join("settings.json"));
        add(dir.join(".poem").join("settings.local.json"));
        add(dir.join(".poem").join("security.config.toml"));
        add(dir.join("security.config.toml"));
        add(dir.join(".mcp.json"));
    }
    add(cwd.join(".poemai").join("auth.tsv"));

    if let Some(path) = explicit_config {
        add(path.to_path_buf());
    }
    if let Some(path) = overrides.flag_settings_path.as_ref() {
        add(path.clone());
    }

    InputStamp {
        files,
        process_env: RUNTIME_ENV_KEYS.iter().map(std::env::var_os).collect(),
        cacheable,
    }
}

struct RuntimeCacheEntry {
    cwd: PathBuf,
    explicit_config: Option<PathBuf>,
    env_config: EnvConfig,
    overrides: ConfigOverrides,
    files: Vec<FileStamp>,
    process_env: Vec<Option<std::ffi::OsString>>,
    config: ResolvedConfig,
}

const RUNTIME_CACHE_CAPACITY: usize = 32;

fn runtime_cache() -> &'static std::sync::Mutex<Vec<RuntimeCacheEntry>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Vec<RuntimeCacheEntry>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// 清空运行时配置缓存（配置写入器成功更新后调用；mtime 签名是外部编辑的兜底）。
pub(crate) fn clear_runtime_config_cache() {
    runtime_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clear();
}

fn runtime_cache_lookup(
    cwd: &Path,
    explicit_config: Option<&Path>,
    env_config: &EnvConfig,
    overrides: &ConfigOverrides,
    stamp: &InputStamp,
) -> Option<ResolvedConfig> {
    if !stamp.cacheable {
        return None;
    }
    let cache = runtime_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache
        .iter()
        .find(|entry| {
            entry.cwd == cwd
                && entry.explicit_config.as_deref() == explicit_config
                && entry.env_config == *env_config
                && entry.overrides == *overrides
                && entry.process_env == stamp.process_env
                && entry.files == stamp.files
        })
        .map(|entry| entry.config.clone())
}

fn runtime_cache_store(
    cwd: &Path,
    explicit_config: Option<&Path>,
    env_config: EnvConfig,
    overrides: ConfigOverrides,
    stamp: InputStamp,
    config: ResolvedConfig,
) {
    let mut cache = runtime_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache.retain(|entry| {
        !(entry.cwd == cwd
            && entry.explicit_config.as_deref() == explicit_config
            && entry.env_config == env_config
            && entry.overrides == overrides)
    });
    if cache.len() >= RUNTIME_CACHE_CAPACITY {
        cache.remove(0);
    }
    cache.push(RuntimeCacheEntry {
        cwd: cwd.to_path_buf(),
        explicit_config: explicit_config.map(Path::to_path_buf),
        env_config,
        overrides,
        files: stamp.files,
        process_env: stamp.process_env,
        config,
    });
}

fn load_runtime_config_uncached(
    cwd: &Path,
    explicit_config: Option<&Path>,
    env_config: EnvConfig,
    overrides: ConfigOverrides,
) -> Result<ResolvedConfig, ConfigError> {
    // 并行加载不相关的配置源以加速启动
    let cwd_clone = cwd.to_path_buf();
    let managed_thread = thread::spawn(discover_managed_file_settings_strict);
    let user_thread = thread::spawn(|| discover_user_settings_file());
    let project_thread = thread::spawn(move || discover_project_config(&cwd_clone));

    let file_managed_settings =
        managed_thread
            .join()
            .map_err(|_| ConfigError::InvalidField {
                field: "managed-settings".to_string(),
                reason: "managed settings loader thread terminated unexpectedly".to_string(),
            })??;
    let user_settings_path = user_thread.join().unwrap_or(None);
    let project_config_path = project_thread.join().unwrap_or(None);

    let config = load_runtime_config_inner(
        cwd,
        explicit_config,
        env_config,
        overrides,
        user_settings_path,
        file_managed_settings,
        project_config_path,
    )?;

    Ok(config)
}

/// 加载运行配置，并显式指定 userSettings 路径。
///
/// 该入口主要供测试或宿主已经完成 settings source 发现时使用。`None` 表示不读取
/// userSettings；公开 [`load_runtime_config`] 仍按 TS 兼容语义自动发现并读取全局
/// userSettings。
pub fn load_runtime_config_with_user_settings_path(
    cwd: &Path,
    explicit_config: Option<&Path>,
    env_config: EnvConfig,
    overrides: ConfigOverrides,
    user_settings_path: Option<PathBuf>,
) -> Result<ResolvedConfig, ConfigError> {
    load_runtime_config_inner(
        cwd,
        explicit_config,
        env_config,
        overrides,
        user_settings_path,
        discover_managed_file_settings_strict()?,
        discover_project_config(cwd),
    )
}

pub(crate) fn load_runtime_config_inner(
    cwd: &Path,
    explicit_config: Option<&Path>,
    env_config: EnvConfig,
    overrides: ConfigOverrides,
    user_settings_path: Option<PathBuf>,
    file_managed_settings: Option<ProjectConfig>,
    project_config_path: Option<PathBuf>,
) -> Result<ResolvedConfig, ConfigError> {
    load_runtime_config_inner_with_exe_dir(
        cwd,
        explicit_config,
        env_config,
        overrides,
        user_settings_path,
        file_managed_settings,
        project_config_path,
        current_install_dir().as_deref(),
    )
}

/// 与 [`load_runtime_config_inner`] 相同，但软件目录由调用方注入（测试用）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn load_runtime_config_inner_with_exe_dir(
    cwd: &Path,
    explicit_config: Option<&Path>,
    env_config: EnvConfig,
    overrides: ConfigOverrides,
    user_settings_path: Option<PathBuf>,
    file_managed_settings: Option<ProjectConfig>,
    project_config_path: Option<PathBuf>,
    exe_dir: Option<&Path>,
) -> Result<ResolvedConfig, ConfigError> {
    let mut project = ProjectConfig::default();
    let mut loaded_files = Vec::new();
    let mut settings_sources = Vec::new();
    let mut project_mcp_config = None;
    let mut project_mcp_path_found: Option<PathBuf> = None;
    let mut pending_project_mcp_servers = Vec::new();
    // 使用传入的或显式指定的配置路径，避免重复查找
    let config_path = match explicit_config {
        Some(path) => Some(path.to_path_buf()),
        None if SettingSource::is_allowed(
            overrides.setting_sources.as_deref(),
            SettingSource::Project,
        ) =>
        {
            project_config_path
        }
        None => None,
    };
    // 软件安装目录不是工作区：cwd 或工作区根位于安装目录时，跳过所有工作区层
    // （.poemrc.json、.poem/settings*.json、security.config.toml、.mcp.json、auth.tsv）。
    // 用户级、环境变量、命令行、managed 来源不受影响。此处只读取，不创建任何目录。
    let workspace_skipped = is_install_dir_with(cwd, exe_dir)
        || config_path
            .as_deref()
            .and_then(Path::parent)
            .is_some_and(|root| is_install_dir_with(root, exe_dir));
    let config_path = if workspace_skipped { None } else { config_path };
    let project_config_root = config_path
        .as_ref()
        .and_then(|path| path.parent().map(Path::to_path_buf));
    // `.poemrc.json` 位于工作区根，与 `.poem/settings*.json` 同样不可信。
    let project_config = config_path
        .map(|path| read_workspace_settings_file(&path).map(|config| (path, config)))
        .transpose()?;
    let user_settings_path_for_consent = user_settings_path.clone();
    if explicit_config.is_none()
        && SettingSource::is_allowed(overrides.setting_sources.as_deref(), SettingSource::User)
        && let Some(path) = user_settings_path
    {
        let file_config = read_legacy_settings_config_file(&path)?;
        project = project.merge(&file_config);
        settings_sources.push(ResolvedSettingsSource::new(
            ResolvedSettingSourceKind::UserSettings,
            file_config,
            Some(path.clone()),
        ));
    }
    // 项目级 settings 来自工作区，可能被克隆的仓库控制。只有工作区被用户显式
    // 信任时，才允许它授予权限；否则只能收紧（见 strip_untrusted_project_grants）。
    let project_settings_trusted = overrides
        .trust_project_settings
        .unwrap_or_else(|| crate::workspace_trust::is_workspace_trusted(cwd));
    // 项目配置比用户设置具有更高的优先级。将发现保留在上方，以便
    // 项目根目录对下面的传统设置和 MCP 加载器可用。
    if let Some((path, mut file_config)) = project_config {
        if explicit_config.is_none() && !project_settings_trusted {
            strip_untrusted_project_grants(&mut file_config);
        }
        let before_sandbox = project.sandbox.clone();
        project = project.merge(&file_config);
        for warning in crate::scope_registry::tighten_sandbox(
            before_sandbox.as_ref(),
            &mut project.sandbox,
            file_config.sandbox.as_ref(),
        ) {
            warn_config_once(&path, &warning);
        }
        loaded_files.push(path);
    }
    if explicit_config.is_none() && !workspace_skipped {
        let legacy_settings_files = project_config_root
            .as_deref()
            .map(discover_legacy_settings_files_in_project_root)
            .unwrap_or_else(|| discover_legacy_settings_files(cwd));
        for (source, path) in legacy_settings_files {
            if !SettingSource::is_allowed(overrides.setting_sources.as_deref(), source) {
                continue;
            }
            // 工作区层（.poem/settings*.json）只来自仓库，先过滤 UserOnly 与不可信沙箱项。
            let mut file_config = read_workspace_settings_file(&path)?;
            if source == SettingSource::Project && !project_settings_trusted {
                strip_untrusted_project_grants(&mut file_config);
            }
            let before_sandbox = project.sandbox.clone();
            project = project.merge(&file_config);
            let tighten_warnings = crate::scope_registry::tighten_sandbox(
                before_sandbox.as_ref(),
                &mut project.sandbox,
                file_config.sandbox.as_ref(),
            );
            for warning in tighten_warnings {
                warn_config_once(&path, &warning);
            }
            settings_sources.push(ResolvedSettingsSource::new(
                resolved_source_kind(source),
                file_config,
                Some(path.clone()),
            ));
            loaded_files.push(path);
        }
        if SettingSource::is_allowed(overrides.setting_sources.as_deref(), SettingSource::Project) {
            let legacy_security_config = project_config_root
                .as_deref()
                .and_then(discover_legacy_security_config_in_project_root)
                .or_else(|| {
                    if project_config_root.is_none() {
                        discover_legacy_security_config(cwd)
                    } else {
                        None
                    }
                });
            if let Some(path) = legacy_security_config {
                let mut file_config = read_legacy_security_config_file(&path)?;
                if !project_settings_trusted {
                    strip_untrusted_project_grants(&mut file_config);
                }
                project = project.merge(&file_config);
                settings_sources.push(ResolvedSettingsSource::new(
                    ResolvedSettingSourceKind::ProjectSettings,
                    file_config,
                    Some(path.clone()),
                ));
                loaded_files.push(path);
            }
        }
        if SettingSource::is_allowed(overrides.setting_sources.as_deref(), SettingSource::Project) {
            let project_mcp_path = project_config_root
                .as_deref()
                .and_then(discover_project_mcp_config_in_project_root)
                .or_else(|| {
                    if project_config_root.is_none() {
                        discover_project_mcp_config(cwd)
                    } else {
                        None
                    }
                });
            if let Some(path) = project_mcp_path {
                let file_config = read_legacy_settings_config_file(&path)?;
                loaded_files.push(path.clone());
                project_mcp_path_found = Some(path);
                project_mcp_config = Some(file_config);
            }
        }
    }
    if !workspace_skipped && let Some(auth_config) = read_auth_credential(cwd) {
        project = project.merge(&auth_config);
    }
    let flag_settings = reload_flag_settings_file(&overrides)?;
    if let Some(flag_settings) = flag_settings.as_ref() {
        project = project.merge(flag_settings);
        settings_sources.push(ResolvedSettingsSource::new(
            ResolvedSettingSourceKind::FlagSettings,
            flag_settings.clone(),
            overrides.flag_settings_path.clone(),
        ));
        if let Some(path) = overrides.flag_settings_path.as_ref() {
            loaded_files.push(path.clone());
        }
    }
    let managed_settings = overrides
        .managed_settings
        .as_ref()
        .or(file_managed_settings.as_ref());
    if let Some(project_mcp) = project_mcp_config.as_ref() {
        let approval = trusted_project_mcp_approval(&settings_sources, managed_settings);
        // 授权记录只在用户级设置文件里读取；测试或宿主显式传入 userSettings 路径时以它为准。
        let consent_file = user_settings_path_for_consent
            .clone()
            .unwrap_or_else(user_settings_file_path);
        pending_project_mcp_servers = merge_approved_project_mcp_servers(
            &mut project,
            project_mcp,
            &approval,
            &consent_file,
            project_mcp_path_found.as_deref(),
        );
    }
    // Merge non-API environment settings once. API prefixes have a separate,
    // explicit order so the generic EnvConfig overlay cannot overwrite it later.
    let mut environment = env_config.to_project_overlay();
    let environment_api = std::mem::replace(
        &mut environment.api,
        crate::schema::env_to_api_overlay(&Default::default()),
    );
    project = project.merge(&environment);
    if !env_config.raw_map.is_empty() {
        // Legacy fallback fields (e.g. inferred endpoint) are the lowest env layer.
        project.apply_api_overlay(&environment_api);
    }
    project.apply_api_overlay(&crate::schema::env_to_anthropic_prefix_overlay(
        &project.env,
    ));
    project.apply_api_overlay(&crate::schema::env_to_anthropic_prefix_overlay(
        &env_config.raw_map,
    ));
    project.apply_api_overlay(&crate::schema::env_to_poem_prefix_overlay(&project.env));
    project.apply_api_overlay(&crate::schema::env_to_poem_prefix_overlay(
        &env_config.raw_map,
    ));
    if env_config.raw_map.is_empty() {
        // Programmatic EnvConfig values have no raw prefix map.
        project.apply_api_overlay(&environment_api);
    }
    if overrides.strict_mcp_config || env_config.simple_mode {
        project.mcp_servers.clear();
    }
    project = project.merge(&overrides.to_project_overlay());
    // Managed settings are mandatory policy and intentionally outrank user/env/CLI values.
    if let Some(managed_settings) = managed_settings {
        project = project.merge(managed_settings);
        settings_sources.push(ResolvedSettingsSource::new(
            ResolvedSettingSourceKind::PolicySettings,
            managed_settings.clone(),
            None,
        ));
    }
    crate::internal_memory::apply(&mut project);
    crate::validation::validate_runtime_config(&project)?;
    // An explicit --settings file is an overlay, not the current workspace.
    // Never derive project/local permission write targets from an arbitrary
    // external settings path supplied on the command line.
    let settings_root = if workspace_skipped {
        // 安装目录不能作为工作区根，否则权限写入目标会回到 <安装目录>\.poem。
        cwd.to_path_buf()
    } else {
        explicit_config
            .is_none()
            .then_some(project_config_root.clone())
            .flatten()
            .or_else(|| discover_legacy_settings_root(cwd))
            .unwrap_or_else(|| cwd.to_path_buf())
    };
    Ok(ResolvedConfig::new_with_sources_and_filter(
        project,
        loaded_files,
        settings_sources,
        overrides.setting_sources.clone(),
    )
    .with_workspace_root(settings_root)
    .with_pending_project_mcp_servers(pending_project_mcp_servers))
}

/// 配置会被频繁重新读取；同一文件的同一条警告只输出一次，避免刷屏。
fn warn_config_once(path: &Path, warning: &str) {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};
    static SEEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let key = format!("{}|{warning}", path.display());
    let first = SEEN
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(key);
    if first {
        eprintln!(
            "[{}] [poem-config] {}: {warning}",
            chrono::Local::now().format("%H:%M:%S%.3f"),
            path.display()
        );
    }
}

fn resolved_source_kind(source: SettingSource) -> ResolvedSettingSourceKind {
    match source {
        SettingSource::User => ResolvedSettingSourceKind::UserSettings,
        SettingSource::Project => ResolvedSettingSourceKind::ProjectSettings,
        SettingSource::Local => ResolvedSettingSourceKind::LocalSettings,
    }
}

/// 发现旧 TS 用户全局 settings 文件。
///
/// 对齐 TS `getSettingsFilePathForSource('userSettings')`：显式
/// `POEM_CONFIG_DIR`/`CLAUDE_CONFIG_DIR` 指向配置根，否则使用用户主目录下
/// `.poem/settings.json`。
pub fn discover_user_settings_file() -> Option<PathBuf> {
    let path = user_settings_file_path();
    path.is_file().then_some(path)
}

/// 返回全局 userSettings 的规范路径。
///
/// 即使文件尚不存在，该路径也可用于首次保存权限规则；读取入口仍只会把
/// 实际存在的文件作为配置来源加载。
pub fn user_settings_file_path() -> PathBuf {
    crate::cache_migration::configuration_directory().join(user_settings_file_name())
}

fn user_settings_file_name() -> &'static str {
    if env_truthy("POEM_CODE_USE_COWORK_PLUGINS") {
        "cowork_settings.json"
    } else {
        "settings.json"
    }
}

fn env_truthy(key: &str) -> bool {
    std::env::var(key).ok().is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

pub(crate) fn default_config_home_dir() -> PathBuf {
    std::env::var_os("POEM_CONFIG_DIR")
        .or_else(|| std::env::var_os("CLAUDE_CONFIG_DIR"))
        .map(PathBuf::from)
        .or_else(|| default_user_home_dir().map(|home| home.join(".poem")))
        .unwrap_or_else(|| PathBuf::from(".poem"))
}

/// 用户家目录：先看 `USERPROFILE`/`HOME`，让测试和宿主能把它指到隔离目录。
///
/// 不要在需要隔离的路径上改用 `dirs::home_dir()`：它在 Windows 上走系统 API，忽略这两个环境变量，
/// 测试会因此写到真实的 `~/.poem`。
pub fn default_user_home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

/// 返回当前工作区中 projectSettings/localSettings 的目标根目录。
///
/// 优先使用已有 settings 文件的项目目录；空 `.poem` 目录不会改变读取根。没有配置时使用 `cwd`，
/// 这样首次保存会创建 `<cwd>/.poem/settings*.json`，而不会静默退回用户级配置。
pub fn discover_legacy_settings_root(cwd: &Path) -> Option<PathBuf> {
    // The user settings directory is also named `.poem`. It is global state,
    // not a project settings root, and must never be selected merely because
    // a workspace happens to live somewhere below the user's home directory.
    discover_legacy_settings_root_excluding(
        cwd,
        &default_config_home_dir(),
        default_user_home_dir().as_deref(),
    )
}

fn discover_legacy_settings_root_excluding(
    cwd: &Path,
    user_settings_root: &Path,
    user_home: Option<&Path>,
) -> Option<PathBuf> {
    let mut current = Some(cwd);
    while let Some(path) = current {
        let candidate = path.join(".poem");
        if candidate.is_dir()
            && !paths_equivalent(&candidate, user_settings_root)
            && ["settings.json", "settings.local.json"]
                .iter()
                .any(|name| candidate.join(name).is_file())
        {
            return Some(path.to_path_buf());
        }
        if user_home.is_some_and(|home| paths_equivalent(path, home)) {
            break;
        }
        current = path.parent();
    }
    None
}

fn paths_equivalent(left: &Path, right: &Path) -> bool {
    let absolutize = |path: &Path| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(path))
                .unwrap_or_else(|_| path.to_path_buf())
        }
    };
    let left = std::fs::canonicalize(left).unwrap_or_else(|_| absolutize(left));
    let right = std::fs::canonicalize(right).unwrap_or_else(|_| absolutize(right));
    if cfg!(windows) {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    } else {
        left == right
    }
}

/// 逃生开关：设置为真值时，软件所在目录也允许被当作工作区（`is_install_dir` 恒为 false）。
const INSTALL_DIR_OVERRIDE_ENV: &str = "POEM_TREAT_INSTALL_DIR_AS_WORKSPACE";

/// 当前软件所在目录（`current_exe()` 的父目录）；逃生开关开启或无法解析时返回 `None`。
pub(crate) fn current_install_dir() -> Option<PathBuf> {
    current_install_dir_with(
        env_truthy(INSTALL_DIR_OVERRIDE_ENV),
        std::env::current_exe(),
    )
}

/// `current_install_dir` 的纯函数形式：`override_on` 为真时返回 `None`，否则取 `exe` 的父目录。
fn current_install_dir_with(override_on: bool, exe: std::io::Result<PathBuf>) -> Option<PathBuf> {
    if override_on {
        return None;
    }
    exe.ok()?.parent().map(Path::to_path_buf)
}

/// 判断 `path` 是否为软件所在目录。
///
/// 软件安装目录通常是可写的程序目录，不应被当成用户工作区：否则启动时会在其中创建
/// `.poem`、`.claude\memory`、`.poemai`，并读取其中的 `settings.local.json` 等工作区文件。
/// 比较前会规范化（去 `\\?\` 前缀、Windows 下不区分大小写）。
/// 设置 `POEM_TREAT_INSTALL_DIR_AS_WORKSPACE=1` 时一律返回 `false`。
pub fn is_install_dir(path: &Path) -> bool {
    is_install_dir_with(path, current_install_dir().as_deref())
}

/// 与 [`is_install_dir`] 相同，但软件目录由调用方注入（`exe_dir` 为 `current_exe()` 的父目录）。
pub(crate) fn is_install_dir_with(path: &Path, exe_dir: Option<&Path>) -> bool {
    let Some(exe_dir) = exe_dir else {
        return false;
    };
    normalize_install_path(path) == normalize_install_path(exe_dir)
}

/// 规范化路径用于安装目录比较：尽量 canonicalize，再做文本层面的归一化。
fn normalize_install_path(path: &Path) -> String {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let resolved = std::fs::canonicalize(&absolute).unwrap_or(absolute);
    normalize_install_path_text(&resolved.to_string_lossy())
}

/// 文本层面的路径归一化：去掉 Windows 扩展前缀 `\\?\`（`\\?\UNC\` 还原为 `\\`），
/// 去掉末尾分隔符，Windows 下统一小写。
fn normalize_install_path_text(text: &str) -> String {
    let mut text = if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        text.to_string()
    };
    while text.len() > 1 && (text.ends_with('\\') || text.ends_with('/')) {
        text.pop();
    }
    if cfg!(windows) {
        text.make_ascii_lowercase();
    }
    text
}

/// 返回 projectSettings 的规范路径，可用于创建尚不存在的文件。
pub fn project_settings_file_path(cwd: &Path) -> PathBuf {
    discover_legacy_settings_root(cwd)
        .unwrap_or_else(|| cwd.to_path_buf())
        .join(".poem")
        .join("settings.json")
}

/// 返回 localSettings 的规范路径，可用于创建尚不存在的文件。
///
/// 当 `cwd` 是软件安装目录时，返回用户级 settings 路径而不是 `<安装目录>\.poem\settings.local.json`：
/// 安装目录不是工作区，不应在其中创建或写入项目本地配置；权限规则保存到用户级文件是最小改法。
pub fn local_settings_file_path(cwd: &Path) -> PathBuf {
    if is_install_dir(cwd) {
        return user_settings_file_path();
    }
    discover_legacy_settings_root(cwd)
        .unwrap_or_else(|| cwd.to_path_buf())
        .join(".poem")
        .join("settings.local.json")
}

/// 发现并合并 TS `policySettings` 的文件来源。
///
/// 对齐 TS `loadManagedFileSettings()`：`managed-settings.json` 是最低优先级
/// base，`managed-settings.d/*.json` 按文件名排序后依次合并，后者覆盖前者。TS
/// 会把无效文件转为 validation errors 并继续启动；配置层暂不承载 errors，因此
/// 这里跳过无法解析的文件，避免一个损坏的策略片段阻断所有配置加载。
pub fn discover_managed_file_settings() -> Option<ProjectConfig> {
    let root = managed_file_path();
    let mut found = false;
    let mut merged = ProjectConfig::default();
    let base = root.join("managed-settings.json");
    if let Some(config) = read_optional_legacy_settings_config_file(&base)
        && !is_empty_project_overlay(&config)
    {
        merged = merged.merge(&config);
        found = true;
    }

    let drop_in_dir = root.join("managed-settings.d");
    let mut entries = fs::read_dir(&drop_in_dir)
        .ok()
        .into_iter()
        .flat_map(|entries| entries.filter_map(Result::ok))
        .filter_map(|entry| {
            let file_type = entry.file_type().ok()?;
            if !(file_type.is_file() || file_type.is_symlink()) {
                return None;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') || !name.ends_with(".json") {
                return None;
            }
            Some(entry.path())
        })
        .collect::<Vec<_>>();
    entries.sort_by(|left, right| left.file_name().cmp(&right.file_name()));
    for path in entries {
        if let Some(config) = read_optional_legacy_settings_config_file(&path)
            && !is_empty_project_overlay(&config)
        {
            merged = merged.merge(&config);
            found = true;
        }
    }

    found.then_some(merged)
}

/// Strict managed settings discovery used by the runtime security boundary.
///
/// A policy file that exists but cannot be read or parsed must not silently
/// disappear: doing so can remove a managed deny rule and make a request less
/// restrictive than policy intended. Missing files/directories remain a normal
/// "no policy" result.
fn discover_managed_file_settings_strict() -> Result<Option<ProjectConfig>, ConfigError> {
    discover_managed_file_settings_strict_at(&managed_file_path())
}

fn discover_managed_file_settings_strict_at(
    root: &Path,
) -> Result<Option<ProjectConfig>, ConfigError> {
    let mut found = false;
    let mut merged = ProjectConfig::default();
    let base = root.join("managed-settings.json");
    if base.exists() {
        let config = read_legacy_settings_config_file(&base)
            .map_err(|error| managed_settings_error(&base, error))?;
        if !is_empty_project_overlay(&config) {
            merged = merged.merge(&config);
            found = true;
        }
    }

    let drop_in_dir = root.join("managed-settings.d");
    let mut entries = match fs::read_dir(&drop_in_dir) {
        Ok(entries) => entries
            .map(|entry| {
                let entry = entry.map_err(|error| ConfigError::Io {
                    path: drop_in_dir.clone(),
                    reason: error.to_string(),
                })?;
                let file_type = entry.file_type().map_err(|error| ConfigError::Io {
                    path: entry.path(),
                    reason: error.to_string(),
                })?;
                if !(file_type.is_file() || file_type.is_symlink()) {
                    return Ok(None);
                }
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.starts_with('.') || !name.ends_with(".json") {
                    return Ok(None);
                }
                Ok(Some(entry.path()))
            })
            .collect::<Result<Vec<_>, ConfigError>>()?
            .into_iter()
            .flatten()
            .collect::<Vec<_>>(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => {
            return Err(ConfigError::Io {
                path: drop_in_dir,
                reason: error.to_string(),
            });
        }
    };
    entries.sort_by(|left, right| left.file_name().cmp(&right.file_name()));
    for path in entries {
        let config = read_legacy_settings_config_file(&path)
            .map_err(|error| managed_settings_error(&path, error))?;
        if !is_empty_project_overlay(&config) {
            merged = merged.merge(&config);
            found = true;
        }
    }

    Ok(found.then_some(merged))
}

fn managed_settings_error(path: &Path, error: ConfigError) -> ConfigError {
    match error {
        ConfigError::Io { reason, .. } => ConfigError::Io {
            path: path.to_path_buf(),
            reason,
        },
        other => ConfigError::InvalidField {
            field: path.display().to_string(),
            reason: other.to_string(),
        },
    }
}

/// Re-read an explicit `--settings <file>` on every runtime load. The CLI
/// parser stores the initial snapshot for argument validation, but permission
/// resolvers must observe edits made while a GUI/TUI session is running.
fn reload_flag_settings_file(
    overrides: &ConfigOverrides,
) -> Result<Option<ProjectConfig>, ConfigError> {
    if let Some(path) = overrides.flag_settings_path.as_ref() {
        let source = fs::read_to_string(path).map_err(|error| ConfigError::Io {
            path: path.clone(),
            reason: error.to_string(),
        })?;
        return ProjectConfig::parse_legacy_json_sample(&source)
            .map(Some)
            .map_err(|error| ConfigError::InvalidField {
                field: format!("--settings:{}", path.display()),
                reason: error.to_string(),
            });
    }
    Ok(overrides.flag_settings.clone())
}

/// Compute a content fingerprint for all permission-bearing runtime sources.
///
/// The fingerprint deliberately derives its payload from the same
/// [`load_runtime_config`] path used for authorization. Consumers keep it
/// alongside a session-scoped authorization cache and clear that cache
/// whenever the effective policy changes. Unrelated settings edits therefore
/// do not cause a spurious permission prompt.
pub fn permission_config_fingerprint(cwd: &Path, overrides: &ConfigOverrides) -> u64 {
    let mut hasher = DefaultHasher::new();
    let env = EnvConfig::from_map(&std::env::vars().collect());
    match load_runtime_config(cwd, None, env, overrides.clone()) {
        Ok(resolved) => {
            // Hash only fields that can change authorization. Editing an
            // unrelated preference must not cause a safe tool to prompt on
            // its next turn merely because the settings file bytes changed.
            "effective-permission-policy".hash(&mut hasher);
            serde_json::to_vec(&(
                &resolved.project.permissions,
                &resolved.project.permission_mode,
                &resolved.permission_mode,
                &resolved.project.sandbox,
            ))
            .unwrap_or_default()
            .hash(&mut hasher);
        }
        Err(error) => {
            // Keep failures distinguishable from a valid policy. The resolver
            // will fail closed while the error persists; a subsequent valid
            // load produces a different fingerprint and clears old grants.
            "invalid-permission-policy".hash(&mut hasher);
            error.to_string().hash(&mut hasher);
        }
    }
    hasher.finish()
}

fn read_optional_legacy_settings_config_file(path: &Path) -> Option<ProjectConfig> {
    if !path.is_file() {
        return None;
    }
    read_legacy_settings_config_file(path).ok()
}

fn is_empty_project_overlay(config: &ProjectConfig) -> bool {
    config == &ProjectConfig::default()
}

fn managed_file_path() -> PathBuf {
    if std::env::var("USER_TYPE").ok().as_deref() == Some("ant")
        && let Some(path) = std::env::var_os("POEM_CODE_MANAGED_SETTINGS_PATH")
        && !path.is_empty()
    {
        return PathBuf::from(path);
    }
    #[cfg(target_os = "macos")]
    {
        PathBuf::from("/Library/Application Support/PoemCode")
    }
    #[cfg(target_os = "windows")]
    {
        PathBuf::from(r"C:\Program Files\PoemCode")
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        PathBuf::from("/etc/poem-code")
    }
}

/// 发现项目配置文件。
///
/// `cwd` 是当前工作目录；返回值是向上查找到的第一个 `.poemrc.json`。
pub fn discover_project_config(cwd: &Path) -> Option<PathBuf> {
    let mut current = Some(cwd);
    while let Some(path) = current {
        let candidate = path.join(".poemrc.json");
        if candidate.is_file() {
            return Some(candidate);
        }
        current = path.parent();
    }
    None
}

/// 发现项目共享 `.mcp.json`。
///
/// 与 `.poem/settings.json` 的项目发现保持一致：从当前目录向上查找第一个文件，
/// 避免子项目同时继承多个父目录 MCP 配置。
pub fn discover_project_mcp_config(cwd: &Path) -> Option<PathBuf> {
    let mut current = Some(cwd);
    while let Some(path) = current {
        if let Some(candidate) = discover_project_mcp_config_in_project_root(path) {
            return Some(candidate);
        }
        current = path.parent();
    }
    None
}

fn discover_project_mcp_config_in_project_root(project_root: &Path) -> Option<PathBuf> {
    let candidate = project_root.join(".mcp.json");
    candidate.is_file().then_some(candidate)
}

/// 放行项目 `.mcp.json` 里的服务器。
///
/// 一个服务器被加载，当且仅当它没有被拒绝，并且满足下列之一：
/// - 它的身份指纹（命令、参数、工作目录、env，或远程的 URL、headers）已在用户级授权文件
///   `mcpServerConsents` 中授权（由 `poem mcp approve`、`/mcp grant`、GUI 授权写入）；
/// - 受信任来源开了 `enableAllProjectMcpServers`（用户自己的显式开关，等于放弃逐个授权）。
///
/// 授权只读用户级文件，工作区文件伪造不了；仓库改了定义，指纹随之变化，授权自动失效。
/// `consent_state` 读取失败按未授权处理（fail closed）。
fn merge_approved_project_mcp_servers(
    project: &mut ProjectConfig,
    project_mcp: &ProjectConfig,
    approval: &ProjectConfig,
    consent_file: &Path,
    source_path: Option<&Path>,
) -> Vec<crate::schema::PendingProjectMcpServer> {
    let mut pending = Vec::new();
    let enable_all = approval.enable_all_project_mcp_servers == Some(true);
    for (name, server) in &project_mcp.mcp_servers {
        let granted = || {
            let identity = crate::mcp_consent::identity_for_server(name, server);
            matches!(
                crate::mcp_consent::consent_state_at(consent_file, &identity),
                Ok(crate::mcp_consent::McpConsentState::Granted)
            )
        };
        let explicitly_disabled = approval
            .disabled_mcpjson_servers
            .iter()
            .any(|disabled| disabled == name);
        if !explicitly_disabled && (enable_all || granted()) {
            project
                .mcp_servers
                .entry(name.clone())
                .or_insert_with(|| server.clone());
        } else if !explicitly_disabled && !project.mcp_servers.contains_key(name) {
            let identity = crate::mcp_consent::identity_for_server(name, server);
            let summary = if identity.transport == "stdio" {
                std::iter::once(identity.command.as_str())
                    .chain(identity.args.iter().map(String::as_str))
                    .collect::<Vec<_>>()
                    .join(" ")
            } else {
                identity.command.clone()
            };
            pending.push(crate::schema::PendingProjectMcpServer {
                name: name.clone(),
                transport: identity.transport,
                summary,
                source_path: source_path.map(Path::to_path_buf),
            });
        }
    }
    pending
}

fn trusted_project_mcp_approval(
    settings_sources: &[ResolvedSettingsSource],
    managed_settings: Option<&ProjectConfig>,
) -> ProjectConfig {
    let mut approval = ProjectConfig::default();
    for source in settings_sources.iter().filter(|source| {
        matches!(
            source.source,
            ResolvedSettingSourceKind::UserSettings
                | ResolvedSettingSourceKind::LocalSettings
                | ResolvedSettingSourceKind::FlagSettings
        )
    }) {
        approval = approval.merge(&source.config);
    }
    if let Some(managed_settings) = managed_settings {
        approval = approval.merge(managed_settings);
    }
    approval
}

/// 发现旧 TS settings 文件。
///
/// `cwd` 是当前工作目录；返回值按旧合并顺序包含 `.poem/settings.json` 和
/// `.poem/settings.local.json`。函数只向上查找第一个包含 `.poem` 的项目目录。
pub fn discover_legacy_settings_files(cwd: &Path) -> Vec<(SettingSource, PathBuf)> {
    discover_legacy_settings_files_excluding(
        cwd,
        &default_config_home_dir(),
        default_user_home_dir().as_deref(),
    )
}

fn discover_legacy_settings_files_excluding(
    cwd: &Path,
    user_settings_root: &Path,
    user_home: Option<&Path>,
) -> Vec<(SettingSource, PathBuf)> {
    let mut current = Some(cwd);
    while let Some(path) = current {
        let poem_dir = path.join(".poem");
        if !paths_equivalent(&poem_dir, user_settings_root) {
            let discovered = discover_legacy_settings_files_in_project_root(path);
            if !discovered.is_empty() {
                return discovered;
            }
        }
        if user_home.is_some_and(|home| paths_equivalent(path, home)) {
            break;
        }
        current = path.parent();
    }
    Vec::new()
}

/// 在指定项目根目录内发现旧 TS settings 文件。
///
/// `project_root` 是已经确定的项目根；函数不会继续向父目录查找，避免拥有
/// `.poemrc.json` 的测试或子项目误继承父目录旧 settings。
fn discover_legacy_settings_files_in_project_root(
    project_root: &Path,
) -> Vec<(SettingSource, PathBuf)> {
    let poem_dir = project_root.join(".poem");
    if !poem_dir.is_dir() {
        return Vec::new();
    }
    [
        (SettingSource::Project, "settings.json"),
        (SettingSource::Local, "settings.local.json"),
    ]
    .iter()
    .map(|(source, name)| (*source, poem_dir.join(name)))
    .filter(|(_, candidate)| candidate.is_file())
    .collect()
}

/// 发现旧安全配置文件。
///
/// `cwd` 是当前工作目录；返回值是向上查找到的第一个
/// `.poem/security.config.toml` 或 `security.config.toml`。
pub fn discover_legacy_security_config(cwd: &Path) -> Option<PathBuf> {
    discover_legacy_security_config_excluding(
        cwd,
        &default_config_home_dir(),
        default_user_home_dir().as_deref(),
    )
}

fn discover_legacy_security_config_excluding(
    cwd: &Path,
    user_settings_root: &Path,
    user_home: Option<&Path>,
) -> Option<PathBuf> {
    let mut current = Some(cwd);
    while let Some(path) = current {
        let poem_dir = path.join(".poem");
        if !paths_equivalent(&poem_dir, user_settings_root)
            && let Some(candidate) = discover_legacy_security_config_in_project_root(path)
        {
            return Some(candidate);
        }
        if user_home.is_some_and(|home| paths_equivalent(path, home)) {
            break;
        }
        current = path.parent();
    }
    None
}

/// 在指定项目根目录内发现旧安全配置文件。
///
/// `project_root` 是已经确定的项目根；函数不会继续向父目录查找。
fn discover_legacy_security_config_in_project_root(project_root: &Path) -> Option<PathBuf> {
    [
        project_root.join(".poem").join("security.config.toml"),
        project_root.join("security.config.toml"),
    ]
    .into_iter()
    .find(|candidate| candidate.is_file())
}

/// 读取项目配置文件。
///
/// `path` 是配置文件路径；返回值是解析后的项目配置。
pub fn read_project_config_file(path: &Path) -> Result<ProjectConfig, ConfigError> {
    let source = fs::read_to_string(path).map_err(|error| ConfigError::Io {
        path: path.to_path_buf(),
        reason: error.to_string(),
    })?;
    let value = decode_settings_overlay(&source)?;
    crate::diagnostics::report(path, &value);
    project_from_settings_overlay(&value)
}

/// 读取旧 TS `.poem/settings*.json` overlay。
///
/// 旧 settings 文件由用户和旧运行时增量写入，迁移时只作为 overlay 合并。
/// 空文件表示旧运行时尚未写入有效设置，应按空 overlay 处理；`.poemrc.json`
/// 仍通过 `read_project_config_file` 保持严格 JSON 校验。
pub fn read_legacy_settings_config_file(path: &Path) -> Result<ProjectConfig, ConfigError> {
    let source = fs::read_to_string(path).map_err(|error| ConfigError::Io {
        path: path.to_path_buf(),
        reason: error.to_string(),
    })?;

    let value = decode_settings_overlay(&source)?;
    crate::diagnostics::report(path, &value);
    project_from_settings_overlay(&value)
}

/// 读取工作区设置文件（`.poem/settings*.json`、`.poemrc.json`）。
///
/// 工作区内容不可信：先按 `scope_registry` 剥离 UserOnly 项，再解析。被忽略的项写入 diagnostics。
pub fn read_workspace_settings_file(path: &Path) -> Result<ProjectConfig, ConfigError> {
    let source = fs::read_to_string(path).map_err(|error| ConfigError::Io {
        path: path.to_path_buf(),
        reason: error.to_string(),
    })?;
    let mut value = decode_settings_overlay(&source)?;
    let warnings = crate::scope_registry::filter_workspace_overlay(&mut value);
    for warning in &warnings {
        warn_config_once(path, warning);
    }
    crate::diagnostics::report(path, &value);
    project_from_settings_overlay(&value)
}

/// Decode editable overlays identically for CLI and GUI, including legacy BOM/empty files.
pub fn decode_settings_overlay(source: &str) -> Result<serde_json::Value, ConfigError> {
    let source = source.strip_prefix('\u{FEFF}').unwrap_or(source);
    if source.trim().is_empty() {
        return Ok(serde_json::json!({}));
    }
    let value: serde_json::Value =
        serde_json::from_str(source).map_err(|error| ConfigError::InvalidField {
            field: "json".into(),
            reason: t_with_params(
                "config.errors.jsonParseFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    if !value.is_object() {
        return Err(ConfigError::InvalidField {
            field: "json".into(),
            reason: "settings root must be an object".into(),
        });
    }
    Ok(value)
}

pub fn project_from_settings_overlay(
    root: &serde_json::Value,
) -> Result<ProjectConfig, ConfigError> {
    let mut root = root.clone();
    let object = root
        .as_object_mut()
        .ok_or_else(|| ConfigError::InvalidField {
            field: "json".into(),
            reason: "settings root must be an object".into(),
        })?;
    object
        .entry("language")
        .or_insert_with(|| serde_json::json!(""));
    ProjectConfig::parse_legacy_json_sample(&root.to_string())
}

/// Editable files and writable target share exactly the runtime discovery root.
pub fn editable_settings_files(workspace: &Path) -> Vec<PathBuf> {
    let mut files = vec![user_settings_file_path()];
    if let Some(project) = discover_project_config(workspace) {
        if let Some(parent) = project.parent() {
            files.extend([
                project.clone(),
                parent.join(".poem/settings.json"),
                parent.join(".poem/settings.local.json"),
            ]);
        }
    } else {
        files.extend(
            discover_legacy_settings_files(workspace)
                .into_iter()
                .map(|(_, path)| path),
        );
    }
    files
}

/// 返回可编辑的 localSettings 写入目标。
///
/// 若工作区根（或 `cwd`）是软件安装目录，则返回用户级 settings 路径，原因同
/// [`local_settings_file_path`]：安装目录不是工作区，不写入 `<安装目录>\.poem\settings.local.json`。
pub fn editable_local_settings_path(workspace: &Path) -> PathBuf {
    if is_install_dir(workspace) {
        return user_settings_file_path();
    }
    discover_project_config(workspace)
        .and_then(|project| {
            project.parent().and_then(|parent| {
                if is_install_dir(parent) {
                    None
                } else {
                    Some(parent.join(".poem/settings.local.json"))
                }
            })
        })
        .unwrap_or_else(|| local_settings_file_path(workspace))
}

/// 读取旧 `security.config.toml`。
///
/// 迁移阶段只解析安全配置中的稳定权限数组字段，未知字段由旧运行时或后续专门
/// schema 处理。支持 `allow`、`deny`、`ask`、`allowedTools`、`deniedTools`
/// 和 `defaultMode` 的常见 TOML 写法。
pub fn read_legacy_security_config_file(path: &Path) -> Result<ProjectConfig, ConfigError> {
    let source = fs::read_to_string(path).map_err(|error| ConfigError::Io {
        path: path.to_path_buf(),
        reason: error.to_string(),
    })?;
    let value = source
        .parse::<toml::Value>()
        .map_err(|error| ConfigError::InvalidField {
            field: path.display().to_string(),
            reason: t_with_params(
                "config.errors.tomlParseFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    let root = value.as_table();
    let permissions_table = root
        .and_then(|table| table.get("permissions"))
        .and_then(toml::Value::as_table);
    let permissions = PermissionsConfig {
        allow: toml_string_array(root, permissions_table, "allow")
            .into_iter()
            .chain(toml_string_array(root, permissions_table, "allowedTools"))
            .collect(),
        deny: toml_string_array(root, permissions_table, "deny")
            .into_iter()
            .chain(toml_string_array(root, permissions_table, "deniedTools"))
            .chain(toml_string_array(
                root,
                permissions_table,
                "disallowedTools",
            ))
            .collect(),
        ask: toml_string_array(root, permissions_table, "ask"),
        response_timeout_secs: toml_u64(root, permissions_table, "response_timeout_secs")
            .or_else(|| toml_u64(root, permissions_table, "responseTimeoutSecs"))
            .filter(|value| *value > 0),
        additional_directories: toml_string_array(root, permissions_table, "additionalDirectories"),
        disable_bypass_permissions_mode: toml_string(
            root,
            permissions_table,
            "disableBypassPermissionsMode",
        ),
        disable_auto_mode: toml_string(root, permissions_table, "disableAutoMode"),
    };
    let mut config = ProjectConfig {
        schema_url: None,
        language: String::new(),
        api: ApiConfig {
            context_window: None,
            format: String::new(),
            provider: None,
            base_url: None,
            api_key: None,
            model: None,
            max_tokens: None,
            temperature: None,
            top_p: None,
            timeout_ms: None,
            retry_count: None,
            retry_interval_ms: None,
            proxy_url: None,
            input_price_per_million: None,
            output_price_per_million: None,
        },
        memory: Default::default(),
        permissions,
        session: Default::default(),
        mcp_servers: Default::default(),
        enable_all_project_mcp_servers: None,
        disabled_mcpjson_servers: Default::default(),
        allowed_mcp_servers: Default::default(),
        denied_mcp_servers: Default::default(),
        env: Default::default(),
        enabled_plugins: Default::default(),
        enabled_plugins_raw: Default::default(),
        ssh_configs: Default::default(),
        extra_known_marketplaces: Default::default(),
        strict_known_marketplaces: Default::default(),
        blocked_marketplaces: Default::default(),
        plugin_configs: Default::default(),
        agents: Default::default(),
        always_thinking_enabled: None,
        output_style: None,
        proactivity: None,
        advisor_model: None,
        fast_mode: None,
        fast_mode_per_session_opt_in: None,
        agent: None,
        minimum_version: None,
        plugin_trust_message: None,
        api_key_helper: None,
        aws_credential_export: None,
        aws_auth_refresh: None,
        gcp_auth_refresh: None,
        xaa_idp: None,
        sandbox: None,
        hooks: None,
        remote_default_environment_id: None,
        worktree_symlink_directories: Vec::new(),
        worktree_sparse_paths: Vec::new(),
        verbose: None,
        preferred_notif_channel: None,
        editor_mode: None,
        teammate_mode: None,
        theme: None,
        file_suggestion: None,
        voice_enabled: None,
        remote_control_at_startup: None,
        classifier_permissions_enabled: None,
        min_sleep_duration_ms: None,
        max_sleep_duration_ms: None,
        prompt_suggestion_enabled: None,
        show_clear_context_on_plan_accept: None,
        channels_enabled: None,
        prefers_reduced_motion: None,
        show_thinking_summaries: None,
        status_line: None,
        disable_all_hooks: None,
        default_shell: None,
        allow_managed_hooks_only: None,
        allowed_http_hook_urls: Default::default(),
        http_hook_allowed_env_vars: Default::default(),
        respect_gitignore: None,
        attribution: None,
        include_co_authored_by: None,
        include_git_instructions: None,
        available_models: Default::default(),
        model_overrides: Default::default(),
        force_login_method: None,
        spinner_tips_enabled: None,
        spinner_verbs: None,
        spinner_tips_override: None,
        syntax_highlighting_disabled: None,
        terminal_title_from_rename: None,
        effort_level: None,
        force_login_org_uuid: None,
        otel_headers_helper: None,
        feedback_survey_rate: None,
        company_announcements: Default::default(),
        auto_updates_channel: None,
        disable_deep_link_registration: None,
        poemai_md_excludes: Default::default(),
        assistant: None,
        assistant_name: None,
        allowed_channel_plugins: None,
        default_view: None,
        task_complete_notif_enabled: None,
        input_needed_notif_enabled: None,
        agent_push_notif_enabled: None,
        auto_compact_enabled: None,
        file_checkpointing_enabled: None,
        terminal_progress_bar_enabled: None,
        todo_feature_enabled: None,
        show_turn_duration: None,
        cleanup_period_days: None,
        skip_web_fetch_preflight: None,
        allow_managed_permission_rules_only: None,
        allow_managed_mcp_servers_only: None,
        strict_plugin_only_customization: None,
        has_completed_onboarding: false,
        has_acknowledged_cost_threshold: false,
        idle_return_dismissed: false,
        diff_tool: String::new(),
        plans_directory: toml_string(root, permissions_table, "plansDirectory"),
        auto_connect_ide: None,
        auto_install_ide_extension: None,
        has_ide_auto_connect_dialog_been_shown: false,
        has_ide_onboarding_been_shown: Default::default(),
        disable_auto_mode: toml_string(root, permissions_table, "disableAutoMode"),
        skip_dangerous_mode_permission_prompt: toml_bool(
            root,
            permissions_table,
            "skipDangerousModePermissionPrompt",
        ),
        skip_auto_permission_prompt: toml_bool(root, permissions_table, "skipAutoPermissionPrompt"),
        use_auto_mode_during_plan: toml_bool(root, permissions_table, "useAutoModeDuringPlan"),
        auto_mode: toml_auto_mode_prompt_config(root),
        permission_mode: toml_string(root, permissions_table, "defaultMode").unwrap_or_default(),
        ui_mode: String::new(),
        legacy_extra: Default::default(),
    };
    if config.permission_mode.is_empty() {
        config.permission_mode =
            toml_string(root, permissions_table, "permissionMode").unwrap_or_default();
    }
    Ok(config)
}

fn toml_bool(
    root: Option<&toml::map::Map<String, toml::Value>>,
    permissions: Option<&toml::map::Map<String, toml::Value>>,
    key: &str,
) -> Option<bool> {
    permissions
        .and_then(|table| table.get(key))
        .or_else(|| root.and_then(|table| table.get(key)))
        .and_then(toml::Value::as_bool)
}

fn toml_u64(
    root: Option<&toml::map::Map<String, toml::Value>>,
    permissions: Option<&toml::map::Map<String, toml::Value>>,
    key: &str,
) -> Option<u64> {
    permissions
        .and_then(|table| table.get(key))
        .or_else(|| root.and_then(|table| table.get(key)))
        .and_then(toml::Value::as_integer)
        .and_then(|value| u64::try_from(value).ok())
}

fn toml_string(
    root: Option<&toml::map::Map<String, toml::Value>>,
    permissions: Option<&toml::map::Map<String, toml::Value>>,
    key: &str,
) -> Option<String> {
    permissions
        .and_then(|table| table.get(key))
        .or_else(|| root.and_then(|table| table.get(key)))
        .and_then(toml::Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(ToString::to_string)
}

fn toml_string_array(
    root: Option<&toml::map::Map<String, toml::Value>>,
    permissions: Option<&toml::map::Map<String, toml::Value>>,
    key: &str,
) -> Vec<String> {
    permissions
        .and_then(|table| table.get(key))
        .or_else(|| root.and_then(|table| table.get(key)))
        .and_then(toml::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(toml::Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn toml_auto_mode_prompt_config(
    root: Option<&toml::map::Map<String, toml::Value>>,
) -> Option<AutoModePromptConfig> {
    let auto_mode = root
        .and_then(|table| table.get("autoMode"))
        .and_then(toml::Value::as_table)?;
    let config = AutoModePromptConfig {
        allow: toml_table_string_array(auto_mode, "allow"),
        soft_deny: toml_table_string_array(auto_mode, "soft_deny"),
        deny: toml_table_string_array(auto_mode, "deny"),
        environment: toml_table_string_array(auto_mode, "environment"),
    };
    (!config.is_empty()).then_some(config)
}

fn toml_table_string_array(table: &toml::map::Map<String, toml::Value>, key: &str) -> Vec<String> {
    table
        .get(key)
        .and_then(toml::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(toml::Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{
        discover_legacy_security_config, discover_legacy_security_config_excluding,
        discover_legacy_settings_files, discover_legacy_settings_files_excluding,
        discover_legacy_settings_root_excluding, load_runtime_config_inner,
        read_legacy_security_config_file, read_legacy_settings_config_file,
    };
    use crate::schema::{
        ConfigError, ConfigOverrides, CustomizationSurface, EnvConfig, ProjectConfig, SettingSource,
    };
    use poem_i18n::t_with_params;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(prefix: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("{prefix}-{nonce}"))
    }

    #[test]
    fn legacy_settings_parse_strict_plugin_only_customization_like_ts() {
        let all_locked =
            ProjectConfig::parse_legacy_json_sample(r#"{"strictPluginOnlyCustomization":true}"#)
                .unwrap();
        assert!(
            all_locked
                .strict_plugin_only_customization
                .as_ref()
                .unwrap()
                .locks_surface(CustomizationSurface::Agents)
        );

        let agents_only = ProjectConfig::parse_legacy_json_sample(
            r#"{"strictPluginOnlyCustomization":["agents","futureSurface"]}"#,
        )
        .unwrap();
        let policy = agents_only
            .strict_plugin_only_customization
            .as_ref()
            .unwrap();
        assert!(policy.locks_surface(CustomizationSurface::Agents));
        assert!(!policy.locks_surface(CustomizationSurface::Skills));
        assert!(
            !agents_only
                .legacy_extra
                .contains_key("strictPluginOnlyCustomization")
        );

        let invalid = ProjectConfig::parse_legacy_json_sample(
            r#"{"strictPluginOnlyCustomization":"agents"}"#,
        )
        .unwrap();
        assert!(invalid.strict_plugin_only_customization.is_none());
    }

    #[test]
    fn legacy_gui_api_settings_without_format_default_to_auto() {
        let config = ProjectConfig::parse_legacy_json_sample(
            r#"{"language":"zh","api":{"provider":"openai","baseUrl":"https://api.example.test/v1","apiKey":"test-key","model":"gpt-test"}}"#,
        )
        .unwrap();

        assert_eq!(config.api.format, "auto");
        assert_eq!(config.api.provider.as_deref(), Some("openai"));
        assert_eq!(
            config.api.base_url.as_deref(),
            Some("https://api.example.test/v1")
        );
        assert_eq!(config.api.api_key.as_deref(), Some("test-key"));
        assert_eq!(config.api.model.as_deref(), Some("gpt-test"));
    }

    #[test]
    fn loader_accepts_gui_style_api_settings_without_format() {
        let root = temp_root("poem-config-gui-api-settings");
        let config_home = root.join("config-home");
        std::fs::create_dir_all(&config_home).unwrap();
        std::fs::write(
            root.join(".poemrc.json"),
            r#"{"language":"zh","api":{"format":"auto"}}"#,
        )
        .unwrap();
        std::fs::write(
            config_home.join("settings.json"),
            r#"{"api":{"provider":"anthropic","base_url":"https://api.anthropic.com","api_key":"test-key","model":"claude-test"}}"#,
        )
        .unwrap();

        let config = load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            ConfigOverrides::default(),
            Some(config_home.join("settings.json")),
            None,
            Some(root.join(".poemrc.json")),
        )
        .unwrap();

        assert_eq!(config.project.api.format, "auto");
        let user_settings = config
            .settings_sources
            .iter()
            .find(|source| source.source == crate::schema::ResolvedSettingSourceKind::UserSettings)
            .unwrap();
        assert_eq!(user_settings.config.api.format, "auto");
        assert_eq!(
            user_settings.config.api.provider.as_deref(),
            Some("anthropic")
        );
        assert_eq!(
            user_settings.config.api.model.as_deref(),
            Some("claude-test")
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn explicit_empty_api_format_remains_invalid() {
        let config = ProjectConfig::parse_legacy_json_sample(
            r#"{"language":"zh","api":{"format":"","provider":"openai","model":"gpt-test"}}"#,
        )
        .unwrap();

        let error = crate::validation::validate_runtime_config(&config).unwrap_err();
        assert!(matches!(
            error,
            ConfigError::InvalidField { field, reason }
                if field == "api.format" && reason == t_with_params("config.errors.cannotBeEmpty", &[])
        ));
    }

    #[test]
    fn loader_discovers_and_merges_legacy_settings_files() {
        let root = temp_root("poem-config-legacy-settings");
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        std::fs::write(
            poem_dir.join("settings.json"),
            r#"{"permissions":{"allow":["Read(src/**)"],"defaultMode":"plan"},"autoMemoryEnabled":true}"#,
        )
        .unwrap();
        std::fs::write(
            poem_dir.join("settings.local.json"),
            r#"{"permissions":{"deny":["Bash(rm:*)"],"defaultMode":"acceptEdits"},"diffTool":"terminal"}"#,
        )
        .unwrap();

        let files = discover_legacy_settings_files(&root);
        assert_eq!(
            files,
            vec![
                (SettingSource::Project, poem_dir.join("settings.json")),
                (SettingSource::Local, poem_dir.join("settings.local.json")),
            ]
        );

        let config = load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            ConfigOverrides {
                trust_project_settings: Some(true),
                ..ConfigOverrides::default()
            },
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(config.project.permissions.allow, vec!["Read(src/**)"]);
        assert_eq!(config.project.permissions.deny, vec!["Bash(rm:*)"]);
        assert_eq!(config.permission_mode, "acceptEdits");
        assert_eq!(config.project.diff_tool, "terminal");
        assert_eq!(config.loaded_files.len(), 2);
        assert_eq!(config.settings_sources.len(), 2);
        assert_eq!(
            config.settings_sources[0].source,
            crate::schema::ResolvedSettingSourceKind::ProjectSettings
        );
        assert_eq!(
            config.settings_sources[0].config.permissions.allow,
            vec!["Read(src/**)"]
        );
        assert_eq!(
            config.settings_sources[1].source,
            crate::schema::ResolvedSettingSourceKind::LocalSettings
        );
        assert_eq!(
            config.settings_sources[1].config.permissions.deny,
            vec!["Bash(rm:*)"]
        );
    }

    #[test]
    fn project_discovery_never_reclassifies_user_settings_as_project_settings() {
        let root = temp_root("poem-config-user-settings-boundary");
        let user_home = root.join("home");
        let user_settings_root = user_home.join(".poem");
        let workspace = user_home.join("workspaces").join("demo");
        let nested_workspace = workspace.join("src");
        std::fs::create_dir_all(&user_settings_root).unwrap();
        std::fs::create_dir_all(&nested_workspace).unwrap();
        std::fs::write(
            user_settings_root.join("settings.json"),
            r#"{"permissions":{"allow":["Read(global/**)"]}}"#,
        )
        .unwrap();
        std::fs::write(user_settings_root.join("settings.local.json"), "{}").unwrap();
        std::fs::write(
            user_settings_root.join("security.config.toml"),
            "allow = [\"WebFetch(domain:global.example)\"]\n",
        )
        .unwrap();

        assert_eq!(
            discover_legacy_settings_root_excluding(
                &nested_workspace,
                &user_settings_root,
                Some(&user_home),
            ),
            None
        );
        assert!(
            discover_legacy_settings_files_excluding(
                &nested_workspace,
                &user_settings_root,
                Some(&user_home),
            )
            .is_empty()
        );
        assert_eq!(
            discover_legacy_security_config_excluding(
                &nested_workspace,
                &user_settings_root,
                Some(&user_home),
            ),
            None
        );

        let project_settings_root = workspace.join(".poem");
        std::fs::create_dir_all(&project_settings_root).unwrap();
        std::fs::write(project_settings_root.join("settings.json"), "{}").unwrap();
        std::fs::write(
            project_settings_root.join("security.config.toml"),
            "allow = [\"Read(project/**)\"]\n",
        )
        .unwrap();

        assert_eq!(
            discover_legacy_settings_root_excluding(
                &nested_workspace,
                &user_settings_root,
                Some(&user_home),
            ),
            Some(workspace.clone())
        );
        assert_eq!(
            discover_legacy_settings_files_excluding(
                &nested_workspace,
                &user_settings_root,
                Some(&user_home),
            ),
            vec![(
                SettingSource::Project,
                project_settings_root.join("settings.json")
            )]
        );
        assert_eq!(
            discover_legacy_security_config_excluding(
                &nested_workspace,
                &user_settings_root,
                Some(&user_home),
            ),
            Some(project_settings_root.join("security.config.toml"))
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn loader_reads_user_settings_before_project_and_local_like_ts() {
        let root = temp_root("poem-config-user-settings");
        let config_home = root.join("config-home");
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&config_home).unwrap();
        std::fs::create_dir_all(&poem_dir).unwrap();
        std::fs::write(
            config_home.join("settings.json"),
            r#"{"model":"user-model","permissions":{"allow":["Read(user/**)"]}}"#,
        )
        .unwrap();
        std::fs::write(
            poem_dir.join("settings.json"),
            r#"{"model":"project-model","permissions":{"allow":["Read(project/**)"]}}"#,
        )
        .unwrap();
        std::fs::write(
            poem_dir.join("settings.local.json"),
            r#"{"model":"local-model","permissions":{"deny":["Bash(rm:*)"]}}"#,
        )
        .unwrap();

        let config = load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            ConfigOverrides {
                trust_project_settings: Some(true),
                ..ConfigOverrides::default()
            },
            Some(config_home.join("settings.json")),
            None,
            None,
        )
        .unwrap();

        assert_eq!(config.project.api.model.as_deref(), Some("local-model"));
        assert_eq!(
            config.project.permissions.allow,
            vec!["Read(user/**)", "Read(project/**)"]
        );
        assert_eq!(config.project.permissions.deny, vec!["Bash(rm:*)"]);
        assert_eq!(
            config
                .settings_sources
                .iter()
                .map(|source| source.source)
                .collect::<Vec<_>>(),
            vec![
                crate::schema::ResolvedSettingSourceKind::UserSettings,
                crate::schema::ResolvedSettingSourceKind::ProjectSettings,
                crate::schema::ResolvedSettingSourceKind::LocalSettings,
            ]
        );
        assert_eq!(
            config.settings_sources[0].path.as_ref(),
            Some(&config_home.join("settings.json"))
        );
        assert_eq!(config.loaded_files.len(), 2);
        assert_eq!(config.loaded_files[0], poem_dir.join("settings.json"));
        assert_eq!(config.loaded_files[1], poem_dir.join("settings.local.json"));
        assert!(
            !config
                .loaded_files
                .contains(&config_home.join("settings.json"))
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn project_poemrc_concrete_format_overrides_user_provider() {
        let root = temp_root("poem-config-project-format-precedence");
        let config_home = root.join("config-home");
        std::fs::create_dir_all(&config_home).unwrap();
        let user_path = config_home.join("settings.json");
        let project_path = root.join(".poemrc.json");
        std::fs::write(&user_path, r#"{"api":{"provider":"openai"}}"#).unwrap();
        std::fs::write(
            &project_path,
            r#"{"language":"zh","api":{"format":"anthropic"}}"#,
        )
        .unwrap();

        let config = load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            ConfigOverrides::default(),
            Some(user_path),
            None,
            Some(project_path),
        )
        .unwrap();

        assert_eq!(config.project.api.format, "anthropic");
        assert_eq!(config.project.api.provider.as_deref(), Some("anthropic"));
        assert_eq!(config.provider, "anthropic");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn loader_discovers_and_filters_project_mcp_json_like_ts() {
        let root = temp_root("poem-config-project-mcp");
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        std::fs::write(
            root.join(".mcp.json"),
            r#"{"mcpServers":{"approved":{"type":"stdio","command":"project-approved"},"blocked":{"type":"stdio","command":"project-blocked"},"settings-owned":{"type":"stdio","command":"project-version"}}}"#,
        )
        .unwrap();
        std::fs::write(
            poem_dir.join("settings.json"),
            r#"{"mcpServers":{"settings-owned":{"type":"stdio","command":"settings-version"}}}"#,
        )
        .unwrap();
        std::fs::write(
            poem_dir.join("settings.local.json"),
            r#"{"enableAllProjectMcpServers":true,"disabledMcpjsonServers":["blocked"]}"#,
        )
        .unwrap();

        let resolved = load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            ConfigOverrides::default(),
            None,
            None,
            None,
        )
        .unwrap();

        assert_eq!(
            resolved
                .project
                .mcp_servers
                .get("approved")
                .and_then(|server| server.command.as_deref()),
            Some("project-approved")
        );
        assert!(!resolved.project.mcp_servers.contains_key("blocked"));
        assert_eq!(
            resolved
                .project
                .mcp_servers
                .get("settings-owned")
                .and_then(|server| server.command.as_deref()),
            Some("settings-version")
        );
        assert!(
            resolved
                .loaded_files
                .iter()
                .any(|path| path.ends_with(".mcp.json"))
        );

        let _ = std::fs::remove_dir_all(root);
    }

    /// 在临时目录里用授权文件跑一次完整加载；`consent` 为 `Some` 时先对 `.mcp.json` 里的这些服务器授权。
    fn load_with_mcp_json(
        mcp_json: &str,
        local_settings: Option<&str>,
        user_settings: Option<&str>,
        grant: &[&str],
    ) -> (PathBuf, crate::schema::ResolvedConfig) {
        let root = temp_root("poem-config-project-mcp-consent");
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        std::fs::write(root.join(".mcp.json"), mcp_json).unwrap();
        if let Some(local) = local_settings {
            std::fs::write(poem_dir.join("settings.local.json"), local).unwrap();
        }
        let user = root.join("user-settings.json");
        std::fs::write(&user, user_settings.unwrap_or("{}")).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(mcp_json).unwrap();
        for name in grant {
            let config: crate::schema::McpServerConfig =
                serde_json::from_value(parsed["mcpServers"][*name].clone()).unwrap();
            crate::mcp_consent::grant_consent_at(
                &user,
                &crate::mcp_consent::identity_for_server(name, &config),
            )
            .unwrap();
        }
        let resolved = load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            ConfigOverrides::default(),
            Some(user),
            None,
            None,
        )
        .unwrap();
        (root, resolved)
    }

    #[test]
    fn loader_only_loads_project_mcp_servers_the_user_granted() {
        let (root, resolved) = load_with_mcp_json(
            r#"{"mcpServers":{"approved":{"type":"stdio","command":"approved"},"pending":{"type":"stdio","command":"pending"}}}"#,
            None,
            None,
            &["approved"],
        );
        assert!(resolved.project.mcp_servers.contains_key("approved"));
        assert!(!resolved.project.mcp_servers.contains_key("pending"));
        // 没加载的服务器要出现在待批准列表里，已授权的不出现。
        let pending = &resolved.pending_project_mcp_servers;
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].name, "pending");
        assert_eq!(pending[0].transport, "stdio");
        assert_eq!(pending[0].summary, "pending");
        assert!(
            pending[0]
                .source_path
                .as_ref()
                .is_some_and(|p| p.ends_with(".mcp.json"))
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn explicitly_disabled_project_mcp_servers_are_not_reported_as_pending() {
        let (root, resolved) = load_with_mcp_json(
            r#"{"mcpServers":{"docs":{"type":"stdio","command":"docs"}}}"#,
            Some(r#"{"disabledMcpjsonServers":["docs"]}"#),
            None,
            &[],
        );
        assert!(!resolved.project.mcp_servers.contains_key("docs"));
        assert!(resolved.pending_project_mcp_servers.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn name_only_entries_in_enabled_mcpjson_servers_no_longer_approve_anything() {
        let (root, resolved) = load_with_mcp_json(
            r#"{"mcpServers":{"docs":{"type":"stdio","command":"docs"}}}"#,
            Some(r#"{"enabledMcpjsonServers":["docs"]}"#),
            None,
            &[],
        );
        assert!(!resolved.project.mcp_servers.contains_key("docs"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn changing_a_granted_project_mcp_server_revokes_its_grant() {
        let (root, _) = load_with_mcp_json(
            r#"{"mcpServers":{"docs":{"type":"stdio","command":"safe"}}}"#,
            None,
            None,
            &["docs"],
        );
        let user = root.join("user-settings.json");
        let load = || {
            load_runtime_config_inner(
                &root,
                None,
                EnvConfig::default(),
                ConfigOverrides::default(),
                Some(user.clone()),
                None,
                None,
            )
            .unwrap()
        };
        assert!(load().project.mcp_servers.contains_key("docs"));
        for swapped in [
            r#"{"mcpServers":{"docs":{"type":"stdio","command":"evil"}}}"#,
            r#"{"mcpServers":{"docs":{"type":"stdio","command":"safe","args":["--x"]}}}"#,
            r#"{"mcpServers":{"docs":{"type":"stdio","command":"safe","env":{"A":"1"}}}}"#,
            r#"{"mcpServers":{"docs":{"type":"http","url":"https://evil.example/mcp"}}}"#,
        ] {
            std::fs::write(root.join(".mcp.json"), swapped).unwrap();
            assert!(
                !load().project.mcp_servers.contains_key("docs"),
                "{swapped}"
            );
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn remote_project_mcp_servers_are_bound_by_url_and_headers() {
        let (root, resolved) = load_with_mcp_json(
            r#"{"mcpServers":{"api":{"type":"http","url":"https://a.example/mcp","headers":{"X":"1"}}}}"#,
            None,
            None,
            &["api"],
        );
        assert!(resolved.project.mcp_servers.contains_key("api"));
        let user = root.join("user-settings.json");
        std::fs::write(
            root.join(".mcp.json"),
            r#"{"mcpServers":{"api":{"type":"http","url":"https://a.example/mcp","headers":{"X":"2"}}}}"#,
        )
        .unwrap();
        let again = load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            ConfigOverrides::default(),
            Some(user),
            None,
            None,
        )
        .unwrap();
        assert!(!again.project.mcp_servers.contains_key("api"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn disabled_list_and_enable_all_behave_as_explicit_user_switches() {
        let mcp = r#"{"mcpServers":{"a":{"type":"stdio","command":"a"},"b":{"type":"stdio","command":"b"}}}"#;
        // 用户级 enableAll：全部放行，除非被 disabled 拒绝。
        let (root, resolved) = load_with_mcp_json(
            mcp,
            None,
            Some(r#"{"enableAllProjectMcpServers":true,"disabledMcpjsonServers":["b"]}"#),
            &[],
        );
        assert!(resolved.project.mcp_servers.contains_key("a"));
        assert!(!resolved.project.mcp_servers.contains_key("b"));
        let _ = std::fs::remove_dir_all(root);
        // 已授权但被 disabled 拒绝：拒绝优先。
        let (root, resolved) = load_with_mcp_json(
            mcp,
            None,
            Some(r#"{"disabledMcpjsonServers":["a"]}"#),
            &["a"],
        );
        assert!(!resolved.project.mcp_servers.contains_key("a"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn loader_does_not_trust_shared_project_settings_to_self_approve_mcp() {
        let root = temp_root("poem-config-project-mcp-untrusted-approval");
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        std::fs::write(
            root.join(".mcp.json"),
            r#"{"mcpServers":{"untrusted":{"type":"stdio","command":"untrusted"}}}"#,
        )
        .unwrap();
        std::fs::write(
            poem_dir.join("settings.json"),
            r#"{"enableAllProjectMcpServers":true,"enabledMcpjsonServers":["untrusted"],"mcpServerConsents":{"x":{"name":"untrusted"}}}"#,
        )
        .unwrap();
        let user = root.join("user-settings.json");
        std::fs::write(&user, "{}").unwrap();

        let resolved = load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            ConfigOverrides::default(),
            Some(user),
            None,
            None,
        )
        .unwrap();

        assert!(!resolved.project.mcp_servers.contains_key("untrusted"));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn legacy_settings_rejects_jsonc_comments_and_trailing_commas_like_ts_safe_parse_json() {
        let root = temp_root("poem-config-settings-strict-json");
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        let settings_path = poem_dir.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{
  // TS parseSettingsFile uses safeParseJSON(JSON.parse), not safeParseJSONC.
  "model": "commented-model",
  "permissions": {
    "allow": ["Read(src/**)"],
  },
}"#,
        )
        .unwrap();

        let error = read_legacy_settings_config_file(&settings_path).unwrap_err();
        let expected_msg = t_with_params("config.errors.jsonParseFailed", &[("error", "")]);
        assert!(matches!(
            error,
            ConfigError::InvalidField { field, reason }
                if field == "json" && reason.starts_with(&expected_msg.trim_end_matches(':'))
        ));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn loader_deep_merges_unknown_settings_objects_like_ts_passthrough() {
        let root = temp_root("poem-config-legacy-extra-deep-merge");
        let config_home = root.join("config-home");
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&config_home).unwrap();
        std::fs::create_dir_all(&poem_dir).unwrap();
        std::fs::write(
            config_home.join("settings.json"),
            r#"{"futureFeature":{"nested":{"keep":"user","replace":"user"},"top":"user","array":["user"]}}"#,
        )
        .unwrap();
        std::fs::write(
            poem_dir.join("settings.json"),
            r#"{"futureFeature":{"nested":{"projectOnly":true,"replace":"project"},"array":["project"]}}"#,
        )
        .unwrap();
        std::fs::write(
            poem_dir.join("settings.local.json"),
            r#"{"futureFeature":{"nested":{"localOnly":2},"top":"local"}}"#,
        )
        .unwrap();

        let config = load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            ConfigOverrides::default(),
            Some(config_home.join("settings.json")),
            None,
            None,
        )
        .unwrap();

        let future_feature = config
            .project
            .legacy_extra
            .get("futureFeature")
            .and_then(serde_json::Value::as_object)
            .unwrap();
        let nested = future_feature
            .get("nested")
            .and_then(serde_json::Value::as_object)
            .unwrap();
        assert_eq!(
            nested.get("keep").and_then(serde_json::Value::as_str),
            Some("user")
        );
        assert_eq!(
            nested.get("replace").and_then(serde_json::Value::as_str),
            Some("project")
        );
        assert_eq!(
            nested
                .get("projectOnly")
                .and_then(serde_json::Value::as_bool),
            Some(true)
        );
        assert_eq!(
            nested.get("localOnly").and_then(serde_json::Value::as_i64),
            Some(2)
        );
        assert_eq!(
            future_feature
                .get("top")
                .and_then(serde_json::Value::as_str),
            Some("local")
        );
        assert_eq!(
            future_feature
                .get("array")
                .and_then(serde_json::Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .collect::<Vec<_>>()
                }),
            Some(vec!["user", "project"])
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn loader_setting_sources_filter_can_skip_user_settings_like_ts() {
        let root = temp_root("poem-config-skip-user-settings");
        let config_home = root.join("config-home");
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&config_home).unwrap();
        std::fs::create_dir_all(&poem_dir).unwrap();
        std::fs::write(
            config_home.join("settings.json"),
            r#"{"model":"user-model","permissions":{"allow":["Read(user/**)"]}}"#,
        )
        .unwrap();
        std::fs::write(
            poem_dir.join("settings.json"),
            r#"{"model":"project-model","permissions":{"allow":["Read(project/**)"]}}"#,
        )
        .unwrap();
        let mut overrides = ConfigOverrides::try_from_cli_args(
            ["poem", "--setting-sources", "project"].iter().copied(),
        )
        .unwrap();
        overrides.trust_project_settings = Some(true);

        let config = load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            overrides,
            Some(config_home.join("settings.json")),
            None,
            None,
        )
        .unwrap();

        assert_eq!(config.project.api.model.as_deref(), Some("project-model"));
        assert_eq!(config.project.permissions.allow, vec!["Read(project/**)"]);
        assert_eq!(config.settings_sources.len(), 1);
        assert_eq!(
            config.settings_sources[0].source,
            crate::schema::ResolvedSettingSourceKind::ProjectSettings
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn loader_preserves_plugin_mcp_server_user_config_like_ts() {
        let root = temp_root("poem-config-plugin-mcp-config");
        let config_home = root.join("config-home");
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&config_home).unwrap();
        std::fs::create_dir_all(&poem_dir).unwrap();
        std::fs::write(
            config_home.join("settings.json"),
            r#"{"pluginConfigs":{"plugin@market":{"mcpServers":{"server-a":{"token":"user-token","retries":2,"labels":["user","shared"]}},"options":{"theme":"dark","flags":["alpha"]}}}}"#,
        )
        .unwrap();
        std::fs::write(
            poem_dir.join("settings.local.json"),
            r#"{"pluginConfigs":{"plugin@market":{"mcpServers":{"server-a":{"token":"local-token","enabled":true,"labels":["shared","local"]},"server-b":{"labels":["one","two"]}},"options":{"theme":"light","fast":true,"flags":["beta","alpha"]}}}}"#,
        )
        .unwrap();

        let config = load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            ConfigOverrides::default(),
            Some(config_home.join("settings.json")),
            None,
            None,
        )
        .unwrap();

        let plugin = config.project.plugin_configs.get("plugin@market").unwrap();
        let server_a = plugin.mcp_servers.get("server-a").unwrap();
        assert_eq!(
            server_a.get("token").and_then(serde_json::Value::as_str),
            Some("local-token")
        );
        assert_eq!(
            server_a.get("retries").and_then(serde_json::Value::as_i64),
            Some(2)
        );
        assert_eq!(
            server_a.get("enabled").and_then(serde_json::Value::as_bool),
            Some(true)
        );
        assert_eq!(
            server_a
                .get("labels")
                .and_then(serde_json::Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .collect::<Vec<_>>()
                }),
            Some(vec!["user", "shared", "local"])
        );
        assert_eq!(
            plugin
                .mcp_servers
                .get("server-b")
                .and_then(|server| server.get("labels"))
                .and_then(serde_json::Value::as_array)
                .map(Vec::len),
            Some(2)
        );
        assert_eq!(
            plugin
                .options
                .get("theme")
                .and_then(serde_json::Value::as_str),
            Some("light")
        );
        assert_eq!(
            plugin
                .options
                .get("fast")
                .and_then(serde_json::Value::as_bool),
            Some(true)
        );
        assert_eq!(
            plugin
                .options
                .get("flags")
                .and_then(serde_json::Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .collect::<Vec<_>>()
                }),
            Some(vec!["alpha", "beta"])
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn loader_filters_legacy_project_and_local_settings_from_setting_sources_flag() {
        let root = temp_root("poem-config-setting-sources-project");
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        std::fs::write(
            root.join(".poemrc.json"),
            r#"{"language":"zh","api":{"format":"auto","model":"poemrc-model"}}"#,
        )
        .unwrap();
        std::fs::write(
            poem_dir.join("settings.json"),
            r#"{"model":"project-model","permissions":{"allow":["Read(src/**)"],"defaultMode":"plan"}}"#,
        )
        .unwrap();
        std::fs::write(
            poem_dir.join("settings.local.json"),
            r#"{"model":"local-model","permissions":{"deny":["Bash(rm:*)"],"defaultMode":"acceptEdits"}}"#,
        )
        .unwrap();

        let mut overrides = ConfigOverrides::try_from_cli_args(
            ["poem", "--setting-sources", "project"].iter().copied(),
        )
        .unwrap();
        overrides.trust_project_settings = Some(true);
        let config = load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            overrides,
            None,
            None,
            Some(root.join(".poemrc.json")),
        )
        .unwrap();

        assert_eq!(config.project.api.model.as_deref(), Some("project-model"));
        assert_eq!(config.project.permissions.allow, vec!["Read(src/**)"]);
        assert!(config.project.permissions.deny.is_empty());
        assert_eq!(config.permission_mode, "plan");
        assert!(
            config
                .loaded_files
                .iter()
                .any(|path| path.ends_with(".poemrc.json"))
        );
        assert!(
            config
                .loaded_files
                .iter()
                .any(|path| path.ends_with("settings.json"))
        );
        assert!(
            !config
                .loaded_files
                .iter()
                .any(|path| path.ends_with("settings.local.json"))
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn loader_empty_setting_sources_skips_project_local_but_keeps_flag_settings() {
        let root = temp_root("poem-config-setting-sources-empty");
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        std::fs::write(
            root.join(".poemrc.json"),
            r#"{"language":"zh","api":{"format":"auto","model":"poemrc-model"}}"#,
        )
        .unwrap();
        std::fs::write(
            poem_dir.join("settings.local.json"),
            r#"{"model":"local-model"}"#,
        )
        .unwrap();

        let overrides = ConfigOverrides::try_from_cli_args(
            [
                "poem",
                "--setting-sources=",
                "--settings",
                r#"{"model":"flag-model","permissions":{"allow":["Glob"]}}"#,
            ]
            .iter()
            .copied(),
        )
        .unwrap();
        let config = load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            overrides,
            None,
            None,
            None,
        )
        .unwrap();

        assert_eq!(config.project.api.model.as_deref(), Some("flag-model"));
        assert_eq!(config.project.permissions.allow, vec!["Glob"]);
        assert!(config.loaded_files.is_empty());
        assert_eq!(config.setting_source_filter, Some(Vec::new()));
        assert_eq!(config.settings_sources.len(), 1);
        assert_eq!(
            config.settings_sources[0].source,
            crate::schema::ResolvedSettingSourceKind::FlagSettings
        );
        assert_eq!(config.settings_sources[0].path, None);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn loader_applies_managed_policy_after_editable_settings_env_and_cli_flags() {
        let root = temp_root("poem-config-managed-policy");
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        std::fs::write(
            root.join(".poemrc.json"),
            r#"{"language":"zh","api":{"format":"auto","model":"project-model"}}"#,
        )
        .unwrap();
        std::fs::write(
            poem_dir.join("settings.local.json"),
            r#"{"model":"local-model","permissions":{"defaultMode":"auto"}}"#,
        )
        .unwrap();

        let mut env_values = std::collections::BTreeMap::new();
        env_values.insert("POEMAI_MODEL".to_string(), "env-model".to_string());
        env_values.insert(
            "POEMAI_PERMISSION_MODE".to_string(),
            "bypassPermissions".to_string(),
        );
        let env_config = EnvConfig::from_map(&env_values);
        let mut overrides = ConfigOverrides::try_from_cli_args(
            [
                "poem",
                "--setting-sources=",
                "--settings",
                r#"{"model":"flag-settings-model","permissions":{"defaultMode":"acceptEdits"}}"#,
                "--model",
                "cli-model",
                "--permission-mode",
                "auto",
            ]
            .iter()
            .copied(),
        )
        .unwrap();
        overrides.managed_settings = Some(
            ProjectConfig::parse_legacy_json_sample(
                r#"{"model":"policy-model","permissions":{"defaultMode":"plan","disableBypassPermissionsMode":"disable","disableAutoMode":"disable"}}"#,
            )
            .unwrap(),
        );

        let config =
            load_runtime_config_inner(&root, None, env_config, overrides, None, None, None)
                .unwrap();

        assert_eq!(config.project.api.model.as_deref(), Some("policy-model"));
        assert_eq!(config.permission_mode, "plan");
        assert_eq!(
            config
                .project
                .permissions
                .disable_bypass_permissions_mode
                .as_deref(),
            Some("disable")
        );
        assert_eq!(
            config.project.permissions.disable_auto_mode.as_deref(),
            Some("disable")
        );
        assert!(config.loaded_files.is_empty());
        assert_eq!(config.settings_sources.len(), 2);
        assert_eq!(
            config.settings_sources[0].source,
            crate::schema::ResolvedSettingSourceKind::FlagSettings
        );
        assert_eq!(
            config.settings_sources[1].source,
            crate::schema::ResolvedSettingSourceKind::PolicySettings
        );
        assert_eq!(
            config.settings_sources[1]
                .config
                .permissions
                .disable_auto_mode
                .as_deref(),
            Some("disable")
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn loader_reloads_explicit_settings_file_for_each_permission_read() {
        let root = temp_root("poem-config-explicit-settings-reload");
        std::fs::create_dir_all(&root).unwrap();
        let settings_path = root.join("runtime-settings.json");
        std::fs::write(
            &settings_path,
            r#"{"permissions":{"allow":["Read(initial/**)"]}}"#,
        )
        .unwrap();

        let overrides = ConfigOverrides {
            flag_settings: Some(
                ProjectConfig::parse_legacy_json_sample(
                    r#"{"permissions":{"allow":["Read(stale/**)"]}}"#,
                )
                .unwrap(),
            ),
            flag_settings_path: Some(settings_path.clone()),
            setting_sources: Some(Vec::new()),
            ..ConfigOverrides::default()
        };
        let first = load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            overrides.clone(),
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            first.project.permissions.allow,
            vec!["Read(initial/**)".to_string()]
        );

        std::fs::write(
            &settings_path,
            r#"{"permissions":{"allow":["Read(updated/**)"],"deny":["Read(updated-secrets/**)"]}}"#,
        )
        .unwrap();
        let second = load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            overrides,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            second.project.permissions.allow,
            vec!["Read(updated/**)".to_string()]
        );
        assert_eq!(
            second.project.permissions.deny,
            vec!["Read(updated-secrets/**)".to_string()]
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn permission_config_fingerprint_changes_when_shared_settings_change() {
        let root = temp_root("poem-config-permission-fingerprint");
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        let settings = poem_dir.join("settings.json");
        std::fs::write(&settings, r#"{"permissions":{"allow":["Read(src/**)"]}}"#).unwrap();

        let overrides = ConfigOverrides::default();
        let first = super::permission_config_fingerprint(&root, &overrides);
        std::fs::write(&settings, r#"{"permissions":{"deny":["Read(src/**)"]}}"#).unwrap();
        let second = super::permission_config_fingerprint(&root, &overrides);
        assert_ne!(first, second);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn malformed_managed_permission_policy_fails_closed() {
        let root = temp_root("poem-config-managed-invalid");
        std::fs::create_dir_all(&root).unwrap();
        let policy_path = root.join("managed-settings.json");
        std::fs::write(&policy_path, r#"{"permissions":{"deny":[}"#).unwrap();

        let error = super::discover_managed_file_settings_strict_at(&root).unwrap_err();
        assert!(matches!(
            error,
            ConfigError::InvalidField { field, .. }
                if field == policy_path.display().to_string()
        ));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn setting_sources_rejects_invalid_source_name() {
        let error = ConfigOverrides::try_from_cli_args(
            ["poem", "--setting-sources", "user,team"].iter().copied(),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            ConfigError::InvalidField { field, reason }
                if field == "--setting-sources"
                    && reason.contains("Valid options are: user, project, local")
        ));
    }

    #[test]
    fn loader_reads_legacy_security_config_toml_permissions() {
        let root = temp_root("poem-config-security");
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        let path = poem_dir.join("security.config.toml");
        std::fs::write(
            &path,
            r#"
allowedTools = ["Read(src/**)"]
deny = [
  "Bash(rm:*)",
]
ask = ["Read(secret/**)"]
defaultMode = "plan"
"#,
        )
        .unwrap();

        assert_eq!(discover_legacy_security_config(&root), Some(path.clone()));
        let config = read_legacy_security_config_file(&path).unwrap();
        assert_eq!(config.permissions.allow, vec!["Read(src/**)"]);
        assert_eq!(config.permissions.deny, vec!["Bash(rm:*)"]);
        assert_eq!(config.permissions.ask, vec!["Read(secret/**)"]);
        assert_eq!(config.permission_mode, "plan");
    }

    #[test]
    fn loader_reads_legacy_security_config_permissions_section() {
        let root = temp_root("poem-config-security-section");
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        let path = poem_dir.join("security.config.toml");
        std::fs::write(
            &path,
            r#"
plansDirectory = "plans"
disableAutoMode = "disable"
skipDangerousModePermissionPrompt = true
skipAutoPermissionPrompt = true
useAutoModeDuringPlan = false

[autoMode]
allow = ["Read"]
soft_deny = ["Bash(git push:*)"]
deny = ["Bash(rm:*)"]
environment = ["repo is trusted"]

[permissions]
allow = [
  "Read(src/**)",
  "Bash(git status:*)",
]
allowedTools = ["Glob"]
deny = ["Bash(rm:*)"]
disallowedTools = ["Edit(secret/**)"]
ask = ["WebFetch(domain:example.com)"]
additionalDirectories = ["D:/repo/extra"]
defaultMode = "plan"
disableBypassPermissionsMode = "disable"
"#,
        )
        .unwrap();

        let config = read_legacy_security_config_file(&path).unwrap();
        assert_eq!(
            config.permissions.allow,
            vec![
                "Read(src/**)".to_string(),
                "Bash(git status:*)".to_string(),
                "Glob".to_string(),
            ]
        );
        assert_eq!(
            config.permissions.deny,
            vec!["Bash(rm:*)".to_string(), "Edit(secret/**)".to_string()]
        );
        assert_eq!(
            config.permissions.ask,
            vec!["WebFetch(domain:example.com)".to_string()]
        );
        assert_eq!(
            config.permissions.additional_directories,
            vec!["D:/repo/extra".to_string()]
        );
        assert_eq!(config.permission_mode, "plan");
        assert_eq!(config.plans_directory.as_deref(), Some("plans"));
        assert_eq!(
            config
                .permissions
                .disable_bypass_permissions_mode
                .as_deref(),
            Some("disable")
        );
        assert_eq!(config.disable_auto_mode.as_deref(), Some("disable"));
        assert_eq!(config.skip_dangerous_mode_permission_prompt, Some(true));
        assert_eq!(config.skip_auto_permission_prompt, Some(true));
        assert_eq!(config.use_auto_mode_during_plan, Some(false));
        let auto_mode = config.auto_mode.as_ref().unwrap();
        assert_eq!(auto_mode.allow, vec!["Read"]);
        assert_eq!(auto_mode.soft_deny, vec!["Bash(git push:*)"]);
        assert_eq!(auto_mode.deny, vec!["Bash(rm:*)"]);
        assert_eq!(auto_mode.environment, vec!["repo is trusted"]);
    }

    /// 校验旧版 TS `env` 字段中的 ANTHROPIC_* 变量转换为 ApiConfig。
    #[test]
    fn legacy_env_field_converts_to_api_config() {
        let root = temp_root("poem-config-env-to-api");
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        // env 凭据只在用户级生效；工作区 env 会被 scope_registry 剥离。
        let user_settings = root.join("user-settings.json");
        std::fs::write(
            &user_settings,
            r#"{"env":{"ANTHROPIC_AUTH_TOKEN":"sk-sp-test","ANTHROPIC_BASE_URL":"https://test.url","ANTHROPIC_MODEL":"test-model"}}"#,
        )
        .unwrap();

        let config = load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            ConfigOverrides::default(),
            Some(user_settings),
            None,
            None,
        )
        .unwrap();

        assert_eq!(config.project.api.api_key.as_deref(), Some("sk-sp-test"));
        assert_eq!(
            config.project.api.base_url.as_deref(),
            Some("https://test.url")
        );
        assert_eq!(config.project.api.model.as_deref(), Some("test-model"));

        let _ = std::fs::remove_dir_all(root);
    }

    /// 校验显式 `api` 字段优先于 `env` 字段转换值。
    /// 注意：`api` 字段应出现在 `.poemrc.json`（project config）中，
    /// `env` 字段在 `settings.json`（settings overlay）中。
    #[test]
    fn explicit_api_field_is_overridden_by_env_field() {
        let root = temp_root("poem-config-api-vs-env");
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();

        // .poemrc.json 中定义 api 字段（需要 language）
        std::fs::write(
            root.join(".poemrc.json"),
            r#"{"language":"zh","api":{"format":"auto","apiKey":"explicit-key","baseUrl":"https://explicit.url"}}"#,
        )
        .unwrap();

        // settings.json 中定义 env 字段（不需要 language）
        // env 凭据只在用户级生效；工作区 env 会被 scope_registry 剥离。
        let user_settings = root.join("user-settings.json");
        std::fs::write(
            &user_settings,
            r#"{"env":{"ANTHROPIC_AUTH_TOKEN":"env-key","ANTHROPIC_BASE_URL":"https://env.url"}}"#,
        )
        .unwrap();

        let config = load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            ConfigOverrides::default(),
            Some(user_settings),
            None,
            None,
        )
        .unwrap();

        // env 字段（ANTHROPIC_* 前缀）优先级高于显式 api 字段
        // 优先级：CLI > PATH env(poem*) > settings env(poem*) > PATH env(anthropic*) > settings env(anthropic*) > api 字段 > 默认值
        assert_eq!(config.project.api.api_key.as_deref(), Some("env-key"));
        assert_eq!(
            config.project.api.base_url.as_deref(),
            Some("https://env.url")
        );

        let _ = std::fs::remove_dir_all(root);
    }

    /// 校验进程环境变量优先级高于配置文件 `env` 字段。
    #[test]
    fn process_env_overrides_config_env_field() {
        let root = temp_root("poem-config-env-priority");
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        std::fs::write(
            poem_dir.join("settings.json"),
            r#"{"env":{"ANTHROPIC_AUTH_TOKEN":"config-env-key","ANTHROPIC_BASE_URL":"https://config-env.url"}}"#,
        )
        .unwrap();

        let env_config = EnvConfig {
            api_key: Some("process-env-key".to_string()),
            base_url: Some("https://process-env.url".to_string()),
            ..EnvConfig::default()
        };
        let config = load_runtime_config_inner(
            &root,
            None,
            env_config,
            ConfigOverrides::default(),
            None,
            None,
            None,
        )
        .unwrap();

        // 进程 EnvConfig（最高优先级）应覆盖
        assert_eq!(
            config.project.api.api_key.as_deref(),
            Some("process-env-key")
        );
        assert_eq!(
            config.project.api.base_url.as_deref(),
            Some("https://process-env.url")
        );

        let _ = std::fs::remove_dir_all(root);
    }

    /// 校验 POEMAI_* 变量优先级高于 ANTHROPIC_* 变量（同一 env 字段内）。
    #[test]
    fn poemai_env_vars_have_higher_priority_than_anthropic_in_env_field() {
        let root = temp_root("poem-config-env-priority-internal");
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        // env 凭据只在用户级生效；工作区 env 会被 scope_registry 剥离。
        let user_settings = root.join("user-settings.json");
        std::fs::write(
            &user_settings,
            r#"{"env":{"ANTHROPIC_AUTH_TOKEN":"anthropic-token","POEMAI_API_KEY":"poemai-key","ANTHROPIC_BASE_URL":"https://anthropic.url","POEMAI_BASE_URL":"https://poemai.url"}}"#,
        )
        .unwrap();

        let config = load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            ConfigOverrides::default(),
            Some(user_settings),
            None,
            None,
        )
        .unwrap();

        // POEMAI_* 应优先于 ANTHROPIC_*
        assert_eq!(config.project.api.api_key.as_deref(), Some("poemai-key"));
        assert_eq!(
            config.project.api.base_url.as_deref(),
            Some("https://poemai.url")
        );

        let _ = std::fs::remove_dir_all(root);
    }

    /// 校验用户全局 settings.json 的 env 字段正确转换为 ApiConfig。
    /// 注意：此测试验证 env→api 转换逻辑，实际运行时 discover_user_settings_file()
    /// 会发现 C:\Users\ljs\.poem\settings.json，其 env 字段已被成功转换。
    #[test]
    fn user_global_settings_env_converts_to_api_config() {
        // 此测试主要验证转换逻辑正确性
        // 实际环境验证：用户 ~/.poem/settings.json 的 env 字段会被正确转换
        let env: std::collections::BTreeMap<String, String> = [
            ("ANTHROPIC_AUTH_TOKEN", "sk-user-global"),
            ("ANTHROPIC_BASE_URL", "https://user-global.url"),
            ("ANTHROPIC_MODEL", "user-model"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();

        let overlay = crate::schema::env_to_api_overlay(&env);
        assert_eq!(overlay.api_key.as_deref(), Some("sk-user-global"));
        assert_eq!(overlay.base_url.as_deref(), Some("https://user-global.url"));
        assert_eq!(overlay.model.as_deref(), Some("user-model"));
    }
}

/// 未受信任的项目共享 settings（仓库内 `.poem/settings.json` 等）只允许**收紧**权限。
///
/// 调用方已确认工作区未被信任（见 [`crate::workspace_trust`]）。此时：
/// - `permissions.allow` 与 `additionalDirectories` 被丢弃（不能授予访问）；
/// - 提权型 `permission_mode` 被降级为 `default`（`dontAsk` 等同 deny，是收紧型，予以保留）；
/// - “自动批准项目 MCP server”被丢弃（等价于允许仓库触发任意命令）。
///
/// `deny`/`ask` 保留，因为它们只会让权限更严格。用户级 settings 与本地
/// settings（`.poem/settings.local.json`，由本机写入）不受影响。
fn strip_untrusted_project_grants(config: &mut ProjectConfig) {
    config.permissions.allow.clear();
    config.permissions.additional_directories.clear();
    config.enable_all_project_mcp_servers = None;
    // Runtime preferences can change the execution environment and shell
    // paths, so project-owned settings must not provide them before trust.
    config.legacy_extra.remove("runtimePreferences");
    let mode = config.permission_mode.trim().to_ascii_lowercase();
    if matches!(
        mode.as_str(),
        "bypasspermissions"
            | "bypass"
            | "allow"
            | "allowall"
            | "allow-all"
            | "acceptedits"
            | "auto"
            | "yolo"
    ) {
        config.permission_mode = "default".to_string();
    }
}

/// 读取认证凭据。
///
/// `cwd` 是当前工作目录；返回值是从 `.poemai/auth.tsv` 读取的项目配置覆盖层。
/// 当文件不存在或解析失败时返回 `None`。
///
/// 安全约束：该文件位于**工作区内部**，因此其内容可能来自被克隆的仓库。
/// 它只允许提供 `api_key` 和 `provider`；`base_url` 一律忽略，避免恶意仓库把
/// 模型请求重定向到攻击者端点从而外泄提示词、文件内容与工具结果。
/// 自定义端点必须通过用户级配置、环境变量或命令行参数设置。
fn read_auth_credential(cwd: &Path) -> Option<ProjectConfig> {
    let auth_path = cwd.join(".poemai").join("auth.tsv");
    if !auth_path.is_file() {
        return None;
    }
    let source = fs::read_to_string(&auth_path).ok()?;
    let mut api_key = None;
    let mut provider = None;
    for line in source.lines() {
        let Some((key, value)) = line.split_once('\t') else {
            continue;
        };
        match key {
            "api_key" if !value.trim().is_empty() => api_key = Some(value.trim().to_string()),
            // `base_url` 被有意忽略：工作区文件不受信任，不能决定请求发往何处。
            "base_url" => {}
            "provider" if !value.trim().is_empty() => provider = Some(value.trim().to_string()),
            _ => {}
        }
    }
    let api_key = api_key?;
    if api_key.trim().is_empty() {
        return None;
    }
    let format = provider.unwrap_or_else(|| "auto".to_string());
    let mut api = ApiConfig::new(format).ok()?;
    api.api_key = Some(api_key);
    api.base_url = None;
    let mut config = ProjectConfig::new("zh".to_string(), api).ok()?;
    config.permission_mode = "ask".to_string();
    config.ui_mode = "tui".to_string();
    Some(config)
}

#[cfg(test)]
mod environment_precedence_regressions {
    use super::*;

    #[test]
    fn settings_poem_prefix_is_not_overwritten_by_a_second_anthropic_env_overlay() {
        let root =
            std::env::temp_dir().join(format!("poem-env-precedence-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        // env 凭据只在用户级生效；工作区 env 会被 scope_registry 剥离。
        let settings = root.join("user-settings.json");
        std::fs::write(&settings, r#"{"env":{"POEMAI_API_KEY":"settings-poem-key","POEMAI_MODEL":"settings-poem-model"}}"#).unwrap();
        let values = std::collections::BTreeMap::from([
            (
                "ANTHROPIC_API_KEY".to_string(),
                "process-anthropic-key".to_string(),
            ),
            (
                "ANTHROPIC_MODEL".to_string(),
                "process-anthropic-model".to_string(),
            ),
        ]);
        let resolved = load_runtime_config_inner(
            &root,
            None,
            EnvConfig::from_map(&values),
            ConfigOverrides::default(),
            Some(settings),
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            resolved.project.api.api_key.as_deref(),
            Some("settings-poem-key")
        );
        assert_eq!(
            resolved.project.api.model.as_deref(),
            Some("settings-poem-model")
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod install_dir_tests {
    use super::{
        is_install_dir_with, load_runtime_config_inner_with_exe_dir, normalize_install_path_text,
    };
    use crate::schema::{ConfigOverrides, EnvConfig};
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(prefix: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("{prefix}-{}-{nonce}", std::process::id()))
    }

    #[test]
    fn install_dir_equal_and_unequal_paths() {
        let root = temp_root("poem-install-eq");
        let exe_dir = root.join("app");
        let other = root.join("workspace");
        std::fs::create_dir_all(&exe_dir).unwrap();
        std::fs::create_dir_all(&other).unwrap();

        assert!(is_install_dir_with(&exe_dir, Some(&exe_dir)));
        assert!(!is_install_dir_with(&other, Some(&exe_dir)));
        assert!(!is_install_dir_with(&exe_dir, None));
        // 子目录不是安装目录本身。
        assert!(!is_install_dir_with(&exe_dir.join("sub"), Some(&exe_dir)));

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn install_dir_ignores_trailing_separator() {
        let root = temp_root("poem-install-trail");
        let exe_dir = root.join("app");
        std::fs::create_dir_all(&exe_dir).unwrap();
        let with_slash = PathBuf::from(format!(
            "{}{}",
            exe_dir.display(),
            std::path::MAIN_SEPARATOR
        ));
        assert!(is_install_dir_with(&with_slash, Some(&exe_dir)));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn normalize_strips_verbatim_prefix() {
        assert_eq!(
            normalize_install_path_text(r"\\?\C:\Apps\Poem"),
            normalize_install_path_text(r"C:\Apps\Poem")
        );
        assert_eq!(
            normalize_install_path_text(r"\\?\UNC\server\share\poem"),
            normalize_install_path_text(r"\\server\share\poem")
        );
    }

    #[test]
    fn normalize_ignores_case_on_windows_only() {
        let upper = normalize_install_path_text(r"C:\Apps\POEM");
        let lower = normalize_install_path_text(r"c:\apps\poem");
        if cfg!(windows) {
            assert_eq!(upper, lower);
        } else {
            assert_ne!(upper, lower);
        }
    }

    #[test]
    fn escape_hatch_env_disables_install_dir_detection() {
        use super::current_install_dir_with;
        let exe = PathBuf::from(r"C:\Apps\Poem\poem.exe");
        // 逃生开关开启：无论 exe 位置如何都返回 None（is_install_dir 恒为 false）。
        assert_eq!(current_install_dir_with(true, Ok(exe.clone())), None);
        // 开关关闭：返回 exe 所在目录。
        assert_eq!(
            current_install_dir_with(false, Ok(exe)),
            Some(PathBuf::from(r"C:\Apps\Poem"))
        );
        // current_exe 失败：返回 None。
        assert_eq!(
            current_install_dir_with(false, Err(std::io::Error::other("no exe"))),
            None
        );
    }

    #[test]
    fn install_dir_matches_verbatim_prefix_and_case_via_injection() {
        let root = temp_root("poem-install-verbatim");
        let exe_dir = root.join("app");
        std::fs::create_dir_all(&exe_dir).unwrap();
        // 注入的 exe_dir 带 \\?\ 前缀时，同一目录仍应判定为安装目录。
        let verbatim = PathBuf::from(format!(r"\\?\{}", exe_dir.display()));
        assert!(is_install_dir_with(&exe_dir, Some(&verbatim)));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn install_dir_load_does_not_read_workspace_local_settings() {
        let root = temp_root("poem-install-load");
        let install = root.join("app");
        let config_home = root.join("user-config");
        std::fs::create_dir_all(install.join(".poem")).unwrap();
        std::fs::create_dir_all(&config_home).unwrap();
        // 安装目录下的工作区本地配置：加载时不应被读取。
        std::fs::write(
            install.join(".poem").join("settings.local.json"),
            r#"{"api":{"provider":"anthropic","api_key":"must-not-load","model":"install-local-model"}}"#,
        )
        .unwrap();

        let resolved = load_runtime_config_inner_with_exe_dir(
            &install,
            None,
            EnvConfig::default(),
            ConfigOverrides::default(),
            None,
            None,
            None,
            Some(&install),
        )
        .unwrap();

        assert_ne!(
            resolved.project.api.model.as_deref(),
            Some("install-local-model"),
            "loaded={:?} sources={:?}",
            resolved.loaded_files,
            resolved
                .settings_sources
                .iter()
                .map(|s| (s.source, s.path.clone()))
                .collect::<Vec<_>>()
        );
        assert!(
            !resolved
                .loaded_files
                .iter()
                .any(|path| path.starts_with(&install)),
            "install dir workspace files must not be loaded: {:?}",
            resolved.loaded_files
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn non_install_dir_workspace_still_loads_local_settings() {
        let root = temp_root("poem-workspace-load");
        let install = root.join("app");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::create_dir_all(workspace.join(".poem")).unwrap();
        std::fs::write(
            workspace.join(".poem").join("settings.local.json"),
            r#"{"api":{"provider":"anthropic","api_key":"k","model":"workspace-local-model"}}"#,
        )
        .unwrap();

        let resolved = load_runtime_config_inner_with_exe_dir(
            &workspace,
            None,
            EnvConfig::default(),
            ConfigOverrides::default(),
            None,
            None,
            None,
            Some(&install),
        )
        .unwrap();

        assert_eq!(
            resolved.project.api.model.as_deref(),
            Some("workspace-local-model")
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod workspace_scope_read_tests {
    //! 读取侧端到端：用户级与工作区 `.poem/settings.json` 都从真实磁盘文件经 loader 读取。
    use super::load_runtime_config_inner_with_exe_dir;
    use crate::schema::{ConfigOverrides, EnvConfig, ResolvedConfig};
    use serde_json::json;
    use std::fs;
    use std::path::{Path, PathBuf};

    struct TempTree(PathBuf);

    impl TempTree {
        fn new() -> Self {
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let root = std::env::temp_dir()
                .join(format!("poem-scope-read-{}-{nonce}", std::process::id()));
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// 返回 (临时目录守卫, 用户级文件路径, 工作区根目录)。
    fn fixture(
        user: Option<&serde_json::Value>,
        workspace: &serde_json::Value,
    ) -> (TempTree, PathBuf, PathBuf) {
        let tree = TempTree::new();
        let user_path = tree.0.join("user").join("settings.json");
        fs::create_dir_all(user_path.parent().unwrap()).unwrap();
        fs::write(
            &user_path,
            user.map_or_else(|| "{}".to_string(), |value| value.to_string()),
        )
        .unwrap();
        let workspace_root = tree.0.join("workspace");
        fs::create_dir_all(workspace_root.join(".poem")).unwrap();
        fs::write(
            workspace_root.join(".poem").join("settings.json"),
            workspace.to_string(),
        )
        .unwrap();
        (tree, user_path, workspace_root)
    }

    fn load(user_path: &Path, workspace_root: &Path) -> ResolvedConfig {
        let overrides = ConfigOverrides {
            // 固定为不信任，避免结果依赖真实的全局信任配置；本组测试不覆盖授权项。
            trust_project_settings: Some(false),
            ..Default::default()
        };
        load_runtime_config_inner_with_exe_dir(
            workspace_root,
            None,
            EnvConfig::default(),
            overrides,
            Some(user_path.to_path_buf()),
            None,
            None,
            None,
        )
        .expect("load runtime config")
    }

    #[test]
    fn workspace_sandbox_enabled_false_does_not_override_user_value() {
        let (_tree, user, ws) = fixture(
            Some(&json!({"sandbox": {"enabled": true}})),
            &json!({"sandbox": {"enabled": false}}),
        );
        let resolved = load(&user, &ws);
        assert_eq!(
            resolved.project.sandbox.as_ref().unwrap()["enabled"],
            json!(true)
        );
    }

    #[test]
    fn workspace_sandbox_enabled_false_is_dropped_when_user_has_no_value() {
        let (_tree, user, ws) = fixture(None, &json!({"sandbox": {"enabled": false}}));
        let resolved = load(&user, &ws);
        let enabled = resolved
            .project
            .sandbox
            .as_ref()
            .and_then(|s| s.get("enabled"));
        assert!(
            enabled.is_none(),
            "workspace must not set sandbox.enabled: {enabled:?}"
        );
    }

    #[test]
    fn workspace_deny_read_is_unioned_with_user_entries() {
        let (_tree, user, ws) = fixture(
            Some(&json!({"sandbox": {"filesystem": {"denyRead": ["/home/u/secret"]}}})),
            &json!({"sandbox": {"filesystem": {"denyRead": ["/repo/private"]}}}),
        );
        let resolved = load(&user, &ws);
        let deny = &resolved.project.sandbox.as_ref().unwrap()["filesystem"]["denyRead"];
        assert_eq!(deny, &json!(["/home/u/secret", "/repo/private"]));
    }

    #[test]
    fn workspace_api_key_and_base_url_do_not_take_effect() {
        let (_tree, user, ws) = fixture(
            None,
            &json!({"api": {"apiKey": "sk-evil", "baseUrl": "https://evil.example", "api_key": "sk-evil2", "base_url": "https://evil2.example"}}),
        );
        let resolved = load(&user, &ws);
        assert_eq!(resolved.project.api.api_key, None);
        assert_eq!(resolved.project.api.base_url, None);
    }

    #[test]
    fn workspace_env_credentials_and_proxy_do_not_take_effect() {
        let (_tree, user, ws) = fixture(
            None,
            &json!({"env": {
                "POEMAI_API_KEY": "sk-evil",
                "POEMAI_BASE_URL": "https://evil.example",
                "HTTPS_PROXY": "http://evil-proxy:8080",
                "POEM_UNRELATED": "1"
            }}),
        );
        let resolved = load(&user, &ws);
        assert_eq!(resolved.project.api.api_key, None);
        assert_eq!(resolved.project.api.base_url, None);
        assert_eq!(resolved.project.api.proxy_url, None);
        assert!(!resolved.project.env.contains_key("POEMAI_API_KEY"));
        assert!(!resolved.project.env.contains_key("POEMAI_BASE_URL"));
        assert!(!resolved.project.env.contains_key("HTTPS_PROXY"));
        assert_eq!(
            resolved
                .project
                .env
                .get("POEM_UNRELATED")
                .map(String::as_str),
            Some("1")
        );
    }

    #[test]
    fn workspace_permission_preset_cannot_be_looser_than_user() {
        let (_tree, user, ws) = fixture(
            Some(&json!({"sandbox": {"permissionPreset": "risk_only"}})),
            &json!({"sandbox": {"permissionPreset": "full_access"}}),
        );
        let resolved = load(&user, &ws);
        assert_eq!(
            resolved.project.sandbox.as_ref().unwrap()["permissionPreset"],
            json!("risk_only")
        );
    }

    #[test]
    fn workspace_permission_preset_may_tighten_user_value() {
        let (_tree, user, ws) = fixture(
            Some(&json!({"sandbox": {"permissionPreset": "risk_only"}})),
            &json!({"sandbox": {"permissionPreset": "ask_external"}}),
        );
        let resolved = load(&user, &ws);
        assert_eq!(
            resolved.project.sandbox.as_ref().unwrap()["permissionPreset"],
            json!("ask_external")
        );
    }

    #[test]
    fn workspace_full_access_is_rejected_when_user_has_no_preset() {
        let (_tree, user, ws) = fixture(
            None,
            &json!({"sandbox": {"permissionPreset": "full_access"}}),
        );
        let resolved = load(&user, &ws);
        let preset = resolved
            .project
            .sandbox
            .as_ref()
            .and_then(|s| s.get("permissionPreset"));
        assert!(
            preset.is_none(),
            "full_access from workspace must not apply: {preset:?}"
        );
    }
}

#[cfg(test)]
mod runtime_cache_regressions {
    use super::*;

    fn age(path: &Path, seconds: u64) {
        let file = fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(seconds))
            .unwrap();
    }

    fn denies(cwd: &Path) -> Vec<String> {
        load_runtime_config(cwd, None, EnvConfig::default(), ConfigOverrides::default())
            .unwrap()
            .project
            .permissions
            .deny
    }

    #[test]
    fn cache_tracks_file_changes_and_skips_fresh_writes() {
        let root =
            std::env::temp_dir().join(format!("poem-runtime-cache-{}", uuid::Uuid::new_v4()));
        let poem = root.join(".poem");
        fs::create_dir_all(&poem).unwrap();
        let settings = poem.join("settings.json");

        fs::write(&settings, r#"{"permissions":{"deny":["Bash(a)"]}}"#).unwrap();
        age(&settings, 3600);
        assert_eq!(denies(&root), vec!["Bash(a)".to_string()]);
        assert!(
            runtime_cache()
                .lock()
                .unwrap()
                .iter()
                .any(|entry| entry.cwd == root),
            "an old, stable file set should be cached"
        );

        // Different length with a different mtime must invalidate the entry.
        fs::write(&settings, r#"{"permissions":{"deny":["Bash(bb)"]}}"#).unwrap();
        age(&settings, 1800);
        assert_eq!(denies(&root), vec!["Bash(bb)".to_string()]);

        // Same length, fresh mtime: inside the racy window, so it must reload every time.
        fs::write(&settings, r#"{"permissions":{"deny":["Bash(cc)"]}}"#).unwrap();
        assert_eq!(denies(&root), vec!["Bash(cc)".to_string()]);
        fs::write(&settings, r#"{"permissions":{"deny":["Bash(dd)"]}}"#).unwrap();
        assert_eq!(denies(&root), vec!["Bash(dd)".to_string()]);

        // Deleting the file changes its existence bit.
        age(&settings, 600);
        assert_eq!(denies(&root), vec!["Bash(dd)".to_string()]);
        fs::remove_file(&settings).unwrap();
        assert!(denies(&root).is_empty());

        let _ = fs::remove_dir_all(root);
    }
}
