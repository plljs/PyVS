use crate::SkillError;
use poem_i18n::{t, t_with_params};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

/// 技能定义。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skill {
    pub name: String,
    pub display_name: Option<String>,
    pub description: String,
    pub has_user_specified_description: bool,
    pub loaded_from: SkillLoadedFrom,
    pub when_to_use: Option<String>,
    pub model: Option<String>,
    pub effort: Option<SkillEffort>,
    pub execution_context: Option<SkillExecutionContext>,
    pub agent: Option<String>,
    pub shell: Option<SkillShell>,
    pub triggers: Vec<String>,
    pub allowed_tools: Vec<String>,
    pub argument_hint: Option<String>,
    pub argument_names: Vec<String>,
    pub paths: Option<Vec<String>>,
    /// 依赖的其他技能名称。
    /// 支持格式: `depends-on: core-utils` 或 `depends-on: [core-utils, git-tools(optional)]`
    pub dependencies: Vec<String>,
    pub injection: String,
    pub injection_mode: InjectionMode,
    pub source_file: Option<String>,
    pub path: Option<String>,
    pub plugin: Option<SkillPluginMetadata>,
    /// Local lease identity captured when reading an MCP skill, never publisher supplied.
    #[serde(default)]
    pub mcp_source: Option<SkillMcpSource>,
    pub is_enabled: bool,
    pub user_invocable: bool,
    pub disable_model_invocation: bool,

    /// Skill scope — 控制加载优先级、可见性与权限边界。
    ///
    /// 层级关系（从低到高）：
    ///
    /// `System < User < Repo < Admin`
    ///
    /// - **System**: 编译期嵌入到二进制的系统级技能，最高优先级，不可被
    ///   用户覆盖；加载时做指纹校验。
    /// - **User**: 用户自定义技能（`~/.poem/skills/`），覆盖 System 同名项。
    /// - **Repo**: 仓库级技能（当前 workspace 目录下的 `.poem/skills/`），
    ///   优先级高于 User。
    /// - **Admin**: 管理员显式注入的技能，最高优先级，全局可见，通常用于
    ///   企业级管控。
    pub scope: SkillScope,
}

/// 技能 scope 层级。
///
/// 定义了技能的加载优先级、可见性边界和覆盖关系。
/// 层级从低到高：`System` < `User` < `Repo` < `Admin`。
///
/// 对齐 Codex `core-skills/src/loader.rs` 的 scope 设计：
/// - `System` — 编译期嵌入，启动时指纹校验增量更新
/// - `User` — 用户配置目录技能
/// - `Repo` — 仓库上下文技能
/// - `Admin` — 管理员注入技能
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize)]
pub enum SkillScope {
    /// 编译期嵌入到二进制文件，最高优先级，指纹校验，不可覆盖。
    System,
    /// 用户自定义技能，可覆盖 System 同名项。
    #[default]
    User,
    /// 仓库级技能，可覆盖 User 同名项。
    Repo,
    /// 管理员注入技能，最高优先级，全局可见。
    Admin,
}

impl SkillScope {
    /// 返回 scope 的 display 字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::System => "system",
            Self::User => "user",
            Self::Repo => "repo",
            Self::Admin => "admin",
        }
    }

    /// 从字符串解析 scope；无效输入回退 `User`。
    pub fn from_str(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "system" => Self::System,
            "repo" => Self::Repo,
            "admin" => Self::Admin,
            _ => Self::User,
        }
    }
}

impl std::fmt::Display for SkillScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// plugin skill 的运行时替换元数据。
///
/// TS plugin skill prompt 展开时会替换 `${POEM_PLUGIN_ROOT}`、
/// `${POEM_PLUGIN_DATA}` 和 `${user_config.KEY}`。这些值来自插件加载器，
/// 不能由通用 SkillTool 从路径猜测，因此以可选元数据随 plugin skill 传递。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillPluginMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_command_binding: Option<RuntimeCommandBinding>,
    /// Host-loaded command activation targets. Generic Skill invocation never starts these.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command_mcp_servers: Vec<String>,
    /// Opaque host receipt revision captured while loading the prompt. Not an authentication claim.
    #[serde(default)]
    pub source_revision: Option<String>,
    /// 插件安装根目录，对应 TS `${POEM_PLUGIN_ROOT}`。
    pub root: String,
    /// 插件存储 ID，对应 TS `plugin.source`；存在时可解析 `${POEM_PLUGIN_DATA}`。
    pub source: Option<String>,
    /// 插件持久数据目录，对应 TS `${POEM_PLUGIN_DATA}`。
    pub data_dir: Option<String>,
    /// manifest userConfig 与已保存 option 的内容安全视图。
    pub user_config: Vec<SkillPluginUserConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillMcpSource {
    pub server_name: String,
    pub lease_token: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeCommandBinding {
    pub path: String,
    pub name: String,
    pub revision: String,
    pub owner_revision: String,
}

/// 单个 plugin userConfig 项的 prompt-safe 替换数据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillPluginUserConfig {
    /// userConfig key。
    pub key: String,
    /// 非敏感已保存值；缺失时未知引用保持 literal。
    pub value: Option<String>,
    /// 是否为敏感配置；敏感项不会进入模型上下文。
    pub sensitive: bool,
}

/// 技能 frontmatter 的 effort 覆盖。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SkillEffort {
    Level(String),
    Numeric(i64),
}

/// 技能来源。
///
/// 对齐 TS `LoadedFrom` 字段；其中 `Mcp` 是安全边界，MCP 技能来自远端且
/// markdown 正文中的 shell 注入必须跳过执行。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SkillLoadedFrom {
    #[default]
    Unknown,
    Skills,
    CommandsDeprecated,
    Plugin,
    Mcp,
}

impl SkillLoadedFrom {
    /// 返回 TS `LoadedFrom` 字段的稳定字符串。
    ///
    /// `Unknown` 表示当前 Rust 调用点还没有接入对应 loader，不对应 TS 中的
    /// 已知来源值，因此返回空字符串，避免误归类为可展示或远端技能。
    pub fn as_ts_str(self) -> &'static str {
        match self {
            Self::Unknown => "",
            Self::Skills => "skills",
            Self::CommandsDeprecated => "commands_DEPRECATED",
            Self::Plugin => "plugin",
            Self::Mcp => "mcp",
        }
    }
}

/// 技能 frontmatter 的执行上下文。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SkillExecutionContext {
    Fork,
}

/// 技能 markdown `!` shell 块执行使用的 shell。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SkillShell {
    Bash,
    PowerShell,
}

/// 注入模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InjectionMode {
    /// 追加到上下文末尾。
    Append,
    /// 预置到上下文开头。
    Prepend,
    /// 替换上下文。
    Replace,
}

