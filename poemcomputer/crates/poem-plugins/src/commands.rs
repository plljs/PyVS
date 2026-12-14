//! 插件 slash command 加载。
//!
//! 本模块复刻 TS `loadPluginCommands.ts` 的文件/manifest 到 prompt command
//! 转换核心。它不负责 enabled plugin 枚举、bare mode 或 marketplace cache，
//! 调用方需要先传入已经启用的插件上下文。

use crate::PluginError;
use crate::manifest::{CommandMetadata, PluginManifest};
use crate::options::plugin_prompt_user_config;
use poem_i18n::t_with_params;
use poem_skills::{Skill, SkillLoadedFrom, SkillPluginMetadata};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

pub const MAX_PLUGIN_COMMAND_NAME_BYTES: usize = 160;
pub const MAX_PLUGIN_COMMANDS: usize = 256;
pub const MAX_COMMAND_SOURCE_BYTES: usize = 1024 * 1024;
pub const MAX_COMMAND_TOTAL_SOURCE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_COMMAND_SCAN_ENTRIES: usize = 8192;
pub const MAX_COMMAND_DIRECTORY_DEPTH: usize = 32;

#[derive(Default)]
struct CommandLoadBudget {
    entries: usize,
    bytes: usize,
    commands: usize,
}
impl CommandLoadBudget {
    fn entry(&mut self) -> Result<(), PluginError> {
        self.entries += 1;
        if self.entries > MAX_COMMAND_SCAN_ENTRIES {
            return Err(crate::package::invalid(
                "Plugin command scan exceeds 8192 entries",
            ));
        }
        Ok(())
    }
    fn source(&mut self, bytes: usize) -> Result<(), PluginError> {
        if bytes > MAX_COMMAND_SOURCE_BYTES {
            return Err(crate::package::invalid(
                "Plugin command source exceeds 1 MiB",
            ));
        }
        self.bytes = self.bytes.saturating_add(bytes);
        if self.bytes > MAX_COMMAND_TOTAL_SOURCE_BYTES {
            return Err(crate::package::invalid(
                "Plugin command sources exceed 8 MiB combined",
            ));
        }
        Ok(())
    }
}
fn read_command_source(path: &Path, budget: &mut CommandLoadBudget) -> Result<String, PluginError> {
    let file = std::fs::File::open(path).map_err(|e| {
        crate::package::invalid(format!("Unable to read command {}: {e}", path.display()))
    })?;
    let mut source = String::new();
    file.take((MAX_COMMAND_SOURCE_BYTES + 1) as u64)
        .read_to_string(&mut source)
        .map_err(|e| {
            crate::package::invalid(format!("Unable to read command {}: {e}", path.display()))
        })?;
    budget.source(source.len())?;
    Ok(source)
}

pub fn validate_plugin_command_name(name: &str) -> Result<(), PluginError> {
    if name.is_empty()
        || name.len() > MAX_PLUGIN_COMMAND_NAME_BYTES
        || !name
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || b"_:-.@".contains(&ch))
        || name.split(':').any(str::is_empty)
    {
        return Err(crate::package::invalid(format!(
            "Invalid plugin command name {name:?}: use at most {MAX_PLUGIN_COMMAND_NAME_BYTES} ASCII letters, digits, '_', '-', '.', '@' and nonempty ':' namespace segments"
        )));
    }
    Ok(())
}

/// 单个 plugin command 的加载上下文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginCommandLoadContext {
    /// 插件命令名前缀，TS 使用 `plugin.name`。
    pub plugin_name: String,
    /// 插件来源名，TS `plugin.source`，用于 `${POEM_PLUGIN_DATA}` 和诊断。
    pub source_name: String,
    /// 插件根目录，TS `plugin.path`。
    pub plugin_root: PathBuf,
    /// 插件 manifest，包含 commands metadata 和 userConfig。
    pub manifest: PluginManifest,
    /// Active app locale used to render localized command help metadata.
    pub locale: String,
    /// 已保存的非敏感 plugin options。
    pub option_values: BTreeMap<String, Value>,
    /// 已保存的 secureStorage plugin secrets。
    ///
    /// 对应 TS `secureStorage.pluginSecrets[pluginId]`；合并时 secure 值覆盖
    /// settings 同名键，但敏感字段不会直接进入模型 prompt。
    pub secure_option_values: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PluginMarkdownFile {
    path: PathBuf,
    base_dir: PathBuf,
    source: String,
    is_skill_file: bool,
}

