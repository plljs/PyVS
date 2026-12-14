//! Agent定义模块。
//!
//! 本模块负责从 Markdown 和 JSON 读取 Agent 定义，并完成字段校验、
//! 默认值处理、来源优先级解析以及展示层覆盖关系计算。
//! 解析结果保持与 TypeScript Agent 定义契约兼容；所有公开字段均使用
//! camelCase 序列化名称，来源枚举则使用 PascalCase 兼容旧配置文件。
//!
//! 文件名称：definition.rs
//! 作者：JensenLi
//! 时间：2026/6

use serde::{Deserialize, Serialize};
// HashMap 用于按 Agent 类型名称保存最后胜出的定义。
use std::collections::HashMap;
// Path 同时支持跨平台路径处理和插件文件名回退解析。
use std::path::Path;

/// Agent定义来源。
///
/// 对应TypeScript中的 `AgentDefinition` source。
/// 活跃解析的来源优先级为：内置 < 插件 < 用户 < 项目 < 标志 < 策略。
/// `localSettings` 仅保留在展示列表中，不参与活跃 Agent 的竞争。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub enum AgentDefinitionSource {
    /// 内置来源。
    BuiltIn,
    /// 插件来源。
    Plugin,
    /// 用户设置来源。
    UserSettings,
    /// 项目设置来源。
    ProjectSettings,
    /// 本地设置来源。
    LocalSettings,
    /// 标志设置来源。
    FlagSettings,
    /// 策略设置来源。
    PolicySettings,
}

impl AgentDefinitionSource {
    /// 获取活跃优先级排名。
    ///
    /// 返回值越小优先级越高。
    /// LocalSettings返回None表示不参与活跃竞争。
    fn active_rank(self) -> Option<u8> {
        match self {
            // 内置来源优先级最低（0）
            AgentDefinitionSource::BuiltIn => Some(0),
            // 插件来源优先级为1
            AgentDefinitionSource::Plugin => Some(1),
            // 用户设置优先级为2
            AgentDefinitionSource::UserSettings => Some(2),
            // 项目设置优先级为3
            AgentDefinitionSource::ProjectSettings => Some(3),
            // 本地设置不参与活跃竞争
            AgentDefinitionSource::LocalSettings => None,
            // 标志设置优先级为4
            AgentDefinitionSource::FlagSettings => Some(4),
            // 策略设置优先级最高（5）
            AgentDefinitionSource::PolicySettings => Some(5),
        }
    }

    /// 返回TypeScript `AgentDefinition.source` 使用的字符串格式。
    ///
    /// # 返回值
    /// 对应TypeScript中的来源标识字符串。
    pub fn as_ts_source(self) -> &'static str {
        match self {
            AgentDefinitionSource::BuiltIn => "built-in",
            AgentDefinitionSource::Plugin => "plugin",
            AgentDefinitionSource::UserSettings => "userSettings",
            AgentDefinitionSource::ProjectSettings => "projectSettings",
            AgentDefinitionSource::LocalSettings => "localSettings",
            AgentDefinitionSource::FlagSettings => "flagSettings",
            AgentDefinitionSource::PolicySettings => "policySettings",
        }
    }

    /// 返回TypeScript `getOverrideSourceLabel()` 的小写展示标签。
    ///
    /// 用于在UI中显示覆盖来源的友好标签。
    ///
    /// # 返回值
    /// 小写的展示标签字符串。
    pub fn override_source_label(self) -> &'static str {
        match self {
            AgentDefinitionSource::BuiltIn => "built-in",
            AgentDefinitionSource::Plugin => "plugin",
            AgentDefinitionSource::UserSettings => "user",
            AgentDefinitionSource::ProjectSettings => "project",
            AgentDefinitionSource::LocalSettings => "local",
            AgentDefinitionSource::FlagSettings => "cli arg",
            AgentDefinitionSource::PolicySettings => "managed",
        }
    }
}

/// Agent定义结构体。
///
/// 解析后的Agent定义契约，适用于自定义/插件/内置Agent。
/// 包含Agent的所有配置信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentDefinition {
    /// Agent类型名称（唯一标识符）。
    /// 同名定义会在活跃解析阶段按来源优先级合并。
    pub agent_type: String,
    /// 使用场景描述（何时使用该Agent）。
    pub when_to_use: String,
    /// 可用工具列表。
    /// `None` 表示所有工具可用，对应TypeScript中的 `tools: undefined`。
    pub tools: Option<Vec<String>>,
    /// 禁用的工具列表。
    pub disallowed_tools: Option<Vec<String>>,
    /// 可用的技能列表（斜杠命令）。
    pub skills: Vec<String>,
    /// MCP服务器配置列表。
    pub mcp_servers: Vec<serde_json::Value>,
    /// 必需的MCP服务器列表。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_mcp_servers: Vec<String>,
    /// 钩子配置。
    pub hooks: Option<serde_json::Value>,
    /// Agent定义来源。
    pub source: AgentDefinitionSource,
    /// 文件名（不含扩展名）。
    pub filename: Option<String>,
    /// 基础目录路径。
    pub base_dir: Option<String>,
    /// 显示颜色。
    pub color: Option<String>,
    /// 模型名称。
    pub model: Option<String>,
    /// 努力级别（可以是字符串级别或token数量）。
    pub effort: Option<AgentEffort>,
    /// 权限模式。
    pub permission_mode: Option<String>,
    /// 最大轮次限制。
    pub max_turns: Option<u32>,
    /// 是否后台运行。
    pub background: Option<bool>,
    /// 记忆模式。
    pub memory: Option<String>,
    /// 隔离模式。
    pub isolation: Option<String>,
    /// 初始提示词。
    pub initial_prompt: Option<String>,
    /// 系统提示词（Agent的核心指令）。
    pub system_prompt: String,
    /// 插件来源标识。
    pub plugin: Option<String>,
}

/// 已解析的Agent定义（用于 `/agents` 展示层）。
///
/// 包含原始Agent定义和覆盖信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResolvedAgentDefinition {
    /// 原始的Agent定义。
    pub agent: AgentDefinition,
    /// 如果该Agent被更高优先级的同名来源覆盖，这里保存覆盖来源。
    pub overridden_by: Option<AgentDefinitionSource>,
}

/// Agent努力级别配置。
///
/// 可以是字符串级别或具体的token数量。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum AgentEffort {
    /// 字符串级别（如 "low", "medium", "high", "max"）。
    Level(String),
    /// Token数量限制。
    Tokens(u32),
}

/// Agent解析失败类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentParseFailureKind {
    /// 缺少名称字段。
    MissingName,
    /// 缺少描述字段。
    MissingDescription,
    /// 前置元数据格式无效。
    InvalidFrontmatter,
}

/// Agent解析失败详情。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentParseFailure {
    /// 文件路径。
    pub path: String,
    /// 失败类型。
    pub kind: AgentParseFailureKind,
    /// 错误消息。
    pub error: String,
}