impl Skill {
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        triggers: Vec<String>,
        injection: impl Into<String>,
    ) -> Result<Self, SkillError> {
        let skill = Self {
            name: name.into(),
            display_name: None,
            description: description.into(),
            has_user_specified_description: false,
            loaded_from: SkillLoadedFrom::Unknown,
            when_to_use: None,
            model: None,
            effort: None,
            execution_context: None,
            agent: None,
            shell: None,
            triggers,
            allowed_tools: Vec::new(),
            argument_hint: None,
            argument_names: Vec::new(),
            paths: None,
            dependencies: Vec::new(),
            injection: injection.into(),
            injection_mode: InjectionMode::Append,
            source_file: None,
            path: None,
            plugin: None,
            mcp_source: None,
            is_enabled: true,
            user_invocable: true,
            disable_model_invocation: false,
            scope: SkillScope::default(),
        };
        validate_skill_name(&skill.name)?;
        if skill.injection.trim().is_empty() {
            return Err(SkillError::InvalidInput {
                reason: t("skills.nameAndInjectionTextCannotBeEmpty").to_string(),
            });
        }
        Ok(skill)
    }

    /// 从 `SKILL.md` 文本解析技能。
    pub fn parse_skill_md(source: &str) -> Result<Self, SkillError> {
        Self::parse_skill_md_with_name(source, None)
    }

    /// 按 TS `loadSkillsFromSkillsDir` 的目录格式解析 `SKILL.md`。
    ///
    /// 旧 TS 以 `skill-name/SKILL.md` 的目录名作为命令名，frontmatter 中的
    /// `name` 只作为展示名；正文内容才是注入给模型的 prompt。
    pub fn parse_skill_md_with_name(
        source: &str,
        resolved_name: Option<&str>,
    ) -> Result<Self, SkillError> {
        Self::parse_skill_md_with_name_and_description_fallback(source, resolved_name, "Skill")
    }

    /// 按调用方指定的 TS fallback label 解析 `SKILL.md`。
    ///
    /// 旧版 TS 在不同来源使用不同默认描述：普通 skills 使用 `Skill`，旧
    /// `/commands/` 使用 `Custom command`，plugin skills 使用 `Plugin skill`。
    /// 该入口只改变没有 frontmatter description 且正文无法提取描述时的默认文案，
    /// 其余 frontmatter、正文、命名规则保持与 `parse_skill_md_with_name` 一致。
    pub fn parse_skill_md_with_name_and_description_fallback(
        source: &str,
        resolved_name: Option<&str>,
        description_fallback_label: &str,
    ) -> Result<Self, SkillError> {
        if let Some((frontmatter, markdown_content)) = split_frontmatter(source) {
            let name = resolved_name
                .map(ToString::to_string)
                .or_else(|| frontmatter.get("name").cloned())
                .unwrap_or_else(|| "skill".to_string());
            let has_user_specified_description = frontmatter
                .get("description")
                .and_then(|value| non_empty_frontmatter_string(value))
                .is_some();
            let description = frontmatter
                .get("description")
                .and_then(|value| non_empty_frontmatter_string(value))
                .cloned()
                .or_else(|| {
                    extract_description_from_markdown(markdown_content, description_fallback_label)
                })
                .unwrap_or_default();
            let mut skill = Self::new(
                name,
                description,
                frontmatter
                    .get("triggers")
                    .map(|value| split_frontmatter_list(value))
                    .unwrap_or_default(),
                markdown_content.trim(),
            )?;
            skill.display_name = frontmatter.get("name").cloned();
            skill.has_user_specified_description = has_user_specified_description;
            skill.when_to_use = frontmatter.get("when_to_use").cloned();
            skill.model = frontmatter.get("model").and_then(|value| {
                let trimmed = value.trim();
                if trimmed.is_empty() || trimmed == "inherit" {
                    None
                } else {
                    Some(trimmed.to_string())
                }
            });
            skill.effort = frontmatter
                .get("effort")
                .and_then(|value| parse_skill_effort_frontmatter(value));
            skill.execution_context = frontmatter
                .get("context")
                .and_then(|value| parse_skill_execution_context_frontmatter(value));
            skill.agent = frontmatter
                .get("agent")
                .and_then(|value| non_empty_frontmatter_string(value))
                .cloned();
            skill.shell = frontmatter
                .get("shell")
                .and_then(|value| parse_skill_shell_frontmatter(value));
            skill.allowed_tools = frontmatter
                .get("allowed-tools")
                .map(|value| parse_allowed_tools_frontmatter(value))
                .unwrap_or_default();
            skill.argument_hint = frontmatter.get("argument-hint").cloned();
            skill.argument_names = frontmatter
                .get("arguments")
                .map(|value| parse_argument_names_frontmatter(value))
                .unwrap_or_default();
            skill.paths = frontmatter
                .get("paths")
                .and_then(|value| parse_skill_paths(value));
            // 从 frontmatter 解析依赖项
            // 支持: depends-on: core-utils 或 depends-on: [core-utils, git-tools(optional)]
            skill.dependencies = frontmatter
                .get("depends-on")
                .map(|value| parse_dependencies_frontmatter(value))
                .unwrap_or_default();
            skill.user_invocable = frontmatter
                .get("user-invocable")
                .map(|value| parse_frontmatter_bool(value))
                .unwrap_or(true);
            skill.disable_model_invocation = frontmatter
                .get("disable-model-invocation")
                .map(|value| parse_frontmatter_bool(value))
                .unwrap_or(false);
            // 从 frontmatter 解析作用域；默认为 SkillScope::User。
            // 与 Codex 四层作用域层次结构对齐（System/User/Repo/Admin）。
            skill.scope = frontmatter
                .get("scope")
                .map(|value| SkillScope::from_str(value.trim()))
                .unwrap_or_default();
            if let Some(mode) = frontmatter.get("injection") {
                skill.injection_mode = parse_injection_mode(mode).unwrap_or(InjectionMode::Append);
            }
            return Ok(skill);
        }

        let name = resolved_name
            .map(ToString::to_string)
            .or_else(|| {
                source
                    .lines()
                    .find_map(|line| line.strip_prefix("# ").map(str::trim))
                    .map(ToString::to_string)
            })
            .unwrap_or_else(|| "skill".to_string());
        let description = source
            .lines()
            .find_map(|line| line.strip_prefix("Description:").map(str::trim))
            .map(ToString::to_string)
            .or_else(|| extract_description_from_markdown(source, description_fallback_label))
            .unwrap_or_default();
        let triggers = source
            .lines()
            .find_map(|line| line.strip_prefix("Triggers:").map(str::trim))
            .map(|line| {
                line.split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let injection_mode = source
            .lines()
            .find_map(|line| line.strip_prefix("Injection:").map(str::trim))
            .and_then(|mode| match mode.to_ascii_lowercase().as_str() {
                "prepend" => Some(InjectionMode::Prepend),
                "append" => Some(InjectionMode::Append),
                "replace" => Some(InjectionMode::Replace),
                _ => None,
            })
            .unwrap_or(InjectionMode::Append);
        let injection = source
            .lines()
            .filter(|line| {
                !line.starts_with("# ")
                    && !line.starts_with("Description:")
                    && !line.starts_with("Triggers:")
                    && !line.starts_with("Injection:")
            })
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string();
        let mut skill = Self::new(name, description, triggers, injection)?;
        skill.injection_mode = injection_mode;
        Ok(skill)
    }
}

/// 验证 discovery、缓存和注册表共享的逻辑标识符。
/// 单个 skill 文件（SKILL.md / 旧版 commands markdown）允许的最大字节数（256 KiB）。
///
/// 正文会整段作为用户消息注入，超过此上限的文件会被拒绝加载，避免异常大文件撑爆上下文。
pub const MAX_SKILL_FILE_BYTES: u64 = 256 * 1024;

/// 检查 skill 文件大小，超过 [`MAX_SKILL_FILE_BYTES`] 时返回错误并记录 warn 日志。
fn check_skill_file_size(path: &Path) -> Result<(), SkillError> {
    let len = std::fs::metadata(path)
        .map_err(|error| SkillError::InvalidInput {
            reason: error.to_string(),
        })?
        .len();
    if len > MAX_SKILL_FILE_BYTES {
        tracing::warn!(
            path = %path.display(),
            size = len,
            limit = MAX_SKILL_FILE_BYTES,
            "skipping skill file larger than size limit"
        );
        return Err(SkillError::InvalidInput {
            reason: format!(
                "skill file {} is {len} bytes, exceeds limit of {MAX_SKILL_FILE_BYTES} bytes",
                path.display()
            ),
        });
    }
    Ok(())
}

pub(crate) fn validate_skill_name(name: &str) -> Result<(), SkillError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || matches!(trimmed, "." | "..")
        || trimmed
            .chars()
            .any(|character| character.is_control() || matches!(character, '/' | '\\'))
    {
        return Err(SkillError::InvalidInput {
            reason: format!("invalid skill name: {name:?}"),
        });
    }
    Ok(())
}

fn parse_injection_mode(mode: &str) -> Option<InjectionMode> {
    match mode.trim().to_ascii_lowercase().as_str() {
        "prepend" => Some(InjectionMode::Prepend),
        "append" => Some(InjectionMode::Append),
        "replace" => Some(InjectionMode::Replace),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LegacyCommandMarkdownFile {
    path: PathBuf,
    is_skill_file: bool,
}

fn collect_legacy_command_markdown_files(
    dir: &Path,
) -> Result<Vec<LegacyCommandMarkdownFile>, SkillError> {
    let mut files = Vec::new();
    let mut visited_dirs = HashSet::new();
    collect_legacy_command_markdown_files_inner(dir, &mut files, &mut visited_dirs)?;
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}

fn collect_legacy_command_markdown_files_inner(
    dir: &Path,
    files: &mut Vec<LegacyCommandMarkdownFile>,
    visited_dirs: &mut HashSet<PathBuf>,
) -> Result<(), SkillError> {
    if !dir.is_dir() {
        return Ok(());
    }
    if let Ok(canonical_dir) = std::fs::canonicalize(dir)
        && !visited_dirs.insert(canonical_dir)
    {
        return Ok(());
    }
    let entry = dir.join("SKILL.md");
    if entry.is_file() {
        files.push(LegacyCommandMarkdownFile {
            path: entry,
            is_skill_file: true,
        });
        return Ok(());
    }
    let entries = std::fs::read_dir(dir).map_err(|error| SkillError::InvalidInput {
        reason: t_with_params(
            "skills.cannotReadLegacyCommandsDir",
            &[("error", &error.to_string())],
        ),
    })?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        if metadata.is_dir() {
            collect_legacy_command_markdown_files_inner(&path, files, visited_dirs)?;
            continue;
        }
        if !metadata.is_file() {
            continue;
        }
        if path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension == "md")
        {
            let is_skill_file = is_legacy_skill_file(&path);
            files.push(LegacyCommandMarkdownFile {
                path,
                is_skill_file,
            });
        }
    }
    Ok(())
}

