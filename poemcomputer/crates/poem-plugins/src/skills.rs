//! 插件 skill 加载。
//!
//! 本模块只处理 plugin markdown skill 到 Rust `Skill` 的转换，不执行插件 JS，
//! 也不解析 marketplace/启用策略。调用方必须先通过 plugin loader 得到已启用插件。

use crate::PluginError;
use crate::manifest::PluginManifest;
use crate::options::plugin_prompt_user_config;
use poem_i18n::t_with_params;
use poem_skills::{Skill, SkillLoadedFrom, SkillPluginMetadata};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

/// 单个 plugin skill 的加载上下文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginSkillLoadContext {
    /// 插件命令名前缀，TS 使用 `plugin.name`。
    pub plugin_name: String,
    /// 插件来源名，TS `sourceName`，当前用于诊断和未来 pluginInfo 对齐。
    pub source_name: String,
    /// 插件根目录，TS `${POEM_PLUGIN_ROOT}` 和相对 manifest 路径均以此为基准。
    pub plugin_root: PathBuf,
    /// 插件 manifest，用于读取 manifest.skills。
    pub manifest: PluginManifest,
    /// 已保存的 settings plugin options。
    ///
    /// 对应 TS `settings.pluginConfigs[pluginId].options`。敏感 option 应通过
    /// `secure_option_values` 传入；合并时 secure 值会覆盖 settings 同名键。
    pub option_values: BTreeMap<String, Value>,
    /// 已保存的 secureStorage plugin secrets。
    ///
    /// 对应 TS `secureStorage.pluginSecrets[pluginId]`。这些值不会直接进入 prompt；
    /// 如果 manifest 标记为 sensitive，`poem-tools` 会替换成说明性占位。
    pub secure_option_values: BTreeMap<String, Value>,
}

/// 从插件默认 `skills/` 目录和 manifest `skills` 路径加载 skills。
///
/// TS `getPluginSkills` 会先加载默认 `plugin.skillsPath`，再加载 manifest 或
/// marketplace 声明的 `skillsPaths`，并在同一插件内用真实路径去重。这里用
/// `plugin_root/skills` 作为默认目录，再按 `manifest.skills` 追加路径。
pub fn load_plugin_skills(context: &PluginSkillLoadContext) -> Result<Vec<Skill>, PluginError> {
    crate::install_receipt::bind_loaded_skills(&context.plugin_root, || {
        load_plugin_skills_inner(context)
    })
}

fn load_plugin_skills_inner(context: &PluginSkillLoadContext) -> Result<Vec<Skill>, PluginError> {
    let mut loaded_paths = HashSet::new();
    let mut skills = Vec::new();
    // A skill root owns its supporting subdirectories; do not promote nested examples.
    if context.plugin_root.join("SKILL.md").is_file() {
        return load_plugin_skills_from_directory(&context.plugin_root, context, &mut loaded_paths);
    }
    let default_skills_dir = context.plugin_root.join("skills");
    skills.extend(load_plugin_skills_from_directory(
        &default_skills_dir,
        context,
        &mut loaded_paths,
    )?);

    for relative_path in &context.manifest.skills {
        let skill_path = resolve_manifest_path(&context.plugin_root, relative_path);
        skills.extend(load_plugin_skills_from_directory(
            &skill_path,
            context,
            &mut loaded_paths,
        )?);
    }

    Ok(skills)
}