/// 从Markdown文件解析自定义/插件Agent定义。
///
/// 使用TypeScript `parseAgentFromMarkdown` 的确定性部分进行解析。
///
/// # 参数
/// - `file_path`: Agent定义文件的路径
/// - `base_dir`: 基础目录路径
/// - `source`: Agent定义来源类型
/// - `markdown`: Markdown文件内容
/// - `options`: 解析选项配置
///
/// # 返回值
/// - `Ok(Some(AgentDefinition))`: 成功解析到有效的Agent定义
/// - `Ok(None)`: 文件是参考文档（缺少必需字段）但不报错
/// - `Err(AgentParseFailure)`: 解析失败（缺少描述等必需字段）
///
/// # 示例
/// ```ignore
/// let markdown = "---\nname: reviewer\ndescription: Review code\n---\nPrompt";
/// let agent = parse_agent_definition_from_markdown(
///     "agents/reviewer.md",
///     ".poem/agents",
///     AgentDefinitionSource::ProjectSettings,
///     markdown,
///     AgentDefinitionParseOptions::default()
/// );
/// ```text
/// 从 Markdown 文件解析定义：先读取前置元数据，再校验 name/description，
/// 最后解析工具、技能、MCP、钩子及可选运行参数；缺少 name 的文档视为参考文档。
pub fn parse_agent_definition_from_markdown(
    file_path: impl AsRef<Path>,
    base_dir: impl Into<String>,
    source: AgentDefinitionSource,
    markdown: &str,
    options: AgentDefinitionParseOptions,
) -> Result<Option<AgentDefinition>, AgentParseFailure> {
    // 获取文件路径的文本表示
    let file_path = file_path.as_ref();
    let path_text = file_path.to_string_lossy().to_string();

    // 解析顺序必须先保留原始前置元数据文本，因为嵌套 YAML 的 MCP/钩子字段
    // 需要用专用解析器读取，简单键值表只用于标量字段。
    let Some((frontmatter, frontmatter_text, content)) = split_frontmatter(markdown) else {
        return Ok(None);
    };
    let Some(agent_type) = frontmatter
        .get("name")
        .and_then(|value| frontmatter_non_empty(value.as_str()))
    else {
        return Ok(None);
    };

    // 检查必需的 description 字段
    let Some(mut when_to_use) = frontmatter
        .get("description")
        .and_then(|value| frontmatter_non_empty(value.as_str()))
        .map(ToString::to_string)
    else {
        return Err(AgentParseFailure {
            path: path_text,
            kind: AgentParseFailureKind::MissingDescription,
            error: "Missing required \"description\" field in frontmatter".to_string(),
        });
    };

    // 处理描述中的换行符转义
    when_to_use = when_to_use.replace("\\n", "\n");

    // 解析 memory 字段
    let memory = parse_enum_string(frontmatter.get("memory"), &["user", "project", "local"]);

    // 解析工具列表
    let mut tools = parse_agent_tools_from_frontmatter(frontmatter.get("tools"));

    // 如果启用了自动记忆功能且设置了memory，注入记忆工具
    if options.auto_memory_enabled
        && memory.is_some()
        && let Some(ref mut t) = tools
    {
        inject_memory_tools(t);
    }

    // 根据用户类型确定支持的隔离模式
    let isolation_modes = if options.user_type_ant {
        &["worktree", "remote"][..]
    } else {
        &["worktree"][..]
    };

    // 构建Agent定义结构体
    Ok(Some(AgentDefinition {
        agent_type: agent_type.to_string(),
        when_to_use,
        tools,
        disallowed_tools: frontmatter
            .get("disallowedTools")
            .map(|value| parse_tool_list_from_cli_like_ts(&[value.as_str()])),
        skills: parse_slash_tools_from_frontmatter(frontmatter.get("skills")),
        mcp_servers: parse_markdown_mcp_servers(frontmatter_text),
        required_mcp_servers: parse_frontmatter_yaml_string_array(
            frontmatter_text,
            "requiredMcpServers",
        ),
        hooks: parse_markdown_hooks(frontmatter_text),
        source,
        filename: file_path
            .file_stem()
            .and_then(|value| value.to_str())
            .map(ToString::to_string),
        base_dir: Some(base_dir.into()),
        color: frontmatter
            .get("color")
            .and_then(|value| is_valid_agent_color(value).then(|| value.clone())),
        model: frontmatter
            .get("model")
            .and_then(|value| parse_model(value.as_str())),
        effort: frontmatter
            .get("effort")
            .and_then(|value| parse_effort(value.as_str())),
        permission_mode: frontmatter
            .get("permissionMode")
            .and_then(|value| is_valid_permission_mode(value).then(|| value.clone())),
        max_turns: frontmatter
            .get("maxTurns")
            .and_then(|value| parse_positive_int_from_frontmatter(value)),
        background: parse_true_only_bool(frontmatter.get("background")),
        memory,
        isolation: parse_enum_string(frontmatter.get("isolation"), isolation_modes),
        initial_prompt: frontmatter
            .get("initialPrompt")
            .and_then(|value| frontmatter_non_empty(value.as_str()))
            .map(ToString::to_string),
        system_prompt: content.trim().to_string(),
        plugin: None,
    }))
}

/// 从Markdown文件解析插件Agent定义。
///
/// 类似TypeScript的 `loadPluginAgents.ts` 实现。
/// 插件Agent使用插件限定类型名 `pluginName[:namespace]:baseName`，
/// 忽略每个Agent的权限升级字段，并保留插件来源元数据。
///
/// # 参数
/// - `file_path`: Agent定义文件的路径
/// - `base_dir`: 基础目录路径
/// - `plugin_name`: 插件名称
/// - `namespace`: 插件命名空间数组
/// - `plugin_source`: 插件来源标识
/// - `markdown`: Markdown文件内容
/// - `options`: 解析选项配置
///
/// # 返回值
/// - `Ok(Some(AgentDefinition))`: 成功解析到有效的插件Agent定义
/// - `Err(AgentParseFailure)`: 解析失败（缺少必需字段）
///
/// # 名称构造规则
/// Agent类型名称格式为：`pluginName[:namespace]:baseName`
/// 例如：`code:security:reviewer`
pub fn parse_plugin_agent_definition_from_markdown(
    file_path: impl AsRef<Path>,
    base_dir: impl Into<String>,
    plugin_name: &str,
    namespace: &[String],
    plugin_source: &str,
    markdown: &str,
    options: AgentDefinitionParseOptions,
) -> Result<Option<AgentDefinition>, AgentParseFailure> {
    // 获取文件路径的文本表示
    let file_path = file_path.as_ref();
    let path_text = file_path.to_string_lossy().to_string();

    // 分割前置元数据和内容部分
    let (frontmatter, frontmatter_text, content) = split_frontmatter(markdown)
        .unwrap_or_else(|| (HashMap::<String, String>::new(), "", markdown));

    // 尝试从多个来源获取基础Agent名称
    let base_agent_name = frontmatter
        .get("name")
        .and_then(|value| frontmatter_non_empty(value.as_str()))
        .map(ToString::to_string)
        .or_else(|| {
            // 尝试从文件名获取
            file_path
                .file_stem()
                .and_then(|value| value.to_str())
                .map(ToString::to_string)
        })
        .or_else(|| filename_stem_from_path_text(&path_text))
        .ok_or_else(|| AgentParseFailure {
            path: path_text.clone(),
            kind: AgentParseFailureKind::MissingName,
            error: "Missing agent name".to_string(),
        })?;

    // 构造插件限定的Agent类型名称
    let mut name_parts = Vec::with_capacity(namespace.len() + 2);
    name_parts.push(plugin_name.to_string());
    name_parts.extend(namespace.iter().filter(|item| !item.is_empty()).cloned());
    name_parts.push(base_agent_name.clone());
    let agent_type = name_parts.join(":");

    // 获取使用场景描述，支持多个字段来源
    let mut when_to_use = frontmatter
        .get("description")
        .and_then(|value| frontmatter_non_empty(value.as_str()))
        .or_else(|| {
            frontmatter
                .get("when-to-use")
                .and_then(|value| frontmatter_non_empty(value.as_str()))
        })
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("Agent from {plugin_name} plugin"));

    // 处理描述中的换行符转义
    when_to_use = when_to_use.replace("\\n", "\n");

    // 解析 memory 字段
    let memory = parse_enum_string(frontmatter.get("memory"), &["user", "project", "local"]);

    // 解析工具列表
    let mut tools = parse_agent_tools_from_frontmatter(frontmatter.get("tools"));

    // 如果启用了自动记忆功能且设置了memory，注入记忆工具
    if options.auto_memory_enabled
        && memory.is_some()
        && let Some(ref mut t) = tools
    {
        inject_memory_tools(t);
    }

    // 根据用户类型确定支持的隔离模式
    let isolation_modes = if options.user_type_ant {
        &["worktree", "remote"][..]
    } else {
        &["worktree"][..]
    };

    // 构建插件Agent定义结构体
    Ok(Some(AgentDefinition {
        agent_type,
        when_to_use,
        tools,
        disallowed_tools: frontmatter
            .get("disallowedTools")
            .map(|value| parse_tool_list_from_cli_like_ts(&[value.as_str()])),
        skills: parse_slash_tools_from_frontmatter(frontmatter.get("skills")),
        mcp_servers: parse_markdown_mcp_servers(frontmatter_text),
        required_mcp_servers: parse_frontmatter_yaml_string_array(
            frontmatter_text,
            "requiredMcpServers",
        ),
        hooks: parse_markdown_hooks(frontmatter_text),
        source: AgentDefinitionSource::Plugin,
        filename: Some(base_agent_name),
        base_dir: Some(base_dir.into()),
        color: frontmatter
            .get("color")
            .and_then(|value| is_valid_agent_color(value).then(|| value.clone())),
        model: frontmatter
            .get("model")
            .and_then(|value| parse_model(value.as_str())),
        effort: frontmatter
            .get("effort")
            .and_then(|value| parse_effort(value.as_str())),
        permission_mode: None, // 插件Agent忽略权限模式
        max_turns: frontmatter
            .get("maxTurns")
            .and_then(|value| parse_positive_int_from_frontmatter(value)),
        background: parse_true_only_bool(frontmatter.get("background")),
        memory,
        isolation: parse_enum_string(frontmatter.get("isolation"), isolation_modes),
        initial_prompt: frontmatter
            .get("initialPrompt")
            .and_then(|value| frontmatter_non_empty(value.as_str()))
            .map(ToString::to_string),
        system_prompt: content.trim().to_string(),
        plugin: Some(plugin_source.to_string()),
    }))
}