fn transform_legacy_command_skill_files(
    files: Vec<LegacyCommandMarkdownFile>,
) -> Vec<LegacyCommandMarkdownFile> {
    let mut files_by_dir: HashMap<PathBuf, Vec<LegacyCommandMarkdownFile>> = HashMap::new();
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

fn legacy_command_name(file_path: &Path, base_dir: &Path, is_skill_file: bool) -> String {
    if is_skill_file {
        let skill_directory = file_path.parent().unwrap_or(base_dir);
        let parent_of_skill_dir = skill_directory.parent().unwrap_or(base_dir);
        let command_base_name = skill_directory
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("skill");
        let namespace = legacy_command_namespace(parent_of_skill_dir, base_dir);
        if namespace.is_empty() {
            command_base_name.to_string()
        } else {
            format!("{namespace}:{command_base_name}")
        }
    } else {
        let file_directory = file_path.parent().unwrap_or(base_dir);
        let command_base_name = file_path
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or("command");
        let namespace = legacy_command_namespace(file_directory, base_dir);
        if namespace.is_empty() {
            command_base_name.to_string()
        } else {
            format!("{namespace}:{command_base_name}")
        }
    }
}

fn legacy_command_namespace(target_dir: &Path, base_dir: &Path) -> String {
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

fn is_legacy_skill_file(file_path: &Path) -> bool {
    file_path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("skill.md"))
}

fn split_frontmatter(source: &str) -> Option<(HashMap<String, String>, &str)> {
    let mut lines = source.lines();
    if lines.next()?.trim() != "---" {
        return None;
    }

    let mut frontmatter = HashMap::new();
    let mut pending_list_key: Option<String> = None;
    let mut pending_list_items: Vec<String> = Vec::new();
    let mut body_start = None;
    let mut offset = 0;
    // Use real byte lengths (including the `\n` / `\r\n` terminator) so `body_start` is exact
    // for CRLF files; `str::lines()` strips `\r` and would undercount by one byte per line.
    for raw_line in source.split_inclusive('\n') {
        let line_len = raw_line.len();
        let line = raw_line.trim_end_matches(['\r', '\n']);
        if offset == 0 {
            offset += line_len;
            continue;
        }
        if line.trim() == "---" {
            flush_frontmatter_list(
                &mut frontmatter,
                &mut pending_list_key,
                &mut pending_list_items,
            );
            body_start = Some(offset + line_len);
            break;
        }

        let trimmed = line.trim();
        if let Some(key) = pending_list_key.as_ref() {
            if line.starts_with(' ') || line.starts_with('\t') || trimmed.starts_with('-') {
                if let Some(item) = parse_frontmatter_list_item(trimmed) {
                    pending_list_items.push(item);
                }
                offset += line_len;
                continue;
            }
            let key = key.clone();
            frontmatter.insert(key, format_frontmatter_list(&pending_list_items));
            pending_list_key = None;
            pending_list_items.clear();
        }

        if let Some((key, value)) = line.split_once(':') {
            let key = key.trim().to_string();
            let value = value.trim();
            if value.is_empty() {
                pending_list_key = Some(key);
                pending_list_items.clear();
                offset += line_len;
                continue;
            }
            frontmatter.insert(key, trim_frontmatter_scalar(value).to_string());
        }
        offset += line_len;
    }

    let body_start = body_start?;
    let body = source.get(body_start..).unwrap_or_default();
    Some((frontmatter, body))
}

fn flush_frontmatter_list(
    frontmatter: &mut HashMap<String, String>,
    pending_list_key: &mut Option<String>,
    pending_list_items: &mut Vec<String>,
) {
    if let Some(key) = pending_list_key.take() {
        frontmatter.insert(key, format_frontmatter_list(pending_list_items));
        pending_list_items.clear();
    }
}

fn non_empty_frontmatter_string(value: &String) -> Option<&String> {
    if value.trim().is_empty() {
        None
    } else {
        Some(value)
    }
}

fn parse_frontmatter_list_item(trimmed_line: &str) -> Option<String> {
    trimmed_line
        .strip_prefix('-')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(trim_frontmatter_scalar)
        .map(ToString::to_string)
}

fn trim_frontmatter_scalar(value: &str) -> &str {
    value.trim().trim_matches('"').trim_matches('\'')
}

fn format_frontmatter_list(items: &[String]) -> String {
    items.join(",")
}

fn split_frontmatter_list(value: &str) -> Vec<String> {
    let trimmed = value.trim();
    let trimmed = trimmed
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(trimmed);
    trimmed
        .split(',')
        .map(|item| item.trim().trim_matches('"').trim_matches('\''))
        .filter(|item| !item.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn parse_allowed_tools_frontmatter(value: &str) -> Vec<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let trimmed = trimmed
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(trimmed);
    let tools = parse_tool_list_from_cli_like_ts(&[trimmed]);
    if tools.iter().any(|tool| tool == "*") {
        vec!["*".to_string()]
    } else {
        tools
    }
}

fn parse_argument_names_frontmatter(value: &str) -> Vec<String> {
    split_frontmatter_list(value)
        .into_iter()
        .flat_map(|item| {
            item.split_whitespace()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        })
        .filter(|name| {
            let trimmed = name.trim();
            !trimmed.is_empty() && !trimmed.chars().all(|ch| ch.is_ascii_digit())
        })
        .collect()
}

fn parse_skill_effort_frontmatter(value: &str) -> Option<SkillEffort> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if matches!(lower.as_str(), "low" | "medium" | "high" | "max") {
        return Some(SkillEffort::Level(lower));
    }
    parse_ts_like_integer_prefix(&lower).map(SkillEffort::Numeric)
}

fn parse_skill_execution_context_frontmatter(value: &str) -> Option<SkillExecutionContext> {
    if value.trim() == "fork" {
        Some(SkillExecutionContext::Fork)
    } else {
        None
    }
}

fn parse_skill_shell_frontmatter(value: &str) -> Option<SkillShell> {
    match value.trim().to_ascii_lowercase().as_str() {
        "bash" => Some(SkillShell::Bash),
        "powershell" => Some(SkillShell::PowerShell),
        _ => None,
    }
}

fn parse_ts_like_integer_prefix(value: &str) -> Option<i64> {
    let bytes = value.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let mut end = 0usize;
    if bytes[end] == b'+' || bytes[end] == b'-' {
        end += 1;
    }
    let digit_start = end;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    if end == digit_start {
        return None;
    }
    value[..end].parse::<i64>().ok()
}

fn parse_tool_list_from_cli_like_ts(values: &[&str]) -> Vec<String> {
    let mut result = Vec::new();
    for value in values {
        if value.is_empty() {
            continue;
        }

        let mut current = String::new();
        let mut is_in_parens = false;
        for ch in value.chars() {
            match ch {
                '(' => {
                    is_in_parens = true;
                    current.push(ch);
                }
                ')' => {
                    is_in_parens = false;
                    current.push(ch);
                }
                ',' if !is_in_parens => push_tool_part(&mut result, &mut current),
                ' ' if !is_in_parens => push_tool_part(&mut result, &mut current),
                _ => current.push(ch),
            }
        }
        push_tool_part(&mut result, &mut current);
    }
    result
}

fn push_tool_part(result: &mut Vec<String>, current: &mut String) {
    let trimmed = current.trim().trim_matches('"').trim_matches('\'');
    if !trimmed.is_empty() {
        result.push(trimmed.to_string());
    }
    current.clear();
}

fn parse_skill_paths(value: &str) -> Option<Vec<String>> {
    let patterns = split_path_in_frontmatter(value)
        .into_iter()
        .map(|pattern| {
            pattern
                .strip_suffix("/**")
                .map_or(pattern.clone(), ToString::to_string)
        })
        .filter(|pattern| !pattern.is_empty())
        .collect::<Vec<_>>();

    if patterns.is_empty() || patterns.iter().all(|pattern| pattern == "**") {
        None
    } else {
        Some(patterns)
    }
}

/// 从 frontmatter 解析依赖。
///
/// 支持格式：
/// - `depends-on: core-utils`
/// - `depends-on: [core-utils, git-tools]`
/// - `depends-on: core-utils(>=1.0), git-tools(optional)`
fn parse_dependencies_frontmatter(value: &str) -> Vec<String> {
    let trimmed = value.trim();
    let trimmed = trimmed
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .unwrap_or(trimmed);

    let mut deps = Vec::new();
    for part in trimmed.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }

        // Extract dependency name, stripping optional/version markers
        // Examples: "core-utils", "git-tools(optional)", "base(>=1.0)"
        let name = part.split('(').next().unwrap_or(part).trim();

        if !name.is_empty() {
            deps.push(name.to_string());
        }
    }

    deps
}