/// 从单个 plugin skills path 加载 skills。
///
/// 对齐 TS `loadSkillsFromDirectory`：
/// - 如果 `skills_path/SKILL.md` 存在，则该 path 自身就是一个 skill；
/// - 否则只扫描其直接子目录和目录 symlink，读取 `child/SKILL.md`；
/// - skill 名称始终为 `pluginName:目录名`；
/// - skill 来源标记为 `plugin`，并保留 `path` 供 SkillTool 注入 base directory。
pub fn load_plugin_skills_from_directory(
    skills_path: &Path,
    context: &PluginSkillLoadContext,
    loaded_paths: &mut HashSet<PathBuf>,
) -> Result<Vec<Skill>, PluginError> {
    if skills_path.exists() {
        let root = context
            .plugin_root
            .canonicalize()
            .map_err(|e| crate::package::invalid(e.to_string()))?;
        let resolved = skills_path
            .canonicalize()
            .map_err(|e| crate::package::invalid(e.to_string()))?;
        if !resolved.starts_with(root) {
            return Err(crate::package::invalid(
                "skill directory escapes plugin package",
            ));
        }
    }
    let direct_skill_path = skills_path.join("SKILL.md");
    if direct_skill_path.exists() {
        validate_skill_asset(&direct_skill_path, context)?;
    }
    match read_skill_text(&direct_skill_path) {
        Ok(source) => {
            if !remember_loaded_path(&direct_skill_path, loaded_paths) {
                return Ok(Vec::new());
            }
            let skill_name = plugin_skill_name(&context.plugin_name, skills_path);
            return parse_plugin_skill(&source, &skill_name, &direct_skill_path, context)
                .map(|skill| vec![skill]);
        }
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return Err(PluginError::InvalidInput {
                reason: format!(
                    "无法读取插件 skill 文件 {}: {error}",
                    direct_skill_path.display()
                ),
            });
        }
        Err(_) => {}
    }

    let entries = match std::fs::read_dir(skills_path) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(PluginError::InvalidInput {
                reason: format!(
                    "无法读取插件 skills 目录 {}: {error}",
                    skills_path.display()
                ),
            });
        }
    };

    let mut skills = Vec::new();
    for entry in entries {
        let entry =
            entry.map_err(|e| crate::package::invalid(format!("read skill directory: {e}")))?;
        let child_dir = entry.path();
        let Ok(metadata) = std::fs::metadata(&child_dir) else {
            continue;
        };
        if !metadata.is_dir() {
            continue;
        }

        let skill_file = child_dir.join("SKILL.md");
        if skill_file.exists() {
            validate_skill_asset(&skill_file, context)?;
        }
        let source = match read_skill_text(&skill_file) {
            Ok(source) => source,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(PluginError::InvalidInput {
                    reason: t_with_params(
                        "plugins.skills.readFailed",
                        &[
                            ("path", &skill_file.display().to_string()),
                            ("error", &error.to_string()),
                        ],
                    ),
                });
            }
        };
        if !remember_loaded_path(&skill_file, loaded_paths) {
            continue;
        }
        let skill_name = plugin_skill_name(&context.plugin_name, &child_dir);
        skills.push(parse_plugin_skill(
            &source,
            &skill_name,
            &skill_file,
            context,
        )?);
    }

    skills.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(skills)
}

const MAX_SKILL_BYTES: u64 = 2 * 1024 * 1024;

fn read_skill_text(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let file = std::fs::File::open(path)?;
    let mut source = String::new();
    file.take(MAX_SKILL_BYTES + 1).read_to_string(&mut source)?;
    if source.len() as u64 > MAX_SKILL_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "SKILL.md exceeds 2 MiB; move supporting text to references",
        ));
    }
    Ok(source)
}

fn validate_skill_asset(path: &Path, context: &PluginSkillLoadContext) -> Result<(), PluginError> {
    let root = context
        .plugin_root
        .canonicalize()
        .map_err(|e| crate::package::invalid(e.to_string()))?;
    let resolved = path
        .canonicalize()
        .map_err(|e| crate::package::invalid(e.to_string()))?;
    if !resolved.starts_with(root) {
        return Err(crate::package::invalid("SKILL.md escapes plugin package"));
    }
    Ok(())
}

/// 按 TS plugin skill 语义解析单个 `SKILL.md`。
fn parse_plugin_skill(
    source: &str,
    skill_name: &str,
    skill_file: &Path,
    context: &PluginSkillLoadContext,
) -> Result<Skill, PluginError> {
    // Cache only the parsed text, never runtime options or secrets. Exact source
    // comparison makes edits visible immediately even on coarse-timestamp disks.
    type ParseCache = BTreeMap<(PathBuf, String), (String, Skill)>;
    static CACHE: std::sync::OnceLock<std::sync::Mutex<ParseCache>> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let key = (skill_file.to_path_buf(), skill_name.to_string());
    let cached = cache.lock().ok().and_then(|entries| {
        entries
            .get(&key)
            .filter(|(text, _)| text == source)
            .map(|(_, skill)| skill.clone())
    });
    let mut skill = if let Some(skill) = cached {
        skill
    } else {
        let parsed = Skill::parse_skill_md_with_name_and_description_fallback(
            source,
            Some(skill_name),
            "Plugin skill",
        )
        .map_err(|error| PluginError::InvalidInput {
            reason: t_with_params(
                "plugins.skills.parseFailed",
                &[
                    ("path", &skill_file.display().to_string()),
                    ("error", &error.to_string()),
                ],
            ),
        })?;
        if source.len() <= 128 * 1024
            && let Ok(mut entries) = cache.lock()
        {
            if entries.len() >= 64 {
                entries.pop_first();
            }
            entries.insert(key, (source.to_string(), parsed.clone()));
        }
        parsed
    };
    skill.loaded_from = SkillLoadedFrom::Plugin;
    skill.source_file = Some(skill_file.to_string_lossy().to_string());
    skill.path = Some(skill_file.to_string_lossy().to_string());
    let plugin_metadata = plugin_skill_metadata(context);
    skill.allowed_tools = skill
        .allowed_tools
        .iter()
        .map(|tool| substitute_plugin_variables(tool, &plugin_metadata))
        .collect();
    skill.plugin = Some(plugin_metadata);
    Ok(skill)
}