/// 从JSON解析Agent定义。
///
/// 使用TypeScript `parseAgentFromJson` 的确定性字段进行解析。
///
/// # 参数
/// - `name`: Agent类型名称
/// - `definition`: JSON格式的Agent定义对象
/// - `source`: Agent定义来源类型
/// - `options`: 解析选项配置
///
/// # 返回值
/// - `Some(AgentDefinition)`: 成功解析到有效的Agent定义
/// - `None`: 缺少必需的描述或提示词字段
pub fn parse_agent_definition_from_json(
    name: impl Into<String>,
    definition: &serde_json::Value,
    source: AgentDefinitionSource,
    options: AgentDefinitionParseOptions,
) -> Option<AgentDefinition> {
    // 转换名称为字符串
    let name = name.into();

    // 检查是否为对象类型
    let object = definition.as_object()?;

    // 获取并验证描述字段（必需）
    let description = object.get("description")?.as_str()?.trim();

    // 获取并验证提示词字段（必需）
    let prompt = object.get("prompt")?.as_str()?.trim();

    // 检查必需字段是否为空
    if description.is_empty() || prompt.is_empty() {
        return None;
    }

    // 解析 memory 字段
    let memory = object
        .get("memory")
        .and_then(serde_json::Value::as_str)
        .filter(|value| ["user", "project", "local"].contains(value))
        .map(ToString::to_string);

    // 解析工具列表
    let mut tools = parse_agent_tools_from_json(object.get("tools"));

    // 如果启用了自动记忆功能且设置了memory，注入记忆工具
    if options.auto_memory_enabled
        && memory.is_some()
        && let Some(ref mut t) = tools
    {
        inject_memory_tools(t);
    }

    // 构建Agent定义结构体
    Some(AgentDefinition {
        agent_type: name,
        when_to_use: description.to_string(),
        tools,
        disallowed_tools: object.get("disallowedTools").map(parse_json_string_array),
        skills: object
            .get("skills")
            .map(parse_json_string_array)
            .unwrap_or_default(),
        mcp_servers: object
            .get("mcpServers")
            .and_then(serde_json::Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter(|item| item.is_string() || item.is_object())
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .filter(|items| !items.is_empty())
            .unwrap_or_default(),
        required_mcp_servers: object
            .get("requiredMcpServers")
            .map(parse_json_string_array)
            .unwrap_or_default(),
        hooks: object
            .get("hooks")
            .filter(|value| value.is_object())
            .cloned(),
        source,
        filename: None, // JSON定义没有文件路径信息
        base_dir: None,
        color: None,
        model: object
            .get("model")
            .and_then(serde_json::Value::as_str)
            .and_then(parse_model_str),
        effort: object.get("effort").and_then(parse_json_effort),
        permission_mode: object
            .get("permissionMode")
            .and_then(serde_json::Value::as_str)
            .filter(|value| is_valid_permission_mode(value))
            .map(ToString::to_string),
        max_turns: object
            .get("maxTurns")
            .and_then(serde_json::Value::as_u64)
            .filter(|value| *value > 0 && *value <= u32::MAX as u64)
            .map(|value| value as u32),
        background: object
            .get("background")
            .and_then(serde_json::Value::as_bool)
            .filter(|value| *value)
            .map(|_| true),
        memory,
        isolation: object
            .get("isolation")
            .and_then(serde_json::Value::as_str)
            .filter(|value| {
                if options.user_type_ant {
                    ["worktree", "remote"].contains(value)
                } else {
                    *value == "worktree"
                }
            })
            .map(ToString::to_string),
        initial_prompt: object
            .get("initialPrompt")
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(ToString::to_string),
        system_prompt: prompt.to_string(),
        plugin: None, // JSON定义不是插件
    })
}

/// Agent定义解析选项配置。
///
/// 控制解析过程中的特定行为。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AgentDefinitionParseOptions {
    /// 是否启用自动记忆功能。
    /// 启用后会在有memory设置时自动注入Write/Edit/Read工具。
    pub auto_memory_enabled: bool,
    /// 是否为ANT类型用户。
    /// ANT用户支持额外的隔离模式（如remote）。
    pub user_type_ant: bool,
}

/// 从所有加载的定义中解析活跃Agent列表。
///
/// 类似TypeScript的 `getActiveAgentsFromList` 实现。
/// 按优先级排序并去除重复的Agent类型名称。
///
/// # 参数
/// - `all_agents`: 所有Agent定义的数组
///
/// # 返回值
/// 按优先级排序后的活跃Agent列表（已去重）
///
/// # 规则
/// - LocalSettings不参与活跃竞争（被过滤掉）
/// - 同名Agent按优先级选择胜出者
/// - 优先级：built-in < plugin < user < project < flag < policy
pub fn resolve_active_agent_definitions(all_agents: &[AgentDefinition]) -> Vec<AgentDefinition> {
    // 过滤出有活跃优先级的Agent（排除LocalSettings）
    let mut sorted = all_agents
        .iter()
        .filter(|agent| agent.source.active_rank().is_some())
        .cloned()
        .collect::<Vec<_>>();

    // 按优先级排序（优先级数字越小，越优先）
    sorted.sort_by_key(|agent| agent.source.active_rank().unwrap_or(u8::MAX));

    // 去重并保持顺序
    let mut order = Vec::<String>::new();
    let mut map = HashMap::<String, AgentDefinition>::new();

    // 遍历排序后的Agent列表
    for agent in sorted {
        // 如果该类型名称第一次出现，记录顺序
        if !map.contains_key(&agent.agent_type) {
            order.push(agent.agent_type.clone());
        }
        // 将Agent插入map（同名会被更高优先级覆盖）
        map.insert(agent.agent_type.clone(), agent);
    }

    // 按原始顺序返回去重后的活跃Agent列表
    order
        .into_iter()
        .filter_map(|agent_type| map.remove(&agent_type))
        .collect()
}