fn split_path_in_frontmatter(value: &str) -> Vec<String> {
    let trimmed = value.trim();
    let trimmed = trimmed
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(trimmed);

    let mut parts = Vec::new();
    let mut current = String::new();
    let mut brace_depth = 0usize;

    for ch in trimmed.chars() {
        match ch {
            '{' => {
                brace_depth += 1;
                current.push(ch);
            }
            '}' => {
                brace_depth = brace_depth.saturating_sub(1);
                current.push(ch);
            }
            ',' if brace_depth == 0 => {
                push_path_part(&mut parts, &current);
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    push_path_part(&mut parts, &current);

    parts
        .into_iter()
        .flat_map(|pattern| expand_braces(&pattern))
        .collect()
}

fn push_path_part(parts: &mut Vec<String>, value: &str) {
    let trimmed = value.trim().trim_matches('"').trim_matches('\'');
    if !trimmed.is_empty() {
        parts.push(trimmed.to_string());
    }
}

fn expand_braces(pattern: &str) -> Vec<String> {
    let Some(open) = pattern.find('{') else {
        return vec![pattern.to_string()];
    };
    let Some(close_offset) = pattern[open + 1..].find('}') else {
        return vec![pattern.to_string()];
    };
    let close = open + 1 + close_offset;
    let prefix = &pattern[..open];
    let alternatives = &pattern[open + 1..close];
    let suffix = &pattern[close + 1..];

    alternatives
        .split(',')
        .map(str::trim)
        .flat_map(|part| expand_braces(&format!("{prefix}{part}{suffix}")))
        .collect()
}

fn parse_frontmatter_bool(value: &str) -> bool {
    value.trim().eq_ignore_ascii_case("true")
}

fn extract_description_from_markdown(markdown: &str, label: &str) -> Option<String> {
    let _ = label;
    markdown.lines().map(str::trim).find_map(|line| {
        if line.is_empty() {
            return None;
        }
        let text = line
            .strip_prefix('#')
            .map(str::trim_start)
            .unwrap_or(line)
            .to_string();
        if text.chars().count() > 100 {
            Some(text.chars().take(97).collect::<String>() + "...")
        } else {
            Some(text)
        }
    })
}

/// 同名被遮蔽的技能记录（见 [`SkillCatalog::shadowed_skills`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShadowedSkill {
    /// 技能名。
    pub name: String,
    /// 胜出（实际生效）的来源。
    pub winner_source: String,
    /// 被遮蔽的来源。
    pub shadowed_source: String,
}

fn skill_source_label(skill: &Skill) -> String {
    skill
        .source_file
        .clone()
        .or_else(|| skill.path.clone())
        .unwrap_or_else(|| format!("<{}>", skill.loaded_from.as_ts_str()))
}

/// 技能目录。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SkillCatalog {
    pub skills: Vec<Skill>,
    pub conditional_skills: Vec<Skill>,
    pub activated_conditional_skill_names: Vec<String>,
    pub checked_dynamic_skill_dirs: HashSet<PathBuf>,
    pub dynamic_skill_names: HashSet<String>,
}

impl SkillCatalog {
    pub fn add(&mut self, skill: Skill) {
        self.skills.push(skill);
    }

    /// 按 TS `getSkillDirCommands` 的 conditional skills 规则添加技能。
    ///
    /// 带 `paths` frontmatter 的技能先暂存，直到文件操作路径命中后才进入可用技能列表。
    pub fn add_loaded_skill(&mut self, skill: Skill) {
        if skill.paths.as_ref().is_some_and(|paths| !paths.is_empty())
            && !self
                .activated_conditional_skill_names
                .iter()
                .any(|name| name == &skill.name)
        {
            self.conditional_skills.push(skill);
        } else {
            self.skills.push(skill);
        }
    }

    /// 按名称查找技能，只在 `skills`（已激活/非 conditional）中查找。
    ///
    /// **同名优先级：managed > user > project，先加载者优先（first wins）。**
    /// 运行时按 managed → user → project 顺序加载，同名时返回 managed，其次 user，最后 project。
    /// 理由：项目目录来自仓库、不完全可信，不能让仓库内的同名技能遮蔽用户或托管技能。
    /// 被遮蔽的同名项可用 [`SkillCatalog::shadowed_skills`] 列出。
    /// `add` 只是 `push`，不做去重；`add_dynamic_loaded_skill` 会先移除同名旧项再加入，
    /// 因此动态发现的技能覆盖旧项（该路径不受上述加载顺序约束）。
    /// 列表展示（`dedupe_skill_listing_commands_by_name`）与此处保持同一规则。
    /// conditional skills 不参与此查找。
    pub fn find(&self, name: &str) -> Option<&Skill> {
        self.skills.iter().find(|skill| skill.name == name)
    }

    /// 列出被同名先加载技能遮蔽（不可调用）的技能，与 [`SkillCatalog::find`] 的 first-wins 规则一致。
    ///
    /// 只统计 `skills`；返回值每项为 `(name, 胜出来源路径, 被遮蔽来源路径)`，来源缺失时为 `None`。
    pub fn shadowed_skills(&self) -> Vec<ShadowedSkill> {
        let mut winners: HashMap<&str, &Skill> = HashMap::new();
        let mut shadowed = Vec::new();
        for skill in &self.skills {
            match winners.get(skill.name.as_str()) {
                None => {
                    winners.insert(skill.name.as_str(), skill);
                }
                Some(winner) => shadowed.push(ShadowedSkill {
                    name: skill.name.clone(),
                    winner_source: skill_source_label(winner),
                    shadowed_source: skill_source_label(skill),
                }),
            }
        }
        shadowed
    }

    pub fn add_from_skill_md(&mut self, source: &str) -> Result<Skill, SkillError> {
        let skill = Skill::parse_skill_md(source)?;
        self.add(skill.clone());
        Ok(skill)
    }

    /// 从 TS `/skills/` 目录格式加载技能：仅支持 `skill-name/SKILL.md`。
    pub fn load_from_dir(&mut self, dir: &Path) -> Result<usize, SkillError> {
        self.load_from_dir_with_loaded_from(dir, SkillLoadedFrom::Skills)
    }

    /// 从 TS skill 目录格式加载技能，并显式标记 `loadedFrom` 来源。
    ///
    /// 该函数复用 `/skills/` 的 `skill-name/SKILL.md` 目录扫描规则；plugin skills
    /// 和未来的 legacy/MCP 接入可指定 `Plugin`、`CommandsDeprecated` 或 `Mcp`
    /// 来源，避免在不同 loader 中复制来源标记逻辑。
    pub fn load_from_dir_with_loaded_from(
        &mut self,
        dir: &Path,
        loaded_from: SkillLoadedFrom,
    ) -> Result<usize, SkillError> {
        let mut count = 0;
        if !dir.is_dir() {
            return Ok(0);
        }
        // A package root is one skill; nested SKILL.md files are package assets.
        if dir.join("SKILL.md").is_file() {
            let file = dir.join("SKILL.md");
            check_skill_file_size(&file)?;
            let source =
                std::fs::read_to_string(&file).map_err(|error| SkillError::InvalidInput {
                    reason: error.to_string(),
                })?;
            let name = dir
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("skill");
            let mut skill = Skill::parse_skill_md_with_name(&source, Some(name))?;
            skill.source_file = Some(file.to_string_lossy().into_owned());
            skill.path = skill.source_file.clone();
            skill.loaded_from = loaded_from;
            self.add_loaded_skill(skill);
            return Ok(1);
        }
        let entries = std::fs::read_dir(dir).map_err(|e| SkillError::InvalidInput {
            reason: t_with_params("skills.cannotReadSkillsDir", &[("error", &e.to_string())]),
        })?;
        let mut entries = entries.flatten().collect::<Vec<_>>();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let skill_name = match path.file_name().and_then(|name| name.to_str()) {
                Some(name) => name,
                None => continue,
            };
            let skill_file = path.join("SKILL.md");
            let read = check_skill_file_size(&skill_file).and_then(|()| {
                std::fs::read_to_string(&skill_file).map_err(|error| SkillError::InvalidInput {
                    reason: error.to_string(),
                })
            });
            match read {
                Ok(source) => match Skill::parse_skill_md_with_name(&source, Some(skill_name)) {
                    Ok(mut skill) => {
                        skill.source_file = Some(skill_file.to_string_lossy().to_string());
                        skill.path = Some(skill_file.to_string_lossy().to_string());
                        skill.loaded_from = loaded_from;
                        self.add_loaded_skill(skill);
                        count += 1;
                    }
                    Err(error) => {
                        eprintln!(
                            "[skills] skipped invalid skill {}: {}",
                            skill_file.display(),
                            error
                        );
                    }
                },
                Err(_) => continue,
            }
        }
        Ok(count)
    }

    /// 从旧版 `/commands/` 目录加载模型可调用的 prompt skill。
    ///
    /// 对齐 TS `loadSkillsFromCommandsDir` 的文件形态：
    /// - 支持任意嵌套的普通 `.md` 文件，命名为相对路径并用 `:` 连接命名空间；
    /// - 支持目录内 `SKILL.md`，命名为该目录名，父目录作为命名空间；
    /// - 同一目录存在 `SKILL.md` 时，只加载该 `SKILL.md`，忽略同目录其他 `.md`；
    /// - 来源标记为 `commands_DEPRECATED`；
    /// - 只有 `SKILL.md` 目录格式保留 `path`，供 SkillTool 注入 base directory。
    pub fn load_legacy_commands_from_dir(&mut self, dir: &Path) -> Result<usize, SkillError> {
        let markdown_files = collect_legacy_command_markdown_files(dir)?;
        let processed_files = transform_legacy_command_skill_files(markdown_files);
        let mut count = 0;

        for file in processed_files {
            check_skill_file_size(&file.path)?;
            let source =
                std::fs::read_to_string(&file.path).map_err(|error| SkillError::InvalidInput {
                    reason: t_with_params(
                        "skills.cannotReadLegacyCommandsFile",
                        &[("error", &error.to_string())],
                    ),
                })?;
            let name = legacy_command_name(&file.path, dir, file.is_skill_file);
            match Skill::parse_skill_md_with_name_and_description_fallback(
                &source,
                Some(&name),
                "Custom command",
            ) {
                Ok(mut skill) => {
                    skill.display_name = None;
                    skill.loaded_from = SkillLoadedFrom::CommandsDeprecated;
                    skill.source_file = Some(file.path.to_string_lossy().to_string());
                    if file.is_skill_file {
                        skill.path = Some(file.path.to_string_lossy().to_string());
                    }
                    self.add_loaded_skill(skill);
                    count += 1;
                }
                Err(error) => {
                    eprintln!(
                        "[skills] skipped invalid command {}: {}",
                        file.path.display(),
                        error
                    );
                }
            }
        }

        Ok(count)
    }

    /// 按 TS `discoverSkillDirsForPaths` 从文件路径向上发现嵌套 `.poem/skills`。
    ///
    /// 只发现 `cwd` 下方的目录，不包含 `cwd/.poem/skills`；项目根 skills 在启动加载阶段处理。
    /// 已检查过的目录（存在或不存在）会被记录，避免后续文件操作重复 stat。
    pub fn discover_skill_dirs_for_paths(
        &mut self,
        file_paths: &[impl AsRef<Path>],
        cwd: impl AsRef<Path>,
    ) -> Vec<PathBuf> {
        let cwd = cwd.as_ref();
        let mut new_dirs = Vec::new();

        for file_path in file_paths {
            let absolute_file_path = if file_path.as_ref().is_absolute() {
                file_path.as_ref().to_path_buf()
            } else {
                cwd.join(file_path.as_ref())
            };
            let Some(mut current_dir) = absolute_file_path.parent().map(Path::to_path_buf) else {
                continue;
            };

            while current_dir.starts_with(cwd) && current_dir != cwd {
                let skill_dir = current_dir.join(".poem").join("skills");
                if self.checked_dynamic_skill_dirs.insert(skill_dir.clone())
                    && skill_dir.is_dir()
                    && !is_path_gitignored_by_local_rules(&current_dir, cwd)
                {
                    new_dirs.push(skill_dir);
                }

                let Some(parent) = current_dir.parent() else {
                    break;
                };
                if parent == current_dir {
                    break;
                }
                current_dir = parent.to_path_buf();
            }
        }

        new_dirs.sort_by_key(|dir| std::cmp::Reverse(dir.components().count()));
        new_dirs
    }

    /// 从动态发现的目录加载技能；输入目录应为 deepest-first。
    ///
    /// 迁移 TS `addSkillDirectories` 的合并语义：先处理较浅目录，再处理较深目录，
    /// 因而更靠近文件路径的同名动态技能覆盖较浅的动态技能。
    pub fn add_dynamic_skill_directories(
        &mut self,
        dirs: &[impl AsRef<Path>],
    ) -> Result<usize, SkillError> {
        let mut loaded_by_dir = Vec::new();
        let mut loaded_count = 0;

        for dir in dirs {
            let mut catalog = SkillCatalog::default();
            let count = catalog.load_from_dir(dir.as_ref())?;
            loaded_count += count;
            loaded_by_dir.push(catalog);
        }

        for catalog in loaded_by_dir.into_iter().rev() {
            for skill in catalog.skills {
                self.add_dynamic_loaded_skill(skill);
            }
            for skill in catalog.conditional_skills {
                self.add_dynamic_loaded_skill(skill);
            }
        }

        Ok(loaded_count)
    }

    /// 组合动态目录发现与加载，便于调用方在文件操作后迁移 TS 动态 skills 流程。
    pub fn discover_and_add_dynamic_skill_dirs_for_paths(
        &mut self,
        file_paths: &[impl AsRef<Path>],
        cwd: impl AsRef<Path>,
    ) -> Result<Vec<PathBuf>, SkillError> {
        let dirs = self.discover_skill_dirs_for_paths(file_paths, cwd);
        self.add_dynamic_skill_directories(&dirs)?;
        Ok(dirs)
    }

    fn add_dynamic_loaded_skill(&mut self, skill: Skill) {
        if self.dynamic_skill_names.contains(&skill.name) {
            self.skills.retain(|existing| existing.name != skill.name);
            self.conditional_skills
                .retain(|existing| existing.name != skill.name);
        }
        self.dynamic_skill_names.insert(skill.name.clone());
        self.add_loaded_skill(skill);
    }

    /// 返回启用的技能列表。
    pub fn enabled_skills(&self) -> Vec<&Skill> {
        self.skills.iter().filter(|s| s.is_enabled).collect()
    }

    /// 激活匹配给定文件路径的 conditional skills。
    ///
    /// 匹配语义迁移自 TS `activateConditionalSkillsForPaths`：
    /// 绝对路径先转为 `cwd` 相对路径；空路径、逃出 `cwd` 的路径和仍为绝对路径的候选不匹配。
    /// 命中的技能会从 pending conditional 集合移动到动态可用技能集合，且同名技能只激活一次。
    pub fn activate_conditional_skills_for_paths(
        &mut self,
        file_paths: &[impl AsRef<Path>],
        cwd: impl AsRef<Path>,
    ) -> Vec<String> {
        if self.conditional_skills.is_empty() {
            return Vec::new();
        }

        let cwd = cwd.as_ref();
        let mut activated = Vec::new();
        let mut remaining = Vec::new();

        for skill in std::mem::take(&mut self.conditional_skills) {
            let matches = skill.paths.as_ref().is_some_and(|patterns| {
                file_paths.iter().any(|file_path| {
                    relative_path_for_conditional_match(file_path.as_ref(), cwd)
                        .as_deref()
                        .is_some_and(|relative_path| {
                            patterns.iter().any(|pattern| {
                                conditional_path_pattern_matches(pattern, relative_path)
                            })
                        })
                })
            });

            if matches {
                self.activated_conditional_skill_names
                    .push(skill.name.clone());
                activated.push(skill.name.clone());
                self.skills.push(skill);
            } else {
                remaining.push(skill);
            }
        }

        self.conditional_skills = remaining;
        activated
    }
}