/// 构造随 plugin skill 传递到 SkillTool 的替换元数据。
fn plugin_skill_metadata(context: &PluginSkillLoadContext) -> SkillPluginMetadata {
    SkillPluginMetadata {
        runtime_command_binding: None,
        command_mcp_servers: Vec::new(),
        source_revision: None,
        root: context.plugin_root.to_string_lossy().to_string(),
        source: Some(context.source_name.clone()),
        data_dir: Some(
            plugin_data_dir_path(&context.source_name)
                .to_string_lossy()
                .to_string(),
        ),
        user_config: plugin_prompt_user_config(
            &context.manifest,
            &context.option_values,
            &context.secure_option_values,
        ),
    }
}

/// 构造 TS `pluginDataDirPath(plugin.source)` 等价路径。
///
/// 这里只返回路径，不创建目录；TS `${POEM_PLUGIN_DATA}` 替换在真正命中占位时才
/// `mkdirSync`。Rust SkillTool 消费该字段时保持同样的惰性创建。
pub fn plugin_data_dir_path(plugin_source: &str) -> PathBuf {
    let plugin_dir = std::env::var("POEM_CODE_PLUGIN_CACHE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| default_plugin_cache_dir());
    plugin_dir
        .join("data")
        .join(sanitize_plugin_id(plugin_source))
}

/// 默认插件缓存目录，兼容 TS `getPluginsDirectory()` 的无 bundle 分支。
fn default_plugin_cache_dir() -> PathBuf {
    let config_home = std::env::var("POEM_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("USERPROFILE")
                .or_else(|_| std::env::var("HOME"))
                .unwrap_or_else(|_| ".".to_string());
            PathBuf::from(home).join(".poem")
        });
    let dir_name = match std::env::var("POEM_CODE_USE_COWORK_PLUGINS") {
        Ok(value)
            if matches!(
                value.to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            ) =>
        {
            "cowork_plugins"
        }
        _ => "plugins",
    };
    config_home.join(dir_name)
}

/// 对齐 TS install-cache sanitizer：只保留字母、数字、`-`、`_`。
fn sanitize_plugin_id(plugin_id: &str) -> String {
    plugin_id
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '-'
            }
        })
        .collect()
}

/// 替换 plugin 变量，供 allowed-tools 与 prompt 展开共享。
///
/// TS `createPluginCommand` 会在解析 `allowed-tools` 前先执行
/// `substitutePluginVariables`。Rust frontmatter 解析已经产出 tool list，因此在
/// plugin metadata 可用后对每条规则做等价替换；`${POEM_PLUGIN_DATA}` 命中时与
/// TS `getPluginDataDir` 一样创建目录。
fn substitute_plugin_variables(value: &str, metadata: &SkillPluginMetadata) -> String {
    let mut output = value.replace("${POEM_PLUGIN_ROOT}", &metadata.root.replace('\\', "/"));
    if let Some(data_dir) = metadata.data_dir.as_ref() {
        if output.contains("${POEM_PLUGIN_DATA}") {
            output = output.replace("${POEM_PLUGIN_DATA}", &data_dir.replace('\\', "/"));
        }
    }
    output
}

/// 构造 TS plugin skill 名称：`pluginName:skillDirectoryName`。
fn plugin_skill_name(plugin_name: &str, skill_dir: &Path) -> String {
    let skill_base_name = skill_dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("skill");
    format!("{plugin_name}:{skill_base_name}")
}