/// 解析Agent定义的覆盖关系（用于 `/agents` 展示层）。
///
/// 复刻TypeScript `agentDisplay.ts#resolveAgentOverrides` 的展示层覆盖标注功能。
/// 标注哪些Agent定义被更高优先级的同名Agent覆盖。
///
/// # 参数
/// - `all_agents`: 所有Agent定义的数组
/// - `active_agents`: 已解析的活跃Agent列表
///
/// # 返回值
/// 包含覆盖信息的Agent定义列表
///
/// # 功能说明
/// 对于每个Agent，如果它被活跃列表中的同名Agent覆盖，
/// 则 `overridden_by` 字段会指向覆盖来源
pub fn resolve_agent_overrides_for_display(
    all_agents: &[AgentDefinition],
    active_agents: &[AgentDefinition],
) -> Vec<ResolvedAgentDefinition> {
    // 构建活跃Agent的映射表（按类型名称索引）
    let mut active_map = HashMap::<String, &AgentDefinition>::new();
    for agent in active_agents {
        active_map.insert(agent.agent_type.clone(), agent);
    }

    // 去重集合（防止同名同来源重复）
    let mut seen = std::collections::HashSet::<(String, AgentDefinitionSource)>::new();
    let mut resolved = Vec::new();

    // 遍历所有Agent定义
    for agent in all_agents {
        // 创建去重键
        let key = (agent.agent_type.clone(), agent.source);

        // 如果已经处理过该组合，跳过
        if !seen.insert(key) {
            continue;
        }

        // 检查是否被活跃Agent覆盖
        let overridden_by = active_map
            .get(&agent.agent_type)
            .and_then(|active| (active.source != agent.source).then_some(active.source));

        // 添加到结果列表
        resolved.push(ResolvedAgentDefinition {
            agent: agent.clone(),
            overridden_by,
        });
    }

    resolved
}

/// 按显示名称排序Agent列表。
///
/// 复刻TypeScript `compareAgentsByName` 的大小写不敏感agentType排序功能。
///
/// # 参数
/// - `agents`: 待排序的Agent定义列表（可变引用）
///
/// # 排序规则
/// 1. 首先按agentType的小写形式排序（大小写不敏感）
/// 2. 然后按原始agentType排序（处理大小写相同的情况）
pub fn sort_agents_by_display_name(agents: &mut [ResolvedAgentDefinition]) {
    agents.sort_by(|left, right| {
        left.agent
            .agent_type
            .to_ascii_lowercase()
            .cmp(&right.agent.agent_type.to_ascii_lowercase())
            .then_with(|| left.agent.agent_type.cmp(&right.agent.agent_type))
    });
}

/// 分割Markdown文件的前置元数据部分。
///
/// 从Markdown文本中提取YAML前置元数据和正文内容。
///
/// # 参数
/// - `source`: Markdown源文本
///
/// # 返回值
/// - `Some((HashMap, &str, &str))`: 成功分割时返回（键值对、前置元数据原文、正文）
/// - `None`: 没有找到有效的前置元数据块
///
/// # 格式要求
/// 前置元数据必须以 `---` 开始和结束：
/// ```text
/// ---
/// name: agent-name
/// description: Agent描述
/// ---
/// 正文内容
/// ```
fn split_frontmatter(source: &str) -> Option<(HashMap<String, String>, &str, &str)> {
    // 检查第一行是否为起始标记 `---`
    if source.lines().next()?.trim() != "---" {
        return None;
    }

    // 初始化前置元数据存储
    let mut frontmatter = HashMap::new();
    let mut pending_list_key: Option<String> = None;
    let mut pending_list_items: Vec<String> = Vec::new();
    let mut frontmatter_start = None;
    let mut frontmatter_end = None;
    let mut body_start = None;
    let mut offset = 0;

    // 遍历所有行以找到前置元数据结束标记。
    // 使用 split_inclusive 保留每行的真实换行符（\n 或 \r\n），使字节偏移量准确；
    // 内容判断时再去掉换行符，与 str::lines() 的语义保持一致。
    for raw_line in source.split_inclusive('\n') {
        let line_len = raw_line.len();
        let line = raw_line.strip_suffix('\n').unwrap_or(raw_line);
        let line = line.strip_suffix('\r').unwrap_or(line);

        // 处理第一行（起始标记）
        if offset == 0 {
            offset += line_len;
            frontmatter_start = Some(offset);
            continue;
        }

        // 检查是否到达结束标记 `---`
        if line.trim() == "---" {
            // 刷新待处理的列表项
            flush_frontmatter_list(
                &mut frontmatter,
                &mut pending_list_key,
                &mut pending_list_items,
            );
            frontmatter_end = Some(offset);
            body_start = Some(offset + line_len);
            break;
        }

        let trimmed = line.trim();

        // 处理列表项（以 `-` 开头或缩进的行）
        if let Some(key) = pending_list_key.as_ref() {
            if line.starts_with(' ') || line.starts_with('\t') || trimmed.starts_with('-') {
                if let Some(item) = parse_frontmatter_list_item(trimmed) {
                    pending_list_items.push(item);
                }
                offset += line_len;
                continue;
            }
            // 列表结束，将累积的列表项合并为字符串
            let key = key.clone();
            frontmatter.insert(key, pending_list_items.join(","));
            pending_list_key = None;
            pending_list_items.clear();
        }

        // 解析键值对（以 `:` 分隔）
        if let Some((key, value)) = line.split_once(':') {
            let key = key.trim().to_string();
            let value = value.trim();

            if value.is_empty() {
                // 值为空，可能是列表项的开始
                pending_list_key = Some(key);
                pending_list_items.clear();
            } else {
                // 将键值对插入前置元数据
                frontmatter.insert(key, trim_frontmatter_scalar(value).to_string());
            }
        }
        offset += line_len;
    }

    // 获取正文起始位置
    let body_start = body_start?;

    // 提取前置元数据原文
    let frontmatter_text = source
        .get(frontmatter_start?..frontmatter_end?)
        .unwrap_or_default();

    // 提取正文内容
    let body = source.get(body_start..).unwrap_or_default();

    Some((frontmatter, frontmatter_text, body))
}

/// 前置元数据YAML行结构。
///
/// 用于解析嵌套的YAML结构时跟踪缩进层级。
#[derive(Debug, Clone, PartialEq, Eq)]
struct FrontmatterYamlLine {
    /// 缩进空格数。
    indent: usize,
    /// 行文本内容（已去除缩进）。
    text: String,
}

/// 解析Markdown前置元数据中的MCP服务器配置。
///
/// 从前置元数据文本中提取 `mcpServers` 字段。
///
/// # 参数
/// - `frontmatter_text`: 前置元数据原文
///
/// # 返回值
/// MCP服务器配置数组，每个元素可以是字符串或对象
fn parse_markdown_mcp_servers(frontmatter_text: &str) -> Vec<serde_json::Value> {
    // 尝试解析 mcpServers 字段
    let Some(value) = parse_frontmatter_yaml_value(frontmatter_text, "mcpServers") else {
        return Vec::new();
    };

    // 根据类型处理
    match value {
        // 数组类型：过滤有效元素
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter(|item| item.is_string() || item.is_object())
            .collect(),
        _ => Vec::new(),
    }
}