fn relative_path_for_conditional_match(file_path: &Path, cwd: &Path) -> Option<String> {
    let relative_path = if file_path.is_absolute() {
        file_path.strip_prefix(cwd).ok()?
    } else {
        file_path
    };

    if relative_path.as_os_str().is_empty()
        || relative_path.is_absolute()
        || relative_path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return None;
    }

    let normalized = relative_path
        .to_string_lossy()
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_string();
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

fn conditional_path_pattern_matches(pattern: &str, relative_path: &str) -> bool {
    let pattern = pattern.replace('\\', "/");
    let pattern = pattern.trim_matches('/');
    let relative_path = relative_path.trim_matches('/');

    if pattern.is_empty() || relative_path.is_empty() {
        return false;
    }

    if !pattern_contains_glob(pattern) {
        return relative_path == pattern
            || relative_path
                .strip_prefix(pattern)
                .is_some_and(|suffix| suffix.starts_with('/'));
    }

    let pattern_segments = pattern.split('/').collect::<Vec<_>>();
    let path_segments = relative_path.split('/').collect::<Vec<_>>();
    glob_segments_match(&pattern_segments, &path_segments)
}

fn pattern_contains_glob(pattern: &str) -> bool {
    pattern.bytes().any(|byte| matches!(byte, b'*' | b'?'))
}

fn glob_segments_match(pattern: &[&str], path: &[&str]) -> bool {
    if pattern.is_empty() {
        return path.is_empty();
    }

    if pattern[0] == "**" {
        return glob_segments_match(&pattern[1..], path)
            || (!path.is_empty() && glob_segments_match(pattern, &path[1..]));
    }

    if path.is_empty() {
        return false;
    }

    segment_pattern_matches(pattern[0], path[0]) && glob_segments_match(&pattern[1..], &path[1..])
}

fn segment_pattern_matches(pattern: &str, segment: &str) -> bool {
    fn inner(pattern: &[u8], segment: &[u8]) -> bool {
        match pattern.split_first() {
            None => segment.is_empty(),
            Some((&b'*', rest)) => {
                inner(rest, segment) || (!segment.is_empty() && inner(pattern, &segment[1..]))
            }
            Some((&b'?', rest)) => !segment.is_empty() && inner(rest, &segment[1..]),
            Some((&expected, rest)) => segment
                .split_first()
                .is_some_and(|(&actual, tail)| actual == expected && inner(rest, tail)),
        }
    }

    inner(pattern.as_bytes(), segment.as_bytes())
}

fn is_path_gitignored_by_local_rules(path: &Path, cwd: &Path) -> bool {
    let Ok(relative_path) = path.strip_prefix(cwd) else {
        return false;
    };
    if relative_path.as_os_str().is_empty() {
        return false;
    }

    let mut ignore_dirs = Vec::new();
    let mut current_dir = cwd.to_path_buf();
    ignore_dirs.push(current_dir.clone());
    for component in relative_path.components() {
        current_dir.push(component.as_os_str());
        ignore_dirs.push(current_dir.clone());
    }

    let mut ignored = false;
    for ignore_dir in ignore_dirs {
        let ignore_file = ignore_dir.join(".gitignore");
        let Ok(contents) = std::fs::read_to_string(ignore_file) else {
            continue;
        };
        let Ok(target_relative_to_ignore_dir) = path.strip_prefix(&ignore_dir) else {
            continue;
        };
        let target = normalize_gitignore_path(target_relative_to_ignore_dir);
        if target.is_empty() {
            continue;
        }

        for line in contents.lines() {
            let Some(rule) = parse_gitignore_rule(line) else {
                continue;
            };
            if gitignore_rule_matches(&rule.pattern, rule.directory_only, &target) {
                ignored = !rule.negated;
            }
        }
    }

    ignored
}

struct GitignoreRule {
    pattern: String,
    directory_only: bool,
    negated: bool,
}

fn parse_gitignore_rule(line: &str) -> Option<GitignoreRule> {
    let mut pattern = line.trim();
    if pattern.is_empty() || pattern.starts_with('#') {
        return None;
    }

    let negated = pattern.starts_with('!');
    if negated {
        pattern = pattern[1..].trim_start();
    }
    if pattern.is_empty() {
        return None;
    }

    let directory_only = pattern.ends_with('/');
    let pattern = pattern
        .trim_matches('/')
        .replace('\\', "/")
        .trim()
        .to_string();
    if pattern.is_empty() {
        return None;
    }

    Some(GitignoreRule {
        pattern,
        directory_only,
        negated,
    })
}

fn normalize_gitignore_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .trim_matches('/')
        .to_string()
}