/// 加载默认 `commands/` 与 manifest `commands` 声明的插件命令。
///
/// 对齐 TS `getPluginCommands` 中单插件内的核心顺序：
/// 先加载默认 `plugin.commandsPath`，再加载 `plugin.commandsPaths`，最后加载
/// metadata 中只有 inline `content` 的命令。普通 `.md` 命令不设置
/// `loadedFrom`；`SKILL.md` 命令才标记为 plugin。
pub fn load_plugin_commands(context: &PluginCommandLoadContext) -> Result<Vec<Skill>, PluginError> {
    crate::install_receipt::bind_loaded_skills(&context.plugin_root, || {
        load_plugin_commands_inner(context)
    })
}

/// Host-owned runtime definitions never enumerate or execute package files.
pub fn load_runtime_commands(
    context: &PluginCommandLoadContext,
    definitions: &BTreeMap<String, CommandMetadata>,
) -> Result<Vec<Skill>, PluginError> {
    crate::install_receipt::bind_loaded_skills(&context.plugin_root, || {
        let mut budget = CommandLoadBudget::default();
        let mut commands = Vec::new();
        for (name, metadata) in definitions {
            let name = format!("{}:{name}", context.plugin_name);
            validate_plugin_command_name(&name)?;
            if metadata.source.is_some() {
                return Err(crate::package::invalid(
                    "Runtime commands must have inline content",
                ));
            }
            let source = metadata
                .content
                .as_deref()
                .ok_or_else(|| crate::package::invalid("Runtime command content is required"))?;
            budget.source(source.len())?;
            commands.push(parse_plugin_command(
                source,
                &name,
                Path::new(&name),
                &context.plugin_root,
                false,
                false,
                Some(metadata),
                context,
                &mut budget,
            )?);
        }
        Ok(commands)
    })
}

fn load_plugin_commands_inner(
    context: &PluginCommandLoadContext,
) -> Result<Vec<Skill>, PluginError> {
    let mut budget = CommandLoadBudget::default();
    // Revalidate on every load: installed manifests and links can be edited
    // after installation, so install-time checks are not sufficient.
    for path in context
        .manifest
        .commands
        .paths
        .iter()
        .map(String::as_str)
        .chain(
            context
                .manifest
                .commands
                .metadata
                .values()
                .filter_map(|command| command.source.as_deref()),
        )
    {
        budget.entry()?;
        crate::package::resolve_package_asset(&context.plugin_root, path)?;
    }
    // Discovery is read-only. The data placeholder names a location; only an
    // explicitly authorized writer should create it when it is actually used.
    let mut loaded_paths = HashSet::new();
    let mut commands = Vec::new();

    let default_commands_dir = context.plugin_root.join("commands");
    commands.extend(load_plugin_commands_from_directory_bounded(
        &default_commands_dir,
        context,
        false,
        &mut loaded_paths,
        &mut budget,
    )?);

    for relative_path in &context.manifest.commands.paths {
        let command_path = resolve_manifest_path(&context.plugin_root, relative_path);
        match std::fs::metadata(&command_path) {
            Ok(metadata) if metadata.is_dir() => {
                commands.extend(load_plugin_commands_from_directory_bounded(
                    &command_path,
                    context,
                    false,
                    &mut loaded_paths,
                    &mut budget,
                )?);
            }
            Ok(metadata) if metadata.is_file() && is_markdown_file(&command_path) => {
                if !remember_loaded_path(&command_path, &mut loaded_paths) {
                    continue;
                }
                let source = read_command_source(&command_path, &mut budget)?;
                let (command_name, metadata_override) =
                    command_metadata_for_source(context, &command_path);
                let command_name = command_name.unwrap_or_else(|| {
                    let base = command_path
                        .file_stem()
                        .and_then(|name| name.to_str())
                        .unwrap_or("command");
                    format!("{}:{base}", context.plugin_name)
                });
                commands.push(parse_plugin_command(
                    &source,
                    &command_name,
                    &command_path,
                    &command_path
                        .parent()
                        .map(Path::to_path_buf)
                        .unwrap_or_else(|| context.plugin_root.clone()),
                    false,
                    false,
                    metadata_override,
                    context,
                    &mut budget,
                )?);
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(PluginError::InvalidInput {
                    reason: format!(
                        "无法读取插件 command 路径 {}: {error}",
                        command_path.display()
                    ),
                });
            }
        }
    }

    for (name, metadata) in &context.manifest.commands.metadata {
        let Some(source) = metadata.source.as_ref() else {
            continue;
        };
        let command_path = resolve_manifest_path(&context.plugin_root, source);
        let Ok(path_metadata) = std::fs::metadata(&command_path) else {
            continue;
        };
        if !path_metadata.is_file() || !is_markdown_file(&command_path) {
            continue;
        }
        if !remember_loaded_path(&command_path, &mut loaded_paths) {
            continue;
        }
        let source = read_command_source(&command_path, &mut budget)?;
        let command_name = format!("{}:{name}", context.plugin_name);
        commands.push(parse_plugin_command(
            &source,
            &command_name,
            &command_path,
            &command_path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| context.plugin_root.clone()),
            false,
            false,
            Some(metadata),
            context,
            &mut budget,
        )?);
    }

    for (name, metadata) in &context.manifest.commands.metadata {
        if metadata.content.is_some() && metadata.source.is_none() {
            budget.source(metadata.content.as_deref().unwrap_or_default().len())?;
            let command_name = format!("{}:{name}", context.plugin_name);
            commands.push(parse_plugin_command(
                metadata.content.as_deref().unwrap_or_default(),
                &command_name,
                Path::new(&command_name),
                &context.plugin_root,
                false,
                false,
                Some(metadata),
                context,
                &mut budget,
            )?);
        }
    }

    let mut names = HashSet::new();
    for command in &commands {
        validate_plugin_command_name(&command.name)?;
        if !names.insert(command.name.to_ascii_lowercase()) {
            return Err(crate::package::invalid(format!(
                "Duplicate plugin command name (case insensitive): {}",
                command.name
            )));
        }
    }
    Ok(commands)
}