/// 记录已加载文件的真实路径，返回该文件是否首次出现。
fn remember_loaded_path(path: &Path, loaded_paths: &mut HashSet<PathBuf>) -> bool {
    let identity = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    loaded_paths.insert(identity)
}

/// 将 manifest 相对路径解析到插件根目录下。
fn resolve_manifest_path(plugin_root: &Path, manifest_path: &str) -> PathBuf {
    let trimmed = manifest_path
        .strip_prefix("./")
        .or_else(|| manifest_path.strip_prefix(".\\"))
        .unwrap_or(manifest_path);
    plugin_root.join(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试期间临时设置环境变量，退出时恢复旧值。
    struct EnvGuard {
        key: &'static str,
        old: Option<String>,
    }

    impl EnvGuard {
        /// 设置环境变量并保存旧值。
        fn set(key: &'static str, value: &Path) -> Self {
            let old = std::env::var(key).ok();
            unsafe {
                std::env::set_var(key, value);
            }
            Self { key, old }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            unsafe {
                if let Some(value) = self.old.as_ref() {
                    std::env::set_var(self.key, value);
                } else {
                    std::env::remove_var(self.key);
                }
            }
        }
    }

    /// 构造测试 plugin skill 加载上下文。
    fn context(root: &Path, skills: Vec<String>) -> PluginSkillLoadContext {
        let mut manifest = PluginManifest::new("demo", "1.0.0", "index.js", Vec::new()).unwrap();
        manifest.skills = skills;
        PluginSkillLoadContext {
            plugin_name: "demo".to_string(),
            source_name: "demo@inline".to_string(),
            plugin_root: root.to_path_buf(),
            manifest,
            option_values: BTreeMap::new(),
            secure_option_values: BTreeMap::new(),
        }
    }

    /// 构造带 userConfig 与保存 option 的测试上下文。
    fn context_with_options(root: &Path) -> PluginSkillLoadContext {
        let mut context = context(root, Vec::new());
        context.manifest.user_config.insert(
            "MODE".to_string(),
            crate::manifest::PluginUserConfigOption {
                value_type: crate::manifest::UserConfigValueType::String,
                title: "Mode".to_string(),
                description: "Mode".to_string(),
                required: false,
                default: None,
                multiple: false,
                sensitive: false,
                min: None,
                max: None,
            },
        );
        context.manifest.user_config.insert(
            "TOKEN".to_string(),
            crate::manifest::PluginUserConfigOption {
                value_type: crate::manifest::UserConfigValueType::String,
                title: "Token".to_string(),
                description: "Token".to_string(),
                required: false,
                default: None,
                multiple: false,
                sensitive: true,
                min: None,
                max: None,
            },
        );
        context
            .option_values
            .insert("MODE".to_string(), Value::String("settings".to_string()));
        context
            .option_values
            .insert("TOKEN".to_string(), Value::String("plaintext".to_string()));
        context
            .secure_option_values
            .insert("MODE".to_string(), Value::String("secure-mode".to_string()));
        context.secure_option_values.insert(
            "TOKEN".to_string(),
            Value::String("secret-token".to_string()),
        );
        context
    }

    #[test]
    fn plugin_skills_load_default_subdirs_like_ts_plugin_loader() {
        let root =
            std::env::temp_dir().join(format!("poem-plugin-skills-default-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("skills/review")).unwrap();
        std::fs::create_dir_all(root.join("skills/ship")).unwrap();
        std::fs::write(
            root.join("skills/review/SKILL.md"),
            "---\nname: Review Display\ndescription: Review code\n---\nReview prompt.",
        )
        .unwrap();
        std::fs::write(root.join("skills/ship/SKILL.md"), "# Ship\nShip prompt.").unwrap();

        let skills = load_plugin_skills(&context(&root, Vec::new())).unwrap();

        assert_eq!(
            skills
                .iter()
                .map(|skill| skill.name.as_str())
                .collect::<Vec<_>>(),
            vec!["demo:review", "demo:ship"]
        );
        let review = skills
            .iter()
            .find(|skill| skill.name == "demo:review")
            .unwrap();
        assert_eq!(review.display_name.as_deref(), Some("Review Display"));
        assert_eq!(review.description, "Review code");
        assert_eq!(review.loaded_from, SkillLoadedFrom::Plugin);
        assert!(
            review
                .path
                .as_deref()
                .is_some_and(|path| path.ends_with("SKILL.md"))
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn plugin_skills_substitute_plugin_variables_in_allowed_tools_like_ts() {
        let root = std::env::temp_dir().join(format!(
            "poem-plugin-skills-allowed-tools-{}",
            std::process::id()
        ));
        let plugin_cache = root.join("plugin-cache");
        let plugin_root = root.join("plugin-root");
        let skill_dir = plugin_root.join("skills/audit");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::write(
            skill_dir.join("SKILL.md"),
            "---\nallowed-tools: Bash(cat ${POEM_PLUGIN_ROOT}/scripts/audit.sh), Bash(ls ${POEM_PLUGIN_DATA})\n---\nAudit prompt.",
        )
        .unwrap();
        let _cache_guard = EnvGuard::set("POEM_CODE_PLUGIN_CACHE_DIR", &plugin_cache);

        let skills = load_plugin_skills(&context(&plugin_root, Vec::new())).unwrap();

        assert_eq!(skills.len(), 1);
        let plugin_root_for_tool = plugin_root.to_string_lossy().replace('\\', "/");
        let expected_data_dir = plugin_cache.join("data").join("demo-inline");
        let data_dir_for_tool = expected_data_dir.to_string_lossy().replace('\\', "/");
        assert_eq!(
            skills[0].allowed_tools,
            vec![
                format!("Bash(cat {plugin_root_for_tool}/scripts/audit.sh)"),
                format!("Bash(ls {data_dir_for_tool})"),
            ]
        );
        assert!(
            !expected_data_dir.exists(),
            "catalog inspection must not create plugin data directories"
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn plugin_skills_merge_secure_options_but_keep_sensitive_values_out_of_prompt_metadata() {
        let root =
            std::env::temp_dir().join(format!("poem-plugin-skills-options-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("skills/review")).unwrap();
        std::fs::write(
            root.join("skills/review/SKILL.md"),
            "Mode ${user_config.MODE}.",
        )
        .unwrap();

        let skills = load_plugin_skills(&context_with_options(&root)).unwrap();

        let plugin = skills[0].plugin.as_ref().unwrap();
        let mode = plugin
            .user_config
            .iter()
            .find(|item| item.key == "MODE")
            .unwrap();
        assert_eq!(mode.value.as_deref(), Some("secure-mode"));
        assert!(!mode.sensitive);
        let token = plugin
            .user_config
            .iter()
            .find(|item| item.key == "TOKEN")
            .unwrap();
        assert_eq!(token.value, None);
        assert!(token.sensitive);

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn plugin_skills_load_direct_skill_path_and_dedupe_manifest_paths_like_ts() {
        let root =
            std::env::temp_dir().join(format!("poem-plugin-skills-direct-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("skills/direct")).unwrap();
        std::fs::write(root.join("skills/direct/SKILL.md"), "Direct prompt.").unwrap();

        let skills = load_plugin_skills(&context(
            &root,
            vec!["./skills/direct".to_string(), "./skills/direct".to_string()],
        ))
        .unwrap();

        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].name, "demo:direct");
        assert_eq!(skills[0].description, "Direct prompt.");
        assert_eq!(skills[0].loaded_from, SkillLoadedFrom::Plugin);

        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    fn create_test_dir_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }

    #[cfg(windows)]
    fn create_test_dir_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
        std::os::windows::fs::symlink_dir(target, link)
    }

    #[test]
    fn plugin_skills_reject_symlinks_outside_package() {
        let root =
            std::env::temp_dir().join(format!("poem-plugin-skills-symlink-{}", std::process::id()));
        let outside = std::env::temp_dir().join(format!(
            "poem-plugin-skills-symlink-target-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
        std::fs::create_dir_all(root.join("skills")).unwrap();
        std::fs::create_dir_all(outside.join("actual")).unwrap();
        std::fs::write(
            outside.join("actual/SKILL.md"),
            "---\ndescription: Linked skill\n---\nLinked prompt.",
        )
        .unwrap();
        if create_test_dir_symlink(&outside.join("actual"), &root.join("skills/linked")).is_err() {
            std::fs::remove_dir_all(root).unwrap();
            std::fs::remove_dir_all(outside).unwrap();
            return;
        }

        assert!(load_plugin_skills(&context(&root, Vec::new())).is_err());

        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(outside).unwrap();
    }
}