fn gitignore_rule_matches(pattern: &str, directory_only: bool, target: &str) -> bool {
    if target.is_empty() {
        return false;
    }

    if !pattern.contains('/') {
        return target.split('/').any(|segment| {
            segment_pattern_matches(pattern, segment)
                || (directory_only
                    && segment
                        .strip_prefix(pattern)
                        .is_some_and(|suffix| suffix.is_empty()))
        });
    }

    if !pattern_contains_glob(pattern) {
        return target == pattern
            || target
                .strip_prefix(pattern)
                .is_some_and(|suffix| suffix.starts_with('/'));
    }

    let pattern_segments = pattern.split('/').collect::<Vec<_>>();
    let target_segments = target.split('/').collect::<Vec<_>>();
    if glob_segments_match(&pattern_segments, &target_segments) {
        return true;
    }
    target_segments
        .iter()
        .enumerate()
        .any(|(index, _)| glob_segments_match(&pattern_segments, &target_segments[index..]))
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_new_catalog_contains_no_product_skills() {
        let catalog = super::SkillCatalog::default();
        assert!(catalog.skills.is_empty());
        assert!(catalog.conditional_skills.is_empty());
    }

    #[test]
    fn package_entry_owns_nested_skills_and_reference_prompts() {
        let root =
            std::env::temp_dir().join(format!("poem-package-boundary-{}", std::process::id()));
        std::fs::create_dir_all(root.join("nested")).unwrap();
        std::fs::write(
            root.join("SKILL.md"),
            "---\ndescription: Parent package\n---\nParent prompt.",
        )
        .unwrap();
        std::fs::write(
            root.join("nested/SKILL.md"),
            "---\ndescription: Internal reference\n---\nInternal prompt.",
        )
        .unwrap();
        std::fs::write(root.join("nested/notes.md"), "Reference notes.").unwrap();
        let mut catalog = super::SkillCatalog::default();
        assert_eq!(catalog.load_from_dir(&root).unwrap(), 1);
        let files = super::collect_legacy_command_markdown_files(&root).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, root.join("SKILL.md"));
        std::fs::remove_dir_all(root).unwrap();
    }
    use super::*;

    #[test]
    fn skill_md_is_parsed() {
        let source = "# Rust\nDescription: Rust helper\nTriggers: rust, cargo\nUse cargo test.";
        let skill = Skill::parse_skill_md(source).unwrap();
        assert_eq!(skill.name, "Rust");
        assert_eq!(
            skill.triggers,
            vec!["rust".to_string(), "cargo".to_string()]
        );
    }

    #[test]
    fn skill_md_injection_mode() {
        let source =
            "# Test\nDescription: Test skill\nTriggers: test\nInjection: prepend\nTest content.";
        let skill = Skill::parse_skill_md(source).unwrap();
        assert_eq!(skill.injection_mode, InjectionMode::Prepend);
    }

    #[test]
    fn skill_md_frontmatter_uses_directory_name_as_command_name() {
        let source = "---\nname: Display Name\ndescription: Frontmatter description\nwhen_to_use: Use for Rust work\nmodel: sonnet\neffort: high\nallowed-tools: Read, Bash\nargument-hint: \"[branch] [file]\"\nuser-invocable: false\ndisable-model-invocation: true\n---\nUse cargo test.";
        let skill = Skill::parse_skill_md_with_name(source, Some("rust-helper")).unwrap();

        assert_eq!(skill.name, "rust-helper");
        assert_eq!(skill.display_name.as_deref(), Some("Display Name"));
        assert_eq!(skill.description, "Frontmatter description");
        assert!(skill.has_user_specified_description);
        assert_eq!(skill.when_to_use.as_deref(), Some("Use for Rust work"));
        assert_eq!(skill.model.as_deref(), Some("sonnet"));
        assert_eq!(skill.effort, Some(SkillEffort::Level("high".to_string())));
        assert_eq!(skill.argument_hint.as_deref(), Some("[branch] [file]"));
        assert_eq!(
            skill.allowed_tools,
            vec!["Read".to_string(), "Bash".to_string()]
        );
        assert_eq!(skill.injection, "Use cargo test.");
        assert!(!skill.user_invocable);
        assert!(skill.is_enabled);
        assert!(skill.disable_model_invocation);
    }

    #[test]
    fn skill_md_without_frontmatter_prefers_resolved_name_like_ts_loader() {
        let source = "# Display Header\nPrompt body.";
        let skill = Skill::parse_skill_md_with_name(source, Some("plugin:skill")).unwrap();

        assert_eq!(skill.name, "plugin:skill");
        assert_eq!(skill.description, "Display Header");
        assert_eq!(skill.injection, "Prompt body.");
    }

    #[test]
    fn oversized_skill_md_is_rejected_before_reading() {
        let dir = tempfile::tempdir().unwrap();
        let skill_dir = dir.path().join("huge-skill");
        std::fs::create_dir_all(&skill_dir).unwrap();
        let body = "x".repeat(super::MAX_SKILL_FILE_BYTES as usize + 1);
        std::fs::write(
            skill_dir.join("SKILL.md"),
            format!("---\nname: huge-skill\ndescription: huge\n---\n{body}"),
        )
        .unwrap();

        let mut catalog = super::SkillCatalog::default();
        let loaded = catalog.load_from_dir(dir.path()).unwrap();
        assert_eq!(loaded, 0);
        assert!(catalog.find("huge-skill").is_none());

        let err = super::check_skill_file_size(&skill_dir.join("SKILL.md")).unwrap_err();
        assert!(matches!(err, crate::SkillError::InvalidInput { .. }));
    }

    #[test]
    fn skill_at_exact_size_limit_is_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("SKILL.md");
        std::fs::write(&file, "x".repeat(super::MAX_SKILL_FILE_BYTES as usize)).unwrap();
        assert!(super::check_skill_file_size(&file).is_ok());
    }

    #[test]
    fn skill_md_frontmatter_body_offset_is_correct_for_crlf() {
        let source = "---\r\nname: crlf-skill\r\ndescription: CRLF desc\r\n---\r\nPrompt body.";
        let skill = Skill::parse_skill_md(source).unwrap();

        assert_eq!(skill.description, "CRLF desc");
        assert_eq!(skill.injection, "Prompt body.");
    }

    #[test]
    fn skill_md_frontmatter_falls_back_to_markdown_description() {
        let source = "---\nallowed_tools: [Read, Write]\n---\n# Heading\nFirst useful line.";
        let skill = Skill::parse_skill_md_with_name(source, Some("fallback")).unwrap();

        assert_eq!(skill.name, "fallback");
        assert_eq!(skill.description, "Heading");
        assert!(
            skill.allowed_tools.is_empty(),
            "TS skill loader only reads allowed-tools, not allowed_tools"
        );
    }

    #[test]
    fn skill_md_frontmatter_empty_description_falls_back_like_ts_loader() {
        let source = "---\ndescription:\n---\n# Heading\nFirst useful line.";
        let skill = Skill::parse_skill_md_with_name(source, Some("fallback")).unwrap();

        assert_eq!(skill.description, "Heading");
    }

    #[test]
    fn skill_md_allowed_tools_star_collapses_like_ts_loader() {
        let source = "---\nallowed-tools: Read, *, Bash\n---\nPrompt body.";
        let skill = Skill::parse_skill_md_with_name(source, Some("all-tools")).unwrap();

        assert_eq!(skill.allowed_tools, vec!["*".to_string()]);
    }

    #[test]
    fn skill_md_frontmatter_parses_unindented_yaml_lists_like_ts_yaml() {
        let source = "---\nallowed-tools:\n- Read\n- Bash\npaths:\n- src/*.{ts,tsx}\n- docs/**\n---\nPrompt body.";
        let skill = Skill::parse_skill_md_with_name(source, Some("conditional")).unwrap();

        assert_eq!(
            skill.allowed_tools,
            vec!["Read".to_string(), "Bash".to_string()]
        );
        assert_eq!(
            skill.paths,
            Some(vec![
                "src/*.ts".to_string(),
                "src/*.tsx".to_string(),
                "docs".to_string(),
            ])
        );
    }

    #[test]
    fn skill_md_allowed_tools_parse_like_ts_cli_tool_list() {
        let source = "---\nallowed-tools: Bash(git diff:*), Bash(git status:*) Read mcp__server__tool\n---\nPrompt body.";
        let skill = Skill::parse_skill_md_with_name(source, Some("review")).unwrap();

        assert_eq!(
            skill.allowed_tools,
            vec![
                "Bash(git diff:*)".to_string(),
                "Bash(git status:*)".to_string(),
                "Read".to_string(),
                "mcp__server__tool".to_string(),
            ]
        );
    }

    #[test]
    fn skill_md_frontmatter_parses_argument_names_like_ts_loader() {
        let source = "---\narguments: branch file 123\n---\nPrompt body.";
        let skill = Skill::parse_skill_md_with_name(source, Some("named")).unwrap();

        assert_eq!(
            skill.argument_names,
            vec!["branch".to_string(), "file".to_string()]
        );
    }

    #[test]
    fn skill_md_frontmatter_parses_yaml_argument_names_like_ts_loader() {
        let source = "---\narguments:\n  - branch\n  - file\n  - 123\n---\nPrompt body.";
        let skill = Skill::parse_skill_md_with_name(source, Some("named")).unwrap();

        assert_eq!(
            skill.argument_names,
            vec!["branch".to_string(), "file".to_string()]
        );
    }

    #[test]
    fn skill_md_frontmatter_parses_argument_hint_like_ts_loader() {
        let source = "---\nargument-hint: \"[branch] [file]\"\n---\nPrompt body.";
        let skill = Skill::parse_skill_md_with_name(source, Some("hinted")).unwrap();

        assert_eq!(skill.argument_hint.as_deref(), Some("[branch] [file]"));
    }

    #[test]
    fn skill_md_frontmatter_parses_model_override_like_ts_loader() {
        let source = "---\nmodel: opus\n---\nPrompt body.";
        let skill = Skill::parse_skill_md_with_name(source, Some("modeled")).unwrap();

        assert_eq!(skill.model.as_deref(), Some("opus"));
    }

    #[test]
    fn skill_md_frontmatter_model_inherit_is_omitted_like_ts_loader() {
        let source = "---\nmodel: inherit\n---\nPrompt body.";
        let skill = Skill::parse_skill_md_with_name(source, Some("inherited")).unwrap();

        assert_eq!(skill.model, None);
    }

    #[test]
    fn skill_md_frontmatter_parses_effort_levels_like_ts_loader() {
        let source = "---\neffort: MAX\n---\nPrompt body.";
        let skill = Skill::parse_skill_md_with_name(source, Some("effortful")).unwrap();

        assert_eq!(skill.effort, Some(SkillEffort::Level("max".to_string())));
    }

    #[test]
    fn skill_md_frontmatter_parses_context_agent_and_shell_like_ts_loader() {
        let source = "---\ncontext: fork\nagent: reviewer\nshell: PowerShell\n---\nPrompt body.";
        let skill = Skill::parse_skill_md_with_name(source, Some("forked")).unwrap();

        assert_eq!(skill.execution_context, Some(SkillExecutionContext::Fork));
        assert_eq!(skill.agent.as_deref(), Some("reviewer"));
        assert_eq!(skill.shell, Some(SkillShell::PowerShell));
    }

    #[test]
    fn skill_md_frontmatter_omits_non_fork_context_and_unknown_shell_like_ts_loader() {
        let source = "---\ncontext: inline\nshell: fish\n---\nPrompt body.";
        let skill = Skill::parse_skill_md_with_name(source, Some("inline")).unwrap();

        assert_eq!(skill.execution_context, None);
        assert_eq!(skill.shell, None);
    }

    #[test]
    fn skill_md_frontmatter_parses_numeric_effort_like_ts_loader() {
        let source = "---\neffort: 85abc\n---\nPrompt body.";
        let skill = Skill::parse_skill_md_with_name(source, Some("numeric")).unwrap();

        assert_eq!(skill.effort, Some(SkillEffort::Numeric(85)));
    }

    #[test]
    fn skill_md_frontmatter_omits_invalid_effort_like_ts_loader() {
        let source = "---\neffort: deepest\n---\nPrompt body.";
        let skill = Skill::parse_skill_md_with_name(source, Some("invalid")).unwrap();

        assert_eq!(skill.effort, None);
    }

    #[test]
    fn skill_md_frontmatter_parses_conditional_paths_like_ts_loader() {
        let source =
            "---\npaths: src/*.{ts,tsx}, docs/**, \"crates/*/Cargo.toml\"\n---\nPrompt body.";
        let skill = Skill::parse_skill_md_with_name(source, Some("conditional")).unwrap();

        assert_eq!(
            skill.paths,
            Some(vec![
                "src/*.ts".to_string(),
                "src/*.tsx".to_string(),
                "docs".to_string(),
                "crates/*/Cargo.toml".to_string(),
            ])
        );
    }

    #[test]
    fn skill_md_frontmatter_parses_yaml_lists_like_ts_loader() {
        let source = "---\nallowed-tools:\n  - Read\n  - Bash\npaths:\n  - src/*.{ts,tsx}\n  - docs/**\n---\nPrompt body.";
        let skill = Skill::parse_skill_md_with_name(source, Some("conditional")).unwrap();

        assert_eq!(
            skill.allowed_tools,
            vec!["Read".to_string(), "Bash".to_string()]
        );
        assert_eq!(
            skill.paths,
            Some(vec![
                "src/*.ts".to_string(),
                "src/*.tsx".to_string(),
                "docs".to_string(),
            ])
        );
    }

    #[test]
    fn skill_md_frontmatter_bool_matches_ts_true_only_semantics() {
        let source = "---\nuser-invocable: yes\n---\nPrompt body.";
        let skill = Skill::parse_skill_md_with_name(source, Some("model-only")).unwrap();

        assert!(!skill.user_invocable);
        assert!(skill.is_enabled);
        assert!(!skill.disable_model_invocation);
    }

    #[test]
    fn skill_md_frontmatter_disable_model_invocation_matches_ts_true_only_semantics() {
        let source = "---\ndisable-model-invocation: true\n---\nPrompt body.";
        let skill = Skill::parse_skill_md_with_name(source, Some("hidden")).unwrap();

        assert!(skill.user_invocable);
        assert!(skill.is_enabled);
        assert!(skill.disable_model_invocation);
    }

    #[test]
    fn skill_md_frontmatter_match_all_paths_are_not_conditional() {
        let source = "---\npaths: **\n---\nPrompt body.";
        let skill = Skill::parse_skill_md_with_name(source, Some("always")).unwrap();

        assert_eq!(skill.paths, None);
    }

    #[test]
    fn skill_md_parse_defaults_loaded_from_to_unknown_until_loader_sets_source() {
        let source = "---\nname: sourced\n---\nPrompt body.";
        let skill = Skill::parse_skill_md_with_name(source, Some("sourced")).unwrap();

        assert_eq!(skill.loaded_from, SkillLoadedFrom::Unknown);
        assert!(!skill.has_user_specified_description);
    }

    #[test]
    fn skill_loaded_from_values_match_ts_loaded_from_strings() {
        assert_eq!(SkillLoadedFrom::Unknown.as_ts_str(), "");
        assert_eq!(SkillLoadedFrom::Skills.as_ts_str(), "skills");
        assert_eq!(
            SkillLoadedFrom::CommandsDeprecated.as_ts_str(),
            "commands_DEPRECATED"
        );
        assert_eq!(SkillLoadedFrom::Plugin.as_ts_str(), "plugin");
        assert_eq!(SkillLoadedFrom::Mcp.as_ts_str(), "mcp");
    }

    #[test]
    fn catalog_add_and_find() {
        let mut catalog = SkillCatalog::default();
        let skill = Skill::new("test", "desc", vec!["t".to_string()], "content").unwrap();
        catalog.add(skill);
        assert!(catalog.find("test").is_some());
        assert!(catalog.find("missing").is_none());
    }

    fn same_name_skill(
        name: &str,
        description: &str,
        source: &str,
        loaded_from: SkillLoadedFrom,
    ) -> Skill {
        let mut skill = Skill::new(name, description, vec![], "content").unwrap();
        skill.source_file = Some(source.to_string());
        skill.path = Some(source.to_string());
        skill.loaded_from = loaded_from;
        skill
    }

    #[test]
    fn same_name_skill_resolves_managed_then_user_then_project() {
        // 加载顺序即优先级：managed → user → project，先加载者优先。
        let managed = same_name_skill(
            "deploy",
            "managed",
            "/managed/deploy/SKILL.md",
            SkillLoadedFrom::Skills,
        );
        let user = same_name_skill(
            "deploy",
            "user",
            "/user/deploy/SKILL.md",
            SkillLoadedFrom::Skills,
        );
        let project = same_name_skill(
            "deploy",
            "project",
            "/proj/.poem/skills/deploy/SKILL.md",
            SkillLoadedFrom::Skills,
        );

        let mut all = SkillCatalog::default();
        all.add_loaded_skill(managed.clone());
        all.add_loaded_skill(user.clone());
        all.add_loaded_skill(project.clone());
        assert_eq!(all.find("deploy").unwrap().description, "managed");
        assert_eq!(all.shadowed_skills().len(), 2);

        let mut without_managed = SkillCatalog::default();
        without_managed.add_loaded_skill(user.clone());
        without_managed.add_loaded_skill(project.clone());
        assert_eq!(without_managed.find("deploy").unwrap().description, "user");

        let mut only_project = SkillCatalog::default();
        only_project.add_loaded_skill(project);
        assert_eq!(only_project.find("deploy").unwrap().description, "project");
        assert!(only_project.shadowed_skills().is_empty());
    }

    #[test]
    fn shadowed_skills_report_winner_and_shadowed_sources() {
        let mut catalog = SkillCatalog::default();
        catalog.add_loaded_skill(same_name_skill(
            "a",
            "w",
            "/managed/a/SKILL.md",
            SkillLoadedFrom::Skills,
        ));
        catalog.add_loaded_skill(same_name_skill(
            "a",
            "s",
            "/proj/a/SKILL.md",
            SkillLoadedFrom::Skills,
        ));
        catalog.add_loaded_skill(same_name_skill(
            "b",
            "only",
            "/proj/b/SKILL.md",
            SkillLoadedFrom::Skills,
        ));

        let shadowed = catalog.shadowed_skills();
        assert_eq!(
            shadowed,
            vec![ShadowedSkill {
                name: "a".to_string(),
                winner_source: "/managed/a/SKILL.md".to_string(),
                shadowed_source: "/proj/a/SKILL.md".to_string(),
            }]
        );
    }

    #[test]
    fn catalog_load_from_dir_matches_ts_skills_directory_format() {
        let root = std::env::temp_dir().join(format!("poem-skills-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("nested-skill")).unwrap();
        std::fs::write(
            root.join("nested-skill").join("SKILL.md"),
            "---\nname: Nested Skill\ndescription: Loaded from frontmatter\n---\nPrompt body.",
        )
        .unwrap();
        std::fs::write(root.join("loose.md"), "ignored").unwrap();

        let mut catalog = SkillCatalog::default();
        let count = catalog.load_from_dir(&root).unwrap();

        assert_eq!(count, 1);
        let skill = catalog.find("nested-skill").unwrap();
        assert_eq!(skill.display_name.as_deref(), Some("Nested Skill"));
        assert_eq!(skill.description, "Loaded from frontmatter");
        assert_eq!(skill.injection, "Prompt body.");
        assert_eq!(skill.loaded_from, SkillLoadedFrom::Skills);
        assert!(
            skill
                .path
                .as_deref()
                .is_some_and(|path| path.ends_with("SKILL.md"))
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn catalog_load_from_dir_skips_invalid_skill_and_keeps_valid_skills() {
        // Thread names may contain `:` on Windows (for example the harness
        // name), which is not valid in a filesystem path.
        let root =
            std::env::temp_dir().join(format!("poem-skills-invalid-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("valid-skill")).unwrap();
        std::fs::create_dir_all(root.join("invalid-skill")).unwrap();
        std::fs::write(
            root.join("valid-skill").join("SKILL.md"),
            "---\nname: Valid Skill\ndescription: Valid\n---\nValid prompt.",
        )
        .unwrap();
        std::fs::write(
            root.join("invalid-skill").join("SKILL.md"),
            "---\nname: [broken\n---",
        )
        .unwrap();

        let mut catalog = SkillCatalog::default();
        let count = catalog.load_from_dir(&root).unwrap();

        assert_eq!(count, 1);
        assert!(catalog.find("valid-skill").is_some());
        assert!(catalog.find("invalid-skill").is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn catalog_load_from_dir_can_mark_plugin_and_legacy_sources_like_ts() {
        let root =
            std::env::temp_dir().join(format!("poem-skills-source-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("plugin-skill")).unwrap();
        std::fs::write(
            root.join("plugin-skill").join("SKILL.md"),
            "---\ndescription: Plugin skill\n---\nPrompt body.",
        )
        .unwrap();

        let mut plugin_catalog = SkillCatalog::default();
        let plugin_count = plugin_catalog
            .load_from_dir_with_loaded_from(&root, SkillLoadedFrom::Plugin)
            .unwrap();
        assert_eq!(plugin_count, 1);
        assert_eq!(
            plugin_catalog.find("plugin-skill").unwrap().loaded_from,
            SkillLoadedFrom::Plugin
        );

        let mut legacy_catalog = SkillCatalog::default();
        let legacy_count = legacy_catalog
            .load_from_dir_with_loaded_from(&root, SkillLoadedFrom::CommandsDeprecated)
            .unwrap();
        assert_eq!(legacy_count, 1);
        assert_eq!(
            legacy_catalog.find("plugin-skill").unwrap().loaded_from,
            SkillLoadedFrom::CommandsDeprecated
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn catalog_load_legacy_commands_dir_matches_ts_names_and_skill_precedence() {
        let root = std::env::temp_dir().join(format!(
            "poem-skills-legacy-commands-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("review")).unwrap();
        std::fs::create_dir_all(root.join("team/backend/deploy")).unwrap();
        std::fs::write(
            root.join("lint.md"),
            "---\ndescription: Run lint\n---\nRun the linter.",
        )
        .unwrap();
        std::fs::write(
            root.join("review").join("notes.md"),
            "---\ndescription: Should be ignored\n---\nIgnored because SKILL.md exists.",
        )
        .unwrap();
        std::fs::write(
            root.join("review").join("SKILL.md"),
            "---\nname: Display Review\ndescription: Review code\n---\nReview changes.",
        )
        .unwrap();
        std::fs::write(
            root.join("team/backend/deploy").join("SKILL.md"),
            "---\ndescription: Deploy backend\n---\nDeploy backend.",
        )
        .unwrap();
        std::fs::write(
            root.join("team/backend/status.md"),
            "---\ndescription: Backend status\n---\nCheck status.",
        )
        .unwrap();

        let mut catalog = SkillCatalog::default();
        let count = catalog.load_legacy_commands_from_dir(&root).unwrap();

        assert_eq!(count, 4);
        assert!(catalog.find("lint").is_some());
        assert!(catalog.find("review").is_some());
        assert!(catalog.find("review:notes").is_none());
        assert!(catalog.find("team:backend:deploy").is_some());
        assert!(catalog.find("team:backend:status").is_some());

        let review = catalog.find("review").unwrap();
        assert_eq!(review.display_name, None);
        assert_eq!(review.description, "Review code");
        assert_eq!(review.loaded_from, SkillLoadedFrom::CommandsDeprecated);
        assert!(
            review
                .path
                .as_deref()
                .is_some_and(|path| path.ends_with("SKILL.md"))
        );

        let lint = catalog.find("lint").unwrap();
        assert_eq!(lint.loaded_from, SkillLoadedFrom::CommandsDeprecated);
        assert_eq!(lint.path, None);
        assert_eq!(lint.injection, "Run the linter.");

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn catalog_load_legacy_commands_dir_matches_ts_lowercase_md_glob() {
        let root = std::env::temp_dir().join(format!(
            "poem-skills-legacy-commands-case-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("lower.md"),
            "---\ndescription: Lower\n---\nLower.",
        )
        .unwrap();
        std::fs::write(root.join("LOUD.MD"), "---\ndescription: Loud\n---\nLoud.").unwrap();

        let mut catalog = SkillCatalog::default();
        let count = catalog.load_legacy_commands_from_dir(&root).unwrap();

        assert_eq!(count, 1);
        assert!(catalog.find("lower").is_some());
        assert!(catalog.find("LOUD").is_none());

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
    fn catalog_load_legacy_commands_dir_follows_symlinked_dirs_like_ts_search() {
        let root = std::env::temp_dir().join(format!(
            "poem-skills-legacy-commands-symlink-{}",
            std::process::id()
        ));
        let outside = std::env::temp_dir().join(format!(
            "poem-skills-legacy-commands-symlink-target-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
        let real_dir = outside.join("real");
        let linked_dir = root.join("linked");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&real_dir).unwrap();
        std::fs::write(
            real_dir.join("via-link.md"),
            "---\ndescription: Linked\n---\nLinked command.",
        )
        .unwrap();
        if create_test_dir_symlink(&real_dir, &linked_dir).is_err() {
            std::fs::remove_dir_all(root).unwrap();
            std::fs::remove_dir_all(outside).unwrap();
            return;
        }

        let mut catalog = SkillCatalog::default();
        let count = catalog.load_legacy_commands_from_dir(&root).unwrap();

        assert_eq!(count, 1);
        assert!(catalog.find("linked:via-link").is_some());

        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(outside).unwrap();
    }

    #[test]
    fn catalog_load_from_dir_defers_and_activates_conditional_skills_like_ts() {
        let root =
            std::env::temp_dir().join(format!("poem-skills-conditional-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("rust-skill")).unwrap();
        std::fs::create_dir_all(root.join("docs-skill")).unwrap();
        std::fs::write(
            root.join("rust-skill").join("SKILL.md"),
            "---\ndescription: Rust only\npaths: src/**/*.rs, Cargo.toml\n---\nUse Rust rules.",
        )
        .unwrap();
        std::fs::write(
            root.join("docs-skill").join("SKILL.md"),
            "---\ndescription: Always available\n---\nUse docs rules.",
        )
        .unwrap();

        let mut catalog = SkillCatalog::default();
        let count = catalog.load_from_dir(&root).unwrap();

        assert_eq!(count, 2);
        assert!(catalog.find("docs-skill").is_some());
        assert!(catalog.find("rust-skill").is_none());
        assert_eq!(catalog.conditional_skills.len(), 1);

        let cwd = root.join("workspace");
        let activated =
            catalog.activate_conditional_skills_for_paths(&[cwd.join("src/lib.rs")], &cwd);

        assert_eq!(activated, vec!["rust-skill".to_string()]);
        assert!(catalog.find("rust-skill").is_some());
        assert!(catalog.conditional_skills.is_empty());
        assert_eq!(
            catalog.activated_conditional_skill_names,
            vec!["rust-skill".to_string()]
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn catalog_discovers_nested_dynamic_skill_dirs_from_file_paths_like_ts() {
        let root = std::env::temp_dir().join(format!(
            "poem-skills-dynamic-discovery-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let cwd = root.join("workspace");
        let root_skills_dir = cwd.join(".poem").join("skills");
        let package_skills_dir = cwd.join("packages/app/.poem/skills");
        let feature_skills_dir = cwd.join("packages/app/src/feature/.poem/skills");
        std::fs::create_dir_all(&root_skills_dir).unwrap();
        std::fs::create_dir_all(&package_skills_dir).unwrap();
        std::fs::create_dir_all(&feature_skills_dir).unwrap();

        let mut catalog = SkillCatalog::default();
        let dirs = catalog
            .discover_skill_dirs_for_paths(&[cwd.join("packages/app/src/feature/mod.rs")], &cwd);

        assert_eq!(dirs, vec![feature_skills_dir.clone(), package_skills_dir]);
        assert!(!dirs.contains(&root_skills_dir));

        let repeated = catalog
            .discover_skill_dirs_for_paths(&[cwd.join("packages/app/src/feature/mod.rs")], &cwd);
        assert!(repeated.is_empty());

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn catalog_skips_gitignored_dynamic_skill_dirs_like_ts() {
        let root = std::env::temp_dir().join(format!(
            "poem-skills-dynamic-gitignore-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let cwd = root.join("workspace");
        let ignored_skills_dir = cwd.join("node_modules/pkg/.poem/skills");
        let visible_skills_dir = cwd.join("packages/app/.poem/skills");
        std::fs::create_dir_all(&ignored_skills_dir).unwrap();
        std::fs::create_dir_all(&visible_skills_dir).unwrap();
        std::fs::write(cwd.join(".gitignore"), "node_modules/\n").unwrap();

        let mut catalog = SkillCatalog::default();
        let dirs = catalog.discover_skill_dirs_for_paths(
            &[
                cwd.join("node_modules/pkg/src/index.ts"),
                cwd.join("packages/app/src/index.ts"),
            ],
            &cwd,
        );

        assert_eq!(dirs, vec![visible_skills_dir]);
        assert!(
            catalog
                .checked_dynamic_skill_dirs
                .contains(&ignored_skills_dir)
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn catalog_loads_discovered_dynamic_skill_dirs_with_deeper_precedence() {
        let root =
            std::env::temp_dir().join(format!("poem-skills-dynamic-load-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let cwd = root.join("workspace");
        let package_skill = cwd.join("packages/app/.poem/skills/shared");
        let feature_skill = cwd.join("packages/app/src/feature/.poem/skills/shared");
        std::fs::create_dir_all(&package_skill).unwrap();
        std::fs::create_dir_all(&feature_skill).unwrap();
        std::fs::write(
            package_skill.join("SKILL.md"),
            "---\ndescription: Shallow skill\n---\nUse shallow rules.",
        )
        .unwrap();
        std::fs::write(
            feature_skill.join("SKILL.md"),
            "---\ndescription: Deep skill\n---\nUse deep rules.",
        )
        .unwrap();

        let mut catalog = SkillCatalog::default();
        let dirs = catalog
            .discover_and_add_dynamic_skill_dirs_for_paths(
                &[cwd.join("packages/app/src/feature/mod.rs")],
                &cwd,
            )
            .unwrap();

        assert_eq!(dirs.len(), 2);
        let skill = catalog.find("shared").unwrap();
        assert_eq!(skill.description, "Deep skill");
        assert_eq!(skill.injection, "Use deep rules.");
        assert_eq!(
            catalog.skills.iter().filter(|s| s.name == "shared").count(),
            1
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn conditional_skill_activation_rejects_paths_outside_cwd_like_ts() {
        let mut catalog = SkillCatalog::default();
        let mut skill = Skill::new("rust-skill", "desc", Vec::new(), "Use Rust rules.").unwrap();
        skill.paths = Some(vec!["src".to_string()]);
        catalog.add_loaded_skill(skill);

        let cwd = Path::new("/repo");
        let activated = catalog.activate_conditional_skills_for_paths(
            &[
                Path::new("/repo-backup/src/lib.rs"),
                Path::new("../src/lib.rs"),
            ],
            cwd,
        );

        assert!(activated.is_empty());
        assert!(catalog.find("rust-skill").is_none());
        assert_eq!(catalog.conditional_skills.len(), 1);
    }

    #[test]
    fn catalog_enabled_skills() {
        let mut catalog = SkillCatalog::default();
        let mut skill = Skill::new("test", "desc", vec!["t".to_string()], "content").unwrap();
        skill.is_enabled = false;
        catalog.add(skill);
        let skill2 = Skill::new("test2", "desc", vec!["t".to_string()], "content").unwrap();
        catalog.add(skill2);
        assert_eq!(catalog.enabled_skills().len(), 1);
    }

    #[test]
    fn skill_new_rejects_empty_name() {
        assert!(Skill::new("", "desc", vec![], "content").is_err());
    }

    #[test]
    fn skill_new_rejects_empty_injection() {
        assert!(Skill::new("name", "desc", vec![], "").is_err());
    }
}