/// 从一个插件 command 目录递归加载 `.md` 和 `SKILL.md`。
pub fn load_plugin_commands_from_directory(
    commands_path: &Path,
    context: &PluginCommandLoadContext,
    is_skill_mode: bool,
    loaded_paths: &mut HashSet<PathBuf>,
) -> Result<Vec<Skill>, PluginError> {
    load_plugin_commands_from_directory_bounded(
        commands_path,
        context,
        is_skill_mode,
        loaded_paths,
        &mut CommandLoadBudget::default(),
    )
}

fn load_plugin_commands_from_directory_bounded(
    commands_path: &Path,
    context: &PluginCommandLoadContext,
    is_skill_mode: bool,
    loaded_paths: &mut HashSet<PathBuf>,
    budget: &mut CommandLoadBudget,
) -> Result<Vec<Skill>, PluginError> {
    if commands_path.exists() {
        let root = context
            .plugin_root
            .canonicalize()
            .map_err(|e| crate::package::invalid(e.to_string()))?;
        if !commands_path
            .canonicalize()
            .map_err(|e| crate::package::invalid(e.to_string()))?
            .starts_with(root)
        {
            return Err(crate::package::invalid(
                "command contribution escapes plugin package",
            ));
        }
    }
    let mut files = Vec::new();
    collect_plugin_markdown_files(
        commands_path,
        commands_path,
        loaded_paths,
        &mut files,
        budget,
        0,
    )?;
    let processed_files = transform_plugin_skill_files(files);
    let mut commands = Vec::new();
    for file in processed_files {
        let (declared_name, metadata_override) = command_metadata_for_source(context, &file.path);
        let command_name = declared_name.unwrap_or_else(|| {
            plugin_command_name_from_file(&file.path, &file.base_dir, &context.plugin_name)
        });
        commands.push(parse_plugin_command(
            &file.source,
            &command_name,
            &file.path,
            &file.base_dir,
            file.is_skill_file,
            is_skill_mode,
            metadata_override,
            context,
            budget,
        )?);
    }
    commands.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(commands)
}