/// 解析前置元数据中的字符串数组字段。
///
/// 从前置元数据文本中提取指定键的字符串数组值。
///
/// # 参数
/// - `frontmatter_text`: 前置元数据原文
/// - `key`: 要提取的字段键名
///
/// # 返回值
/// 字符串数组（支持单个字符串或数组格式）
fn parse_frontmatter_yaml_string_array(frontmatter_text: &str, key: &str) -> Vec<String> {
    // 尝试解析指定键的值
    let Some(value) = parse_frontmatter_yaml_value(frontmatter_text, key) else {
        return Vec::new();
    };

    // 根据类型处理
    match value {
        // 单个字符串：转换为单元素数组
        serde_json::Value::String(value) => vec![value],
        // 数组类型：提取所有字符串元素
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter_map(|item| item.as_str().map(ToString::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

/// 解析Markdown前置元数据中的钩子配置。
///
/// 从前置元数据文本中提取 `hooks` 字段。
///
/// # 参数
/// - `frontmatter_text`: 前置元数据原文
///
/// # 返回值
/// - `Some(serde_json::Value)`: 存在有效的非空钩子配置
/// - `None`: 没有钩子配置或配置为空
fn parse_markdown_hooks(frontmatter_text: &str) -> Option<serde_json::Value> {
    // 解析 hooks 字段
    let value = parse_frontmatter_yaml_value(frontmatter_text, "hooks")?;

    // 只有非空对象才返回
    value
        .as_object()
        .is_some_and(|object| !object.is_empty())
        .then_some(value)
}

/// 解析前置元数据YAML值。
///
/// 从前置元数据文本中提取指定键的YAML值。
/// 支持标量、数组、映射等YAML类型。
///
/// # 参数
/// - `frontmatter_text`: 前置元数据原文
/// - `key`: 要提取的字段键名
///
/// # 返回值
/// - `Some(serde_json::Value)`: 成功解析的值
/// - `None`: 未找到指定键或解析失败
fn parse_frontmatter_yaml_value(frontmatter_text: &str, key: &str) -> Option<serde_json::Value> {
    let mut lines = frontmatter_text.lines().peekable();

    // 遍历查找指定键
    while let Some(line) = lines.next() {
        // 跳过非顶级行
        if leading_spaces(line) != 0 {
            continue;
        }

        // 检查是否为键值对
        let Some((line_key, value)) = line.split_once(':') else {
            continue;
        };

        // 检查键是否匹配
        if line_key.trim() != key {
            continue;
        }

        let value = value.trim();

        // 如果值不为空，直接解析标量或流式格式
        if !value.is_empty() {
            return Some(parse_frontmatter_scalar_or_flow(value));
        }

        // 值为空，可能是块级结构（数组或映射）
        let mut block = Vec::new();

        // 收集缩进的子行
        while let Some(next) = lines.peek().copied() {
            let trimmed = next.trim();

            // 跳过空行
            if trimmed.is_empty() {
                lines.next();
                continue;
            }

            // 遇到新的顶级键或非缩进行，停止
            if leading_spaces(next) == 0 && next.split_once(':').is_some() {
                break;
            }

            // 添加到块中
            block.push(to_frontmatter_yaml_line(next));
            lines.next();
        }

        // 解析块级结构
        return parse_frontmatter_yaml_block(&block);
    }
    None
}

fn to_frontmatter_yaml_line(line: &str) -> FrontmatterYamlLine {
    FrontmatterYamlLine {
        indent: leading_spaces(line),
        text: line.trim().to_string(),
    }
}

fn parse_frontmatter_yaml_block(lines: &[FrontmatterYamlLine]) -> Option<serde_json::Value> {
    let start = lines.iter().position(|line| !line.text.is_empty())?;
    parse_frontmatter_yaml_node(lines, &mut start.clone(), lines[start].indent)
}

fn parse_frontmatter_yaml_node(
    lines: &[FrontmatterYamlLine],
    index: &mut usize,
    indent: usize,
) -> Option<serde_json::Value> {
    let line = lines.get(*index)?;
    if line.indent < indent {
        return None;
    }
    if line.text.starts_with("- ") {
        parse_frontmatter_yaml_sequence(lines, index, line.indent)
    } else {
        parse_frontmatter_yaml_mapping(lines, index, line.indent)
    }
}

fn parse_frontmatter_yaml_sequence(
    lines: &[FrontmatterYamlLine],
    index: &mut usize,
    indent: usize,
) -> Option<serde_json::Value> {
    let mut items = Vec::new();
    while let Some(line) = lines.get(*index) {
        if line.indent < indent || line.indent == indent && !line.text.starts_with("- ") {
            break;
        }
        if line.indent > indent {
            break;
        }

        let item = line.text.trim_start_matches("-").trim();
        *index += 1;
        if item.is_empty() {
            if lines.get(*index).is_some_and(|next| next.indent > indent) {
                let child_indent = lines[*index].indent;
                if let Some(value) = parse_frontmatter_yaml_node(lines, index, child_indent) {
                    items.push(value);
                }
            } else {
                items.push(serde_json::Value::Null);
            }
            continue;
        }

        if let Some((key, value)) = item.split_once(':') {
            let key = key.trim();
            let value = value.trim();
            if value.is_empty() {
                let mut object = serde_json::Map::new();
                if lines.get(*index).is_some_and(|next| next.indent > indent) {
                    let child_indent = lines[*index].indent;
                    let child = parse_frontmatter_yaml_node(lines, index, child_indent)
                        .unwrap_or(serde_json::Value::Null);
                    object.insert(key.to_string(), child);
                } else {
                    object.insert(key.to_string(), serde_json::Value::Null);
                }
                items.push(serde_json::Value::Object(object));
            } else {
                let mut object = serde_json::Map::new();
                object.insert(key.to_string(), parse_frontmatter_scalar_or_flow(value));
                merge_following_mapping_entries(lines, index, indent, &mut object);
                items.push(serde_json::Value::Object(object));
            }
        } else {
            items.push(parse_frontmatter_scalar_or_flow(item));
        }
    }
    Some(serde_json::Value::Array(items))
}

fn parse_frontmatter_yaml_mapping(
    lines: &[FrontmatterYamlLine],
    index: &mut usize,
    indent: usize,
) -> Option<serde_json::Value> {
    let mut object = serde_json::Map::new();
    while let Some(line) = lines.get(*index) {
        if line.indent < indent || line.indent == indent && line.text.starts_with("- ") {
            break;
        }
        if line.indent > indent {
            break;
        }
        let Some((key, value)) = line.text.split_once(':') else {
            *index += 1;
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        *index += 1;
        if value.is_empty() {
            if lines.get(*index).is_some_and(|next| next.indent > indent) {
                let child_indent = lines[*index].indent;
                let child = parse_frontmatter_yaml_node(lines, index, child_indent)
                    .unwrap_or(serde_json::Value::Null);
                object.insert(key.to_string(), child);
            } else {
                object.insert(key.to_string(), serde_json::Value::Null);
            }
        } else {
            object.insert(key.to_string(), parse_frontmatter_scalar_or_flow(value));
        }
    }
    Some(serde_json::Value::Object(object))
}

fn merge_following_mapping_entries(
    lines: &[FrontmatterYamlLine],
    index: &mut usize,
    sequence_indent: usize,
    object: &mut serde_json::Map<String, serde_json::Value>,
) {
    while let Some(line) = lines.get(*index) {
        if line.indent <= sequence_indent || line.text.starts_with("- ") {
            break;
        }
        let entry_indent = line.indent;
        let Some((key, value)) = line.text.split_once(':') else {
            break;
        };
        let key = key.trim().to_string();
        let value = value.trim();
        *index += 1;
        if value.is_empty() {
            if lines
                .get(*index)
                .is_some_and(|next| next.indent > entry_indent)
            {
                let child_indent = lines[*index].indent;
                let child = parse_frontmatter_yaml_node(lines, index, child_indent)
                    .unwrap_or(serde_json::Value::Null);
                object.insert(key, child);
            } else {
                object.insert(key, serde_json::Value::Null);
            }
        } else {
            object.insert(key, parse_frontmatter_scalar_or_flow(value));
        }
    }
}

fn parse_frontmatter_scalar_or_flow(value: &str) -> serde_json::Value {
    let trimmed = trim_frontmatter_scalar(value.trim());
    if trimmed.eq_ignore_ascii_case("true") {
        return serde_json::Value::Bool(true);
    }
    if trimmed.eq_ignore_ascii_case("false") {
        return serde_json::Value::Bool(false);
    }
    if let Ok(number) = trimmed.parse::<i64>() {
        return serde_json::Value::Number(number.into());
    }
    if let Some(inner) = trimmed
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
    {
        return serde_json::Value::Array(
            parse_tool_list_from_cli_like_ts(&[inner])
                .into_iter()
                .map(serde_json::Value::String)
                .collect(),
        );
    }
    serde_json::Value::String(trimmed.to_string())
}

fn leading_spaces(value: &str) -> usize {
    value.chars().take_while(|ch| *ch == ' ').count()
}

fn flush_frontmatter_list(
    frontmatter: &mut HashMap<String, String>,
    pending_list_key: &mut Option<String>,
    pending_list_items: &mut Vec<String>,
) {
    if let Some(key) = pending_list_key.take() {
        frontmatter.insert(key, pending_list_items.join(","));
        pending_list_items.clear();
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

fn frontmatter_non_empty(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn parse_agent_tools_from_frontmatter(value: Option<&String>) -> Option<Vec<String>> {
    let value = value?;
    if value.trim().is_empty() {
        return Some(Vec::new());
    }
    let parsed = parse_tool_list_from_cli_like_ts(&[value.as_str()]);
    if parsed.iter().any(|tool| tool == "*") {
        None
    } else {
        Some(parsed)
    }
}

fn parse_agent_tools_from_json(value: Option<&serde_json::Value>) -> Option<Vec<String>> {
    let value = value?;
    let parsed = match value {
        serde_json::Value::Null => Vec::new(),
        serde_json::Value::String(value) if value.is_empty() => Vec::new(),
        serde_json::Value::String(value) => parse_tool_list_from_cli_like_ts(&[value]),
        serde_json::Value::Array(values) => parse_tool_list_from_cli_like_ts(
            &values
                .iter()
                .filter_map(serde_json::Value::as_str)
                .collect::<Vec<_>>(),
        ),
        _ => Vec::new(),
    };
    if parsed.iter().any(|tool| tool == "*") {
        None
    } else {
        Some(parsed)
    }
}

fn parse_slash_tools_from_frontmatter(value: Option<&String>) -> Vec<String> {
    value
        .map(|value| parse_tool_list_from_cli_like_ts(&[value.as_str()]))
        .unwrap_or_default()
}

fn parse_json_string_array(value: &serde_json::Value) -> Vec<String> {
    match value {
        serde_json::Value::String(value) => parse_tool_list_from_cli_like_ts(&[value]),
        serde_json::Value::Array(values) => values
            .iter()
            .filter_map(serde_json::Value::as_str)
            .map(ToString::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

fn parse_tool_list_from_cli_like_ts(values: &[&str]) -> Vec<String> {
    let mut result = Vec::new();
    for value in values {
        let trimmed = value
            .trim()
            .strip_prefix('[')
            .and_then(|value| value.strip_suffix(']'))
            .unwrap_or(value.trim());
        if trimmed.is_empty() {
            continue;
        }
        let mut current = String::new();
        let mut is_in_parens = false;
        for ch in trimmed.chars() {
            match ch {
                '(' => {
                    is_in_parens = true;
                    current.push(ch);
                }
                ')' => {
                    is_in_parens = false;
                    current.push(ch);
                }
                ',' if !is_in_parens => {
                    push_tool_part(&mut result, &mut current);
                }
                _ => current.push(ch),
            }
        }
        push_tool_part(&mut result, &mut current);
    }
    result
}

fn push_tool_part(result: &mut Vec<String>, current: &mut String) {
    let value = current.trim().trim_matches('"').trim_matches('\'');
    if !value.is_empty() {
        result.push(value.to_string());
    }
    current.clear();
}

fn inject_memory_tools(tools: &mut Vec<String>) {
    for tool in ["Write", "Edit", "Read"] {
        if !tools.iter().any(|item| item == tool) {
            tools.push(tool.to_string());
        }
    }
}

fn parse_model(value: &str) -> Option<String> {
    parse_model_str(value)
}

fn filename_stem_from_path_text(path: &str) -> Option<String> {
    let filename = path
        .rsplit(['/', '\\'])
        .next()
        .filter(|value| !value.is_empty())?;
    let stem = filename
        .strip_suffix(".md")
        .or_else(|| filename.strip_suffix(".MD"))
        .unwrap_or(filename);
    (!stem.is_empty()).then(|| stem.to_string())
}

fn parse_model_str(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else if trimmed.eq_ignore_ascii_case("inherit") {
        Some("inherit".to_string())
    } else {
        Some(trimmed.to_string())
    }
}

fn parse_effort(value: &str) -> Option<AgentEffort> {
    let trimmed = value.trim();
    if ["low", "medium", "high", "max"].contains(&trimmed) {
        Some(AgentEffort::Level(trimmed.to_string()))
    } else {
        parse_positive_int_from_frontmatter(trimmed).map(AgentEffort::Tokens)
    }
}

fn parse_json_effort(value: &serde_json::Value) -> Option<AgentEffort> {
    match value {
        serde_json::Value::String(value) => parse_effort(value),
        serde_json::Value::Number(number) => number
            .as_u64()
            .filter(|value| *value > 0 && *value <= u32::MAX as u64)
            .map(|value| AgentEffort::Tokens(value as u32)),
        _ => None,
    }
}

fn parse_positive_int_from_frontmatter(value: &str) -> Option<u32> {
    value.trim().parse::<u32>().ok().filter(|value| *value > 0)
}

fn parse_true_only_bool(value: Option<&String>) -> Option<bool> {
    match value.map(|value| value.trim()) {
        Some("true") => Some(true),
        _ => None,
    }
}

fn parse_enum_string(value: Option<&String>, valid: &[&str]) -> Option<String> {
    let value = value?.trim();
    valid.contains(&value).then(|| value.to_string())
}

fn is_valid_permission_mode(value: &str) -> bool {
    matches!(
        value,
        "acceptEdits" | "bypassPermissions" | "default" | "dontAsk" | "plan" | "auto" | "bubble"
    )
}

fn is_valid_agent_color(value: &str) -> bool {
    matches!(
        value,
        "red" | "orange" | "yellow" | "green" | "blue" | "purple" | "pink" | "cyan"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(agent_type: &str, source: AgentDefinitionSource, prompt: &str) -> AgentDefinition {
        AgentDefinition {
            agent_type: agent_type.to_string(),
            when_to_use: format!("use {agent_type}"),
            tools: None,
            disallowed_tools: None,
            skills: Vec::new(),
            mcp_servers: Vec::new(),
            required_mcp_servers: Vec::new(),
            hooks: None,
            source,
            filename: None,
            base_dir: None,
            color: None,
            model: None,
            effort: None,
            permission_mode: None,
            max_turns: None,
            background: None,
            memory: None,
            isolation: None,
            initial_prompt: None,
            system_prompt: prompt.to_string(),
            plugin: None,
        }
    }

    #[test]
    fn markdown_agent_definition_parses_frontmatter_like_ts_load_agents_dir() {
        let markdown = r#"---
name: reviewer
description: Review code\nFind bugs
tools:
  - Read
  - Bash(git diff:*)
disallowedTools: Write, Edit
skills: docs, tests
model: InHerit
effort: 7
permissionMode: dontAsk
maxTurns: "5"
background: "true"
memory: user
isolation: worktree
initialPrompt: Start here
color: orange
requiredMcpServers:
  - Browser
  - postgres
---

  Prompt body
        "#;

        let parsed = parse_agent_definition_from_markdown(
            "agents/reviewer.md",
            ".poem/agents",
            AgentDefinitionSource::ProjectSettings,
            markdown,
            AgentDefinitionParseOptions {
                auto_memory_enabled: true,
                user_type_ant: false,
            },
        )
        .unwrap()
        .unwrap();

        assert_eq!(parsed.agent_type, "reviewer");
        assert_eq!(parsed.when_to_use, "Review code\nFind bugs");
        assert_eq!(
            parsed.tools,
            Some(vec![
                "Read".to_string(),
                "Bash(git diff:*)".to_string(),
                "Write".to_string(),
                "Edit".to_string()
            ])
        );
        assert_eq!(
            parsed.disallowed_tools,
            Some(vec!["Write".to_string(), "Edit".to_string()])
        );
        assert_eq!(parsed.skills, vec!["docs", "tests"]);
        assert_eq!(parsed.model.as_deref(), Some("inherit"));
        assert_eq!(parsed.effort, Some(AgentEffort::Tokens(7)));
        assert_eq!(parsed.permission_mode.as_deref(), Some("dontAsk"));
        assert_eq!(parsed.max_turns, Some(5));
        assert_eq!(parsed.background, Some(true));
        assert_eq!(parsed.memory.as_deref(), Some("user"));
        assert_eq!(parsed.isolation.as_deref(), Some("worktree"));
        assert_eq!(parsed.initial_prompt.as_deref(), Some("Start here"));
        assert_eq!(parsed.color.as_deref(), Some("orange"));
        assert_eq!(
            parsed.required_mcp_servers,
            vec!["Browser".to_string(), "postgres".to_string()]
        );
        assert_eq!(parsed.filename.as_deref(), Some("reviewer"));
        assert_eq!(parsed.system_prompt, "Prompt body");
    }

    #[test]
    fn markdown_agent_definition_parses_hooks_and_mcp_servers_like_ts_load_agents_dir() {
        let markdown = r#"---
name: reviewer
description: Review code
mcpServers:
  - slack
  - browser:
      type: stdio
      command: node
      args:
        - server.js
hooks:
  PreToolUse:
    - matcher: Bash
      hooks:
        - type: command
          command: echo pre
          timeout: 5
  Stop:
    - hooks:
        - type: command
          command: echo stop
---
Prompt body
"#;

        let parsed = parse_agent_definition_from_markdown(
            "agents/reviewer.md",
            ".poem/agents",
            AgentDefinitionSource::ProjectSettings,
            markdown,
            AgentDefinitionParseOptions::default(),
        )
        .unwrap()
        .unwrap();

        assert_eq!(
            parsed.mcp_servers,
            vec![
                serde_json::json!("slack"),
                serde_json::json!({
                    "browser": {
                        "type": "stdio",
                        "command": "node",
                        "args": ["server.js"]
                    }
                })
            ]
        );
        assert_eq!(
            parsed
                .hooks
                .as_ref()
                .and_then(serde_json::Value::as_object)
                .map(|hooks| hooks.keys().cloned().collect::<Vec<_>>()),
            Some(vec!["PreToolUse".to_string(), "Stop".to_string()])
        );
        assert_eq!(
            parsed
                .hooks
                .as_ref()
                .and_then(|hooks| hooks.pointer("/PreToolUse/0/hooks/0/command")),
            Some(&serde_json::json!("echo pre"))
        );
        assert_eq!(
            parsed
                .hooks
                .as_ref()
                .and_then(|hooks| hooks.pointer("/Stop/0/hooks/0/command")),
            Some(&serde_json::json!("echo stop"))
        );
    }

    #[test]
    fn markdown_agent_definition_skips_reference_docs_and_reports_missing_description_like_ts() {
        let skipped = parse_agent_definition_from_markdown(
            "agents/reference.md",
            ".poem/agents",
            AgentDefinitionSource::UserSettings,
            "---\ndescription: reference only\n---\nbody",
            AgentDefinitionParseOptions::default(),
        )
        .unwrap();
        assert!(skipped.is_none());

        let failed = parse_agent_definition_from_markdown(
            "agents/bad.md",
            ".poem/agents",
            AgentDefinitionSource::UserSettings,
            "---\nname: bad\n---\nbody",
            AgentDefinitionParseOptions::default(),
        )
        .unwrap_err();
        assert_eq!(failed.kind, AgentParseFailureKind::MissingDescription);
    }

    #[test]
    fn plugin_agent_definition_qualifies_name_and_ignores_permission_mode_like_ts() {
        let markdown = r#"---
name: reviewer
description: Plugin reviewer
tools:
  - Read
permissionMode: bypassPermissions
model: inherit
background: true
---
Plugin prompt.
"#;

        let parsed = parse_plugin_agent_definition_from_markdown(
            "plugins/code/agents/security/reviewer.md",
            "plugins/code",
            "code",
            &["security".to_string()],
            "code@market",
            markdown,
            AgentDefinitionParseOptions::default(),
        )
        .unwrap()
        .unwrap();

        assert_eq!(parsed.agent_type, "code:security:reviewer");
        assert_eq!(parsed.source, AgentDefinitionSource::Plugin);
        assert_eq!(parsed.plugin.as_deref(), Some("code@market"));
        assert_eq!(parsed.filename.as_deref(), Some("reviewer"));
        assert_eq!(parsed.when_to_use, "Plugin reviewer");
        assert_eq!(parsed.tools, Some(vec!["Read".to_string()]));
        assert_eq!(parsed.permission_mode, None);
        assert_eq!(parsed.model.as_deref(), Some("inherit"));
        assert_eq!(parsed.background, Some(true));
        assert_eq!(parsed.system_prompt, "Plugin prompt.");
    }

    #[test]
    fn plugin_agent_definition_uses_filename_and_default_description_without_frontmatter_like_ts() {
        let parsed = parse_plugin_agent_definition_from_markdown(
            "plugins/code/agents/audit.md",
            "plugins/code",
            "code",
            &[],
            "code",
            "Audit plugin prompt.",
            AgentDefinitionParseOptions::default(),
        )
        .unwrap()
        .unwrap();

        assert_eq!(parsed.agent_type, "code:audit");
        assert_eq!(parsed.when_to_use, "Agent from code plugin");
        assert_eq!(parsed.filename.as_deref(), Some("audit"));
        assert_eq!(parsed.system_prompt, "Audit plugin prompt.");
    }

    #[test]
    fn json_agent_definition_matches_ts_tools_and_model_semantics() {
        let parsed = parse_agent_definition_from_json(
            "json-agent",
            &serde_json::json!({
                "description": "Use JSON",
                "prompt": "System prompt",
                "tools": "*",
                "model": " InHerit ",
                "permissionMode": "plan",
                "mcpServers": [
                    {"type": "stdio", "name": "browser", "command": "node"}
                ],
                "requiredMcpServers": ["Browser"],
                "hooks": {
                    "PreToolUse": [],
                    "Stop": []
                },
                "maxTurns": 3,
                "background": true,
                "memory": "project"
            }),
            AgentDefinitionSource::FlagSettings,
            AgentDefinitionParseOptions {
                auto_memory_enabled: true,
                user_type_ant: false,
            },
        )
        .unwrap();

        assert_eq!(parsed.agent_type, "json-agent");
        assert_eq!(parsed.tools, None);
        assert_eq!(parsed.model.as_deref(), Some("inherit"));
        assert_eq!(parsed.permission_mode.as_deref(), Some("plan"));
        assert_eq!(parsed.mcp_servers.len(), 1);
        assert_eq!(parsed.required_mcp_servers, vec!["Browser".to_string()]);
        assert_eq!(
            parsed.mcp_servers[0]
                .get("name")
                .and_then(serde_json::Value::as_str),
            Some("browser")
        );
        assert_eq!(
            parsed
                .hooks
                .as_ref()
                .and_then(serde_json::Value::as_object)
                .map(|hooks| hooks.keys().cloned().collect::<Vec<_>>()),
            Some(vec!["PreToolUse".to_string(), "Stop".to_string()])
        );
        assert_eq!(parsed.max_turns, Some(3));
        assert_eq!(parsed.background, Some(true));
        assert_eq!(parsed.memory.as_deref(), Some("project"));
    }

    #[test]
    fn agent_definition_accepts_internal_bubble_permission_mode_like_ts() {
        let markdown = "---\nname: forkish\ndescription: Bubble permissions\npermissionMode: bubble\n---\nbody";
        let parsed = parse_agent_definition_from_markdown(
            "agents/forkish.md",
            ".poem/agents",
            AgentDefinitionSource::ProjectSettings,
            markdown,
            AgentDefinitionParseOptions::default(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(parsed.permission_mode.as_deref(), Some("bubble"));

        let parsed_json = parse_agent_definition_from_json(
            "json-bubble",
            &serde_json::json!({
                "description": "Bubble permissions",
                "prompt": "body",
                "permissionMode": "bubble"
            }),
            AgentDefinitionSource::FlagSettings,
            AgentDefinitionParseOptions::default(),
        )
        .unwrap();
        assert_eq!(parsed_json.permission_mode.as_deref(), Some("bubble"));
    }

    #[test]
    fn active_agent_resolution_overrides_in_ts_source_order_without_reordering_keys() {
        let active = resolve_active_agent_definitions(&[
            agent("same", AgentDefinitionSource::ProjectSettings, "project"),
            agent("builtin-only", AgentDefinitionSource::BuiltIn, "built-in"),
            agent("same", AgentDefinitionSource::BuiltIn, "built-in"),
            agent("same", AgentDefinitionSource::Plugin, "plugin"),
            agent("same", AgentDefinitionSource::UserSettings, "user"),
            agent("same", AgentDefinitionSource::LocalSettings, "local"),
            agent("same", AgentDefinitionSource::PolicySettings, "policy"),
            agent("flag-only", AgentDefinitionSource::FlagSettings, "flag"),
        ]);

        assert_eq!(
            active
                .iter()
                .map(|agent| agent.agent_type.as_str())
                .collect::<Vec<_>>(),
            vec!["builtin-only", "same", "flag-only"]
        );
        let same = active
            .iter()
            .find(|agent| agent.agent_type == "same")
            .unwrap();
        assert_eq!(same.source, AgentDefinitionSource::PolicySettings);
        assert_eq!(same.system_prompt, "policy");

        let project_wins_over_local_like_ts_current_agent_groups =
            resolve_active_agent_definitions(&[
                agent("same", AgentDefinitionSource::ProjectSettings, "project"),
                agent("same", AgentDefinitionSource::LocalSettings, "local"),
            ]);
        assert_eq!(
            project_wins_over_local_like_ts_current_agent_groups[0].source,
            AgentDefinitionSource::ProjectSettings
        );
        assert_eq!(
            project_wins_over_local_like_ts_current_agent_groups[0].system_prompt,
            "project"
        );

        let only_local_is_not_active_like_ts_current_agent_groups =
            resolve_active_agent_definitions(&[agent(
                "same",
                AgentDefinitionSource::LocalSettings,
                "local",
            )]);
        assert!(only_local_is_not_active_like_ts_current_agent_groups.is_empty());

        let flag_wins_when_local_is_present_but_not_active = resolve_active_agent_definitions(&[
            agent("same", AgentDefinitionSource::LocalSettings, "local"),
            agent("same", AgentDefinitionSource::FlagSettings, "flag"),
        ]);
        assert_eq!(
            flag_wins_when_local_is_present_but_not_active[0].source,
            AgentDefinitionSource::FlagSettings
        );
        assert_eq!(
            flag_wins_when_local_is_present_but_not_active[0].system_prompt,
            "flag"
        );
    }

    #[test]
    fn display_override_resolution_deduplicates_and_labels_like_ts_agent_display() {
        let all = vec![
            agent("same", AgentDefinitionSource::ProjectSettings, "project"),
            agent(
                "same",
                AgentDefinitionSource::ProjectSettings,
                "project duplicate",
            ),
            agent("same", AgentDefinitionSource::LocalSettings, "local"),
            agent("solo", AgentDefinitionSource::UserSettings, "user"),
        ];
        let active = resolve_active_agent_definitions(&all);

        let resolved = resolve_agent_overrides_for_display(&all, &active);

        assert_eq!(resolved.len(), 3);
        let project = resolved
            .iter()
            .find(|agent| {
                agent.agent.agent_type == "same"
                    && agent.agent.source == AgentDefinitionSource::ProjectSettings
            })
            .unwrap();
        assert_eq!(project.overridden_by, None);
        let local = resolved
            .iter()
            .find(|agent| {
                agent.agent.agent_type == "same"
                    && agent.agent.source == AgentDefinitionSource::LocalSettings
            })
            .unwrap();
        assert_eq!(
            local.overridden_by,
            Some(AgentDefinitionSource::ProjectSettings)
        );
        let solo = resolved
            .iter()
            .find(|agent| agent.agent.agent_type == "solo")
            .unwrap();
        assert_eq!(solo.overridden_by, None);
    }

    #[test]
    fn display_agent_sort_is_case_insensitive_like_ts_agent_display() {
        let mut resolved = vec![
            ResolvedAgentDefinition {
                agent: agent("zeta", AgentDefinitionSource::UserSettings, "z"),
                overridden_by: None,
            },
            ResolvedAgentDefinition {
                agent: agent("Alpha", AgentDefinitionSource::UserSettings, "a"),
                overridden_by: None,
            },
            ResolvedAgentDefinition {
                agent: agent("beta", AgentDefinitionSource::UserSettings, "b"),
                overridden_by: None,
            },
        ];

        sort_agents_by_display_name(&mut resolved);

        assert_eq!(
            resolved
                .iter()
                .map(|agent| agent.agent.agent_type.as_str())
                .collect::<Vec<_>>(),
            vec!["Alpha", "beta", "zeta"]
        );
    }

    #[test]
    fn isolation_remote_is_ant_only_like_ts_load_agents_dir() {
        let markdown =
            "---\nname: remote-worker\ndescription: Remote\nisolation: remote\n---\nbody";
        let external = parse_agent_definition_from_markdown(
            "remote-worker.md",
            ".poem/agents",
            AgentDefinitionSource::ProjectSettings,
            markdown,
            AgentDefinitionParseOptions {
                auto_memory_enabled: false,
                user_type_ant: false,
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(external.isolation, None);

        let ant = parse_agent_definition_from_markdown(
            "remote-worker.md",
            ".poem/agents",
            AgentDefinitionSource::ProjectSettings,
            markdown,
            AgentDefinitionParseOptions {
                auto_memory_enabled: false,
                user_type_ant: true,
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(ant.isolation.as_deref(), Some("remote"));
    }

    #[test]
    fn split_frontmatter_crlf_returns_exact_frontmatter_text_and_body() {
        let source =
            "---\r\nname: reviewer\r\ndescription: Review code\r\n---\r\nBody line\r\nSecond\r\n";

        let (frontmatter, frontmatter_text, body) =
            split_frontmatter(source).expect("CRLF frontmatter should split");

        assert_eq!(
            frontmatter.get("name").map(String::as_str),
            Some("reviewer")
        );
        assert_eq!(
            frontmatter.get("description").map(String::as_str),
            Some("Review code")
        );
        assert_eq!(
            frontmatter_text,
            "name: reviewer\r\ndescription: Review code\r\n"
        );
        assert_eq!(body, "Body line\r\nSecond\r\n");
    }

    #[test]
    fn split_frontmatter_lf_is_unchanged() {
        let source = "---\nname: reviewer\ndescription: Review code\n---\nBody line\nSecond\n";

        let (frontmatter, frontmatter_text, body) =
            split_frontmatter(source).expect("LF frontmatter should split");

        assert_eq!(
            frontmatter.get("name").map(String::as_str),
            Some("reviewer")
        );
        assert_eq!(
            frontmatter_text,
            "name: reviewer\ndescription: Review code\n"
        );
        assert_eq!(body, "Body line\nSecond\n");
    }

    #[test]
    fn markdown_agent_definition_crlf_parses_mcp_servers_and_body() {
        let markdown = "---\r\nname: reviewer\r\ndescription: Review code\r\nmcpServers:\r\n  - slack\r\n  - browser:\r\n      type: stdio\r\n      command: node\r\n---\r\nPrompt body\r\n";

        let parsed = parse_agent_definition_from_markdown(
            "agents/reviewer.md",
            ".poem/agents",
            AgentDefinitionSource::ProjectSettings,
            markdown,
            AgentDefinitionParseOptions::default(),
        )
        .unwrap()
        .unwrap();

        assert_eq!(parsed.agent_type, "reviewer");
        assert_eq!(parsed.when_to_use, "Review code");
        assert_eq!(
            parsed.mcp_servers,
            vec![
                serde_json::json!("slack"),
                serde_json::json!({
                    "browser": {
                        "type": "stdio",
                        "command": "node"
                    }
                })
            ]
        );
        assert_eq!(parsed.system_prompt, "Prompt body");
    }
}