fn collect_plugin_markdown_files(
    dir: &Path,
    base_dir: &Path,
    loaded_paths: &mut HashSet<PathBuf>,
    files: &mut Vec<PluginMarkdownFile>,
    budget: &mut CommandLoadBudget,
    depth: usize,
) -> Result<(), PluginError> {
    if depth > MAX_COMMAND_DIRECTORY_DEPTH {
        return Err(crate::package::invalid(
            "Plugin command directory depth exceeds 32",
        ));
    }
    if dir.exists() {
        let root = base_dir
            .canonicalize()
            .map_err(|e| crate::package::invalid(e.to_string()))?;
        let current = dir
            .canonicalize()
            .map_err(|e| crate::package::invalid(e.to_string()))?;
        if !current.starts_with(root) {
            return Err(crate::package::invalid(
                "command directory escapes package contribution root",
            ));
        }
        if !loaded_paths.insert(current) {
            return Ok(());
        }
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(PluginError::InvalidInput {
                reason: t_with_params(
                    "plugins.commands.readDirFailed",
                    &[
                        ("dir", &dir.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            });
        }
    };

    let mut child_entries = Vec::new();
    for entry in entries {
        budget.entry()?;
        child_entries.push(entry.map_err(|e| {
            crate::package::invalid(format!("Unable to enumerate command directory: {e}"))
        })?);
    }
    child_entries.sort_by_key(|entry| entry.path());
    let contains_skill_file = child_entries
        .iter()
        .any(|entry| entry.path().is_file() && is_skill_file(&entry.path()));
    for entry in child_entries {
        let path = entry.path();
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        if metadata.is_dir() {
            if !contains_skill_file {
                collect_plugin_markdown_files(
                    &path,
                    base_dir,
                    loaded_paths,
                    files,
                    budget,
                    depth + 1,
                )?;
            }
            continue;
        }
        if !metadata.is_file() || !is_markdown_file(&path) {
            continue;
        }
        let root = base_dir
            .canonicalize()
            .map_err(|e| crate::package::invalid(e.to_string()))?;
        if !path
            .canonicalize()
            .map_err(|e| crate::package::invalid(e.to_string()))?
            .starts_with(root)
        {
            return Err(crate::package::invalid(
                "command file escapes contribution root",
            ));
        }
        if !remember_loaded_path(&path, loaded_paths) {
            continue;
        }
        let source = read_command_source(&path, budget)?;
        files.push(PluginMarkdownFile {
            is_skill_file: is_skill_file(&path),
            path,
            base_dir: base_dir.to_path_buf(),
            source,
        });
    }
    Ok(())
}

fn transform_plugin_skill_files(files: Vec<PluginMarkdownFile>) -> Vec<PluginMarkdownFile> {
    let mut files_by_dir: HashMap<PathBuf, Vec<PluginMarkdownFile>> = HashMap::new();
    for file in files {
        let dir = file
            .path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        files_by_dir.entry(dir).or_default().push(file);
    }

    let mut dirs = files_by_dir.keys().cloned().collect::<Vec<_>>();
    dirs.sort();
    let mut result = Vec::new();
    for dir in dirs {
        let Some(mut dir_files) = files_by_dir.remove(&dir) else {
            continue;
        };
        dir_files.sort_by(|left, right| left.path.cmp(&right.path));
        if let Some(skill_file) = dir_files.iter().find(|file| file.is_skill_file).cloned() {
            result.push(skill_file);
        } else {
            result.extend(dir_files);
        }
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn parse_plugin_command(
    source: &str,
    command_name: &str,
    file_path: &Path,
    base_dir: &Path,
    is_skill: bool,
    is_skill_mode: bool,
    metadata_override: Option<&CommandMetadata>,
    context: &PluginCommandLoadContext,
    budget: &mut CommandLoadBudget,
) -> Result<Skill, PluginError> {
    budget.commands += 1;
    if budget.commands > MAX_PLUGIN_COMMANDS {
        return Err(crate::package::invalid("Plugin command count exceeds 256"));
    }
    let source = apply_command_metadata_overrides(source, metadata_override, &context.locale);
    if source.len() > MAX_COMMAND_SOURCE_BYTES {
        return Err(crate::package::invalid(
            "Plugin command source with metadata exceeds 1 MiB",
        ));
    }
    let fallback_label = if is_skill || is_skill_mode {
        "Plugin skill"
    } else {
        "Plugin command"
    };
    let mut command = Skill::parse_skill_md_with_name_and_description_fallback(
        &source,
        Some(command_name),
        fallback_label,
    )
    .map_err(|error| PluginError::InvalidInput {
        reason: t_with_params(
            "plugins.commands.parseFailed",
            &[
                ("path", &file_path.display().to_string()),
                ("error", &error.to_string()),
            ],
        ),
    })?;
    command.loaded_from = if is_skill || is_skill_mode {
        SkillLoadedFrom::Plugin
    } else {
        SkillLoadedFrom::Unknown
    };
    if file_path.exists() {
        command.source_file = Some(file_path.to_string_lossy().to_string());
    }
    if is_skill || is_skill_mode {
        command.path = Some(file_path.to_string_lossy().to_string());
    }
    let mut plugin_metadata = plugin_command_metadata(context);
    plugin_metadata.command_mcp_servers = metadata_override
        .map(|item| item.activate_mcp.clone())
        .unwrap_or_default();
    command.allowed_tools = command
        .allowed_tools
        .iter()
        .map(|tool| substitute_plugin_variables(tool, &plugin_metadata))
        .collect();
    command.plugin = Some(plugin_metadata);
    if is_skill_mode {
        command.injection = format!(
            "Base directory for this skill: {}\n\n{}",
            base_dir.to_string_lossy().replace('\\', "/"),
            command.injection
        );
    }
    Ok(command)
}

fn apply_command_metadata_overrides(
    source: &str,
    metadata: Option<&CommandMetadata>,
    locale: &str,
) -> String {
    let Some(metadata) = metadata else {
        return source.to_string();
    };
    let mut overrides = Vec::new();
    if let Some(description) = select_localized_text(&metadata.description_i18n, locale)
        .or_else(|| metadata.description.clone())
    {
        overrides.push(("description", description.clone()));
    }
    if let Some(argument_hint) = select_localized_text(&metadata.argument_hint_i18n, locale)
        .or_else(|| metadata.argument_hint.clone())
    {
        overrides.push(("argument-hint", argument_hint.clone()));
    }
    if let Some(model) = metadata.model.as_ref() {
        overrides.push(("model", model.clone()));
    }
    if !metadata.allowed_tools.is_empty() {
        overrides.push(("allowed-tools", metadata.allowed_tools.join(",")));
    }
    if overrides.is_empty() {
        return source.to_string();
    }

    let (frontmatter, body) = split_frontmatter_lossy(source);
    let mut merged = frontmatter;
    for (key, value) in overrides {
        merged.insert(key.to_string(), value);
    }
    render_frontmatter_source(&merged, body)
}

fn select_localized_text(translations: &BTreeMap<String, String>, locale: &str) -> Option<String> {
    let normalize = |tag: &str| tag.trim().replace('_', "-").to_ascii_lowercase();
    let wanted = normalize(locale);
    let language = wanted.split('-').next().unwrap_or_default();
    let find = |predicate: &dyn Fn(&str) -> bool| {
        translations
            .iter()
            .find(|(tag, _)| predicate(&normalize(tag)))
            .map(|(_, text)| text.clone())
    };
    if !wanted.is_empty() {
        if let Some(text) = find(&|tag| tag == wanted) {
            return Some(text);
        }
        if !language.is_empty() {
            if let Some(text) = find(&|tag| tag.split('-').next() == Some(language)) {
                return Some(text);
            }
        }
    }
    find(&|tag| tag.split('-').next() == Some("en"))
        .or_else(|| translations.values().next().cloned())
}

fn split_frontmatter_lossy(source: &str) -> (BTreeMap<String, String>, &str) {
    let Some(rest) = source.strip_prefix("---") else {
        return (BTreeMap::new(), source);
    };
    let rest = rest
        .strip_prefix("\r\n")
        .or_else(|| rest.strip_prefix('\n'))
        .unwrap_or(rest);
    let Some((frontmatter, body)) = rest.split_once("\n---") else {
        return (BTreeMap::new(), source);
    };
    let mut values = BTreeMap::new();
    for line in frontmatter.lines() {
        if let Some((key, value)) = line.split_once(':') {
            values.insert(
                key.trim().to_string(),
                value
                    .trim()
                    .trim_matches('"')
                    .trim_matches('\'')
                    .to_string(),
            );
        }
    }
    let body = body
        .strip_prefix("---")
        .unwrap_or(body)
        .strip_prefix("\r\n")
        .or_else(|| body.strip_prefix('\n'))
        .unwrap_or(body);
    (values, body)
}

fn render_frontmatter_source(frontmatter: &BTreeMap<String, String>, body: &str) -> String {
    let mut output = String::from("---\n");
    for (key, value) in frontmatter {
        output.push_str(key);
        output.push_str(": ");
        output.push_str(value);
        output.push('\n');
    }
    output.push_str("---\n");
    output.push_str(body);
    output
}

fn command_metadata_for_source<'a>(
    context: &'a PluginCommandLoadContext,
    command_path: &Path,
) -> (Option<String>, Option<&'a CommandMetadata>) {
    for (name, metadata) in &context.manifest.commands.metadata {
        let Some(source) = metadata.source.as_ref() else {
            continue;
        };
        let metadata_path = resolve_manifest_path(&context.plugin_root, source);
        if same_path(command_path, &metadata_path) {
            return (
                Some(format!("{}:{name}", context.plugin_name)),
                Some(metadata),
            );
        }
    }
    (None, None)
}

fn plugin_command_name_from_file(file_path: &Path, base_dir: &Path, plugin_name: &str) -> String {
    if is_skill_file(file_path) {
        let skill_directory = file_path.parent().unwrap_or(base_dir);
        let parent_of_skill_dir = skill_directory.parent().unwrap_or(base_dir);
        let command_base_name = skill_directory
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("skill");
        let namespace = plugin_command_namespace(parent_of_skill_dir, base_dir);
        if namespace.is_empty() {
            format!("{plugin_name}:{command_base_name}")
        } else {
            format!("{plugin_name}:{namespace}:{command_base_name}")
        }
    } else {
        let file_directory = file_path.parent().unwrap_or(base_dir);
        let command_base_name = file_path
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or("command");
        let namespace = plugin_command_namespace(file_directory, base_dir);
        if namespace.is_empty() {
            format!("{plugin_name}:{command_base_name}")
        } else {
            format!("{plugin_name}:{namespace}:{command_base_name}")
        }
    }
}

fn plugin_command_namespace(target_dir: &Path, base_dir: &Path) -> String {
    let Ok(relative) = target_dir.strip_prefix(base_dir) else {
        return String::new();
    };
    relative
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => part.to_str().map(ToString::to_string),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(":")
}

fn plugin_command_metadata(context: &PluginCommandLoadContext) -> SkillPluginMetadata {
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

fn plugin_data_dir_path(plugin_source: &str) -> PathBuf {
    let plugin_dir = std::env::var("POEM_CODE_PLUGIN_CACHE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| default_plugin_cache_dir());
    plugin_dir
        .join("data")
        .join(sanitize_plugin_id(plugin_source))
}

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

fn substitute_plugin_variables(value: &str, metadata: &SkillPluginMetadata) -> String {
    let mut output = value.replace("${POEM_PLUGIN_ROOT}", &metadata.root.replace('\\', "/"));
    if let Some(data_dir) = metadata.data_dir.as_ref() {
        if output.contains("${POEM_PLUGIN_DATA}") {
            output = output.replace("${POEM_PLUGIN_DATA}", &data_dir.replace('\\', "/"));
        }
    }
    output
}

fn is_markdown_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.to_ascii_lowercase().ends_with(".md"))
}

fn is_skill_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("SKILL.md"))
}

fn remember_loaded_path(path: &Path, loaded_paths: &mut HashSet<PathBuf>) -> bool {
    let identity = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    loaded_paths.insert(identity)
}

fn same_path(left: &Path, right: &Path) -> bool {
    let left = std::fs::canonicalize(left).unwrap_or_else(|_| left.to_path_buf());
    let right = std::fs::canonicalize(right).unwrap_or_else(|_| right.to_path_buf());
    left == right
}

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
    #[test]
    fn command_activation_metadata_survives_inline_and_default_directory_loading() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("commands")).unwrap();
        std::fs::write(root.path().join("commands/raw.md"), "Office file").unwrap();
        let manifest = PluginManifest::parse_manifest_text(
            r#"{"name":"demo","commands":{
            "office":{"source":"./commands/raw.md","activateMcp":["host"]},
            "slides":{"content":"Slides","activateMcp":["slides-host"]}}}"#,
        )
        .unwrap();
        let commands = load_plugin_commands(&context(root.path(), manifest)).unwrap();
        assert_eq!(commands.len(), 2);
        for (name, target) in [("demo:office", "host"), ("demo:slides", "slides-host")] {
            let command = commands.iter().find(|c| c.name == name).unwrap();
            assert_eq!(
                command.plugin.as_ref().unwrap().command_mcp_servers,
                [target]
            );
        }
    }

    #[test]
    fn command_help_follows_the_active_app_locale() {
        let root = tempfile::tempdir().unwrap();
        let manifest = PluginManifest::parse_manifest_text(r#"{"name":"demo","commands":{"cae":{
            "content":"Run CAE planning.",
            "description":{"zh-CN":"根据任务选择合适的 CAE 工具和技能。","en-US":"Choose suitable CAE tools and skills for the task."},
            "argumentHint":{"zh-CN":"[分析任务]","en-US":"[analysis task]"}
        }}}"#).unwrap();
        let mut load = context(root.path(), manifest.clone());
        load.locale = "zh-CN".into();
        let zh = load_plugin_commands(&load).unwrap();
        assert_eq!(zh[0].description, "根据任务选择合适的 CAE 工具和技能。");
        assert_eq!(zh[0].argument_hint.as_deref(), Some("[分析任务]"));

        load.locale = "en-US".into();
        let en = load_plugin_commands(&load).unwrap();
        assert_eq!(
            en[0].description,
            "Choose suitable CAE tools and skills for the task."
        );
        assert_eq!(en[0].argument_hint.as_deref(), Some("[analysis task]"));
    }

    fn context(root: &Path, manifest: PluginManifest) -> PluginCommandLoadContext {
        PluginCommandLoadContext {
            plugin_name: "demo".to_string(),
            source_name: "demo@inline".to_string(),
            plugin_root: root.to_path_buf(),
            manifest,
            locale: "en-US".into(),
            option_values: BTreeMap::new(),
            secure_option_values: BTreeMap::new(),
        }
    }

    fn manifest() -> PluginManifest {
        PluginManifest::new("demo", "1.0.0", "index.js", Vec::new()).unwrap()
    }

    #[test]
    fn command_budget_bounds_file_reads_and_combined_sources() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("office.md");
        std::fs::write(&file, "x".repeat(MAX_COMMAND_SOURCE_BYTES)).unwrap();
        let mut budget = CommandLoadBudget::default();
        assert_eq!(
            read_command_source(&file, &mut budget).unwrap().len(),
            MAX_COMMAND_SOURCE_BYTES
        );
        for _ in 1..8 {
            budget.source(MAX_COMMAND_SOURCE_BYTES).unwrap();
        }
        assert!(budget.source(1).is_err());
        std::fs::write(&file, "x".repeat(MAX_COMMAND_SOURCE_BYTES + 1)).unwrap();
        assert!(read_command_source(&file, &mut CommandLoadBudget::default()).is_err());
        let mut scan = CommandLoadBudget::default();
        for _ in 0..MAX_COMMAND_SCAN_ENTRIES {
            scan.entry().unwrap();
        }
        assert!(scan.entry().is_err());
    }

    #[test]
    fn command_budget_rejects_excess_commands_and_directory_depth() {
        let root = tempfile::tempdir().unwrap();
        let commands = root.path().join("commands");
        std::fs::create_dir(&commands).unwrap();
        for index in 0..MAX_PLUGIN_COMMANDS {
            std::fs::write(commands.join(format!("c{index}.md")), "Command").unwrap();
        }
        let context = context(root.path(), manifest());
        assert_eq!(
            load_plugin_commands(&context).unwrap().len(),
            MAX_PLUGIN_COMMANDS
        );
        std::fs::write(commands.join("extra.md"), "Command").unwrap();
        assert!(
            load_plugin_commands(&context)
                .unwrap_err()
                .to_string()
                .contains("count exceeds")
        );
        let deep = tempfile::tempdir().unwrap();
        let mut path = deep.path().join("commands");
        for _ in 0..=MAX_COMMAND_DIRECTORY_DEPTH {
            path = path.join("x");
        }
        std::fs::create_dir_all(&path).unwrap();
        let context = super::tests::context(deep.path(), manifest());
        assert!(
            load_plugin_commands(&context)
                .unwrap_err()
                .to_string()
                .contains("depth exceeds")
        );
    }

    #[test]
    fn command_budget_is_shared_between_directory_and_inline_declarations() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("commands")).unwrap();
        for index in 0..8 {
            std::fs::write(
                root.path().join(format!("commands/c{index}.md")),
                "x".repeat(MAX_COMMAND_SOURCE_BYTES),
            )
            .unwrap();
        }
        let manifest = PluginManifest::parse_manifest_text(
            r#"{"name":"demo","commands":{"extra":{"content":"one extra byte"}}}"#,
        )
        .unwrap();
        let error = load_plugin_commands(&context(root.path(), manifest))
            .unwrap_err()
            .to_string();
        assert!(error.contains("8 MiB combined"), "{error}");
    }

    #[test]
    fn command_discovery_preserves_data_placeholder_without_creating_directory() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("commands")).unwrap();
        std::fs::write(
            root.path().join("commands/office.md"),
            "Office data: ${POEM_PLUGIN_DATA}",
        )
        .unwrap();
        let mut context = context(root.path(), manifest());
        context.source_name = format!(
            "readonly-{}",
            root.path().file_name().unwrap().to_string_lossy()
        );
        let expected = plugin_data_dir_path(&context.source_name);
        assert!(!expected.exists());
        let commands = load_plugin_commands(&context).unwrap();
        assert_eq!(commands.len(), 1);
        assert_eq!(
            commands[0].plugin.as_ref().unwrap().data_dir.as_deref(),
            Some(expected.to_string_lossy().as_ref())
        );
        assert!(
            !expected.exists(),
            "Reading command declarations must not allocate plugin data"
        );
    }

    #[test]
    fn plugin_commands_load_default_directory_names_like_ts() {
        let root = std::env::temp_dir().join(format!(
            "poem-plugin-commands-default-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("commands/team/backend")).unwrap();
        std::fs::write(
            root.join("commands/lint.md"),
            "---\ndescription: Lint code\n---\nRun lint.",
        )
        .unwrap();
        std::fs::write(
            root.join("commands/team/backend/deploy.MD"),
            "# Deploy\nDeploy prompt.",
        )
        .unwrap();

        let commands = load_plugin_commands(&context(&root, manifest())).unwrap();

        assert_eq!(
            commands
                .iter()
                .map(|command| command.name.as_str())
                .collect::<Vec<_>>(),
            vec!["demo:lint", "demo:team:backend:deploy"]
        );
        assert_eq!(commands[0].description, "Lint code");
        assert_eq!(commands[0].loaded_from, SkillLoadedFrom::Unknown);
        assert_eq!(
            commands[0].path, None,
            "TS plugin commands do not prepend skill base directory metadata"
        );
        assert_eq!(commands[1].description, "Deploy");

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn plugin_commands_skill_md_takes_directory_precedence_like_ts() {
        let root =
            std::env::temp_dir().join(format!("poem-plugin-commands-skill-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("commands/review")).unwrap();
        std::fs::write(root.join("commands/review/a.md"), "Ignored.").unwrap();
        std::fs::write(
            root.join("commands/review/SKILL.md"),
            "---\ndescription: Review skill\n---\nReview prompt.",
        )
        .unwrap();

        let commands = load_plugin_commands(&context(&root, manifest())).unwrap();

        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].name, "demo:review");
        assert_eq!(commands[0].description, "Review skill");
        assert_eq!(commands[0].loaded_from, SkillLoadedFrom::Plugin);
        assert!(
            commands[0]
                .path
                .as_deref()
                .is_some_and(|path| path.ends_with("SKILL.md"))
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn plugin_commands_manifest_file_metadata_overrides_like_ts() {
        let root = std::env::temp_dir().join(format!(
            "poem-plugin-commands-metadata-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("cmd")).unwrap();
        std::fs::write(
            root.join("cmd/about.md"),
            "---\ndescription: Original\nallowed-tools: Read\n---\nAbout prompt.",
        )
        .unwrap();
        let mut manifest = manifest();
        manifest.commands.paths = vec!["./cmd/about.md".to_string()];
        manifest.commands.metadata.insert(
            "about-plugin".to_string(),
            CommandMetadata {
                source: Some("./cmd/about.md".to_string()),
                activate_mcp: Vec::new(),
                content: None,
                description: Some("Override description".to_string()),
                description_i18n: BTreeMap::new(),
                argument_hint: Some("[topic]".to_string()),
                argument_hint_i18n: BTreeMap::new(),
                model: Some("sonnet".to_string()),
                allowed_tools: vec!["Bash(cat ${POEM_PLUGIN_ROOT}/README.md)".to_string()],
            },
        );

        let commands = load_plugin_commands(&context(&root, manifest)).unwrap();

        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].name, "demo:about-plugin");
        assert_eq!(commands[0].description, "Override description");
        assert_eq!(commands[0].argument_hint.as_deref(), Some("[topic]"));
        assert_eq!(commands[0].model.as_deref(), Some("sonnet"));
        assert_eq!(
            commands[0].allowed_tools,
            vec![format!(
                "Bash(cat {}/README.md)",
                root.to_string_lossy().replace('\\', "/")
            )]
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn plugin_commands_metadata_source_loads_without_paths_like_ts_loader() {
        let root = std::env::temp_dir().join(format!(
            "poem-plugin-commands-source-only-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("cmd")).unwrap();
        std::fs::write(root.join("cmd/run.md"), "# Run\nRun prompt.").unwrap();
        let mut manifest = manifest();
        manifest.commands.metadata.insert(
            "run-task".to_string(),
            CommandMetadata {
                source: Some("./cmd/run.md".to_string()),
                activate_mcp: Vec::new(),
                content: None,
                description: Some("Run from metadata source".to_string()),
                description_i18n: BTreeMap::new(),
                argument_hint: None,
                argument_hint_i18n: BTreeMap::new(),
                model: None,
                allowed_tools: Vec::new(),
            },
        );

        let commands = load_plugin_commands(&context(&root, manifest)).unwrap();

        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].name, "demo:run-task");
        assert_eq!(commands[0].description, "Run from metadata source");

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn plugin_commands_inline_content_and_data_allowed_tools_like_ts() {
        let root = tempfile::tempdir().unwrap();
        let mut manifest = manifest();
        manifest.commands.metadata.insert(
            "diagnose".to_string(),
            CommandMetadata {
                source: None,
                activate_mcp: Vec::new(),
                content: Some("# Diagnose\nRun diagnostics.".to_string()),
                description: Some("Inline diagnostics".to_string()),
                description_i18n: BTreeMap::new(),
                argument_hint: None,
                argument_hint_i18n: BTreeMap::new(),
                model: None,
                allowed_tools: vec!["Bash(ls ${POEM_PLUGIN_DATA})".to_string()],
            },
        );

        let mut context = context(root.path(), manifest);
        context.source_name = format!(
            "inline-{}",
            root.path().file_name().unwrap().to_string_lossy()
        );
        let expected_data_dir = plugin_data_dir_path(&context.source_name);
        assert!(!expected_data_dir.exists());
        let commands = load_plugin_commands(&context).unwrap();

        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].name, "demo:diagnose");
        assert_eq!(commands[0].description, "Inline diagnostics");
        let tool = commands[0].allowed_tools.first().unwrap();
        let data_path = tool
            .strip_prefix("Bash(ls ")
            .and_then(|value| value.strip_suffix(')'))
            .map(PathBuf::from)
            .unwrap();
        assert_eq!(data_path, expected_data_dir);
        assert_eq!(
            commands[0].plugin.as_ref().unwrap().data_dir.as_deref(),
            Some(expected_data_dir.to_string_lossy().as_ref())
        );
        assert!(
            !data_path.exists(),
            "Expanding an allowed-tool declaration must not allocate plugin data"
        );
    }
}
