//! 配置类型定义。
//!
//! 定义 PoemAI 配置系统的核心数据类型，包括 API 配置、项目配置、
//! 环境变量配置、CLI 覆盖和解析后的运行配置。

use poem_i18n::{t, t_with_params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt::{Display, Formatter};
use std::fs;
use std::path::{Path, PathBuf};

pub const POEM_CODE_SETTINGS_SCHEMA_URL: &str =
    "https://json.schemastore.org/poem-code-settings.json";
pub const DEFAULT_LANGUAGE: &str = "zh-CN";

/// 规范化并校验配置语言代码。
pub fn canonicalize_language(value: &str) -> Result<String, ConfigError> {
    let normalized = value
        .trim()
        .split('.')
        .next()
        .unwrap_or(value)
        .replace('_', "-")
        .to_ascii_lowercase();
    let canonical = if normalized == "zh"
        || normalized == "zh-cn"
        || normalized == "zh-hans"
        || normalized == "zh-hans-cn"
    {
        Some("zh-CN")
    } else if normalized == "en" || normalized == "en-us" || normalized == "en-gb" {
        Some("en-US")
    } else {
        None
    };
    canonical
        .map(str::to_string)
        .ok_or_else(|| ConfigError::InvalidField {
            field: "language".to_string(),
            reason: t_with_params("config.errors.invalidLanguage", &[]),
        })
}

/// 配置错误。
///
/// 该错误表达配置文本缺失、字段非法或解析失败，不包含网络和 UI 错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    /// 必需字段缺失。
    MissingField {
        /// 缺失字段名称。
        field: String,
    },
    /// 字段值非法。
    InvalidField {
        /// 非法字段名称。
        field: String,
        /// 非法原因。
        reason: String,
    },
    /// 文件读取失败。
    Io {
        /// 文件路径。
        path: PathBuf,
        /// 错误原因。
        reason: String,
    },
}

impl Display for ConfigError {
    /// 将配置错误转换为稳定文案。
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            ConfigError::MissingField { field } => write!(
                formatter,
                "{}",
                t_with_params(
                    "config.errors.missingFieldDisplay",
                    &[("code", &code), ("field", field)],
                )
            ),
            ConfigError::InvalidField { field, reason } => write!(
                formatter,
                "{}",
                t_with_params(
                    "config.errors.invalidFieldDisplay",
                    &[("code", &code), ("field", field), ("reason", reason)],
                )
            ),
            ConfigError::Io { path, reason } => write!(
                formatter,
                "{}",
                t_with_params(
                    "config.errors.ioDisplay",
                    &[
                        ("code", &code),
                        ("path", &path.display().to_string()),
                        ("reason", reason),
                    ],
                )
            ),
        }
    }
}

impl ConfigError {
    /// 返回稳定的错误码，用于跨语言诊断与 i18n 映射。
    ///
    /// 错误码不随展示文案变化，上层（GUI `GuiError`、CLI `CliError`）据此选择翻译 key。
    pub fn error_code(&self) -> &'static str {
        match self {
            ConfigError::MissingField { .. } => "config.missingField",
            ConfigError::InvalidField { .. } => "config.invalidField",
            ConfigError::Io { .. } => "config.io",
        }
    }

    /// 返回稳定的 i18n 翻译 key，与 locale 文件条目对应。
    pub fn message_key(&self) -> &'static str {
        match self {
            ConfigError::MissingField { .. } => "config.errors.missingField",
            ConfigError::InvalidField { .. } => "config.errors.invalidField",
            ConfigError::Io { .. } => "config.errors.io",
        }
    }
}

impl Error for ConfigError {}

/// API 配置。
///
/// 该结构对应 `.poemrc.json` 中的 `api` 对象，字段保持配置语义。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApiConfig {
    /// API 格式：`anthropic`、`openai`、`responses` 或 `auto`。
    ///
    /// - **`auto`**（默认）：按 cc-switch 优先级自动探测：显式值 > base_url 路径
    ///   （`/v1/responses`、`/v1/chat/completions`）> Responses 原生模型名
    ///   （gpt-5/o-series/codex）> provider 家族回退。
    /// - **`anthropic`**：强制使用 Anthropic Messages `/v1/messages`。
    /// - **`openai`**：强制使用 OpenAI Chat Completions `/v1/chat/completions`。
    /// - **`responses`**：强制使用 OpenAI Responses `/v1/responses`（不管 base_url 或模型）。
    ///
    /// 显式设置具体值可避免因启发式误判导致模型切换时文本错乱。
    #[serde(default = "default_format")]
    pub format: String,
    /// 可选 API provider 名称。
    #[serde(default)]
    pub provider: Option<String>,
    /// 可选 API base URL。
    #[serde(default)]
    pub base_url: Option<String>,
    /// 可选 API key。
    #[serde(default)]
    pub api_key: Option<String>,
    /// 可选模型名称。
    #[serde(default)]
    pub model: Option<String>,
    /// 可选最大 token 数。
    #[serde(default)]
    pub max_tokens: Option<u32>,
    /// Explicit input context budget for custom models and proxy providers.
    #[serde(default)]
    pub context_window: Option<u32>,
    /// 可选采样温度，范围 0.0–2.0。
    #[serde(default)]
    pub temperature: Option<f64>,
    /// 可选 top-p 采样参数，范围 0.0–1.0。
    #[serde(default)]
    pub top_p: Option<f64>,
    /// 可选超时时间，单位毫秒。
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    /// 可选重试次数。
    #[serde(default)]
    pub retry_count: Option<u32>,
    /// 可选重试间隔，单位毫秒。
    #[serde(default)]
    pub retry_interval_ms: Option<u64>,
    /// 可选代理地址。
    #[serde(default)]
    pub proxy_url: Option<String>,
    /// 输入 token 每百万价格（美元），用于费用估算。
    #[serde(default)]
    pub input_price_per_million: Option<f64>,
    /// 输出 token 每百万价格（美元），用于费用估算。
    #[serde(default)]
    pub output_price_per_million: Option<f64>,
}

/// 默认 API 格式。
fn default_format() -> String {
    "auto".to_string()
}

/// 统一的 max_tokens 默认值。
///
/// 该值作为 CLI、GUI、API 层的统一默认值，避免配置不一致。
/// 选择 8192 作为平衡性能和成本的折中值。
pub const DEFAULT_MAX_TOKENS: u32 = 8192;

impl ApiConfig {
    /// 返回当前配置解析出的 provider 名称。
    ///
    /// `provider` 是新配置的明确选择；旧配置只设置 `format` 时，具体格式名兼作
    /// provider。`auto` 不代表真实 provider，因此返回 `None` 交给调用方推断或回退。
    pub fn effective_provider_name(&self) -> Option<&str> {
        self.provider
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("auto"))
            .or_else(|| {
                let format = self.format.trim();
                (!format.is_empty() && !format.eq_ignore_ascii_case("auto")).then_some(format)
            })
    }

    /// 构造 API 配置。
    ///
    /// `format` 是 API 格式；返回值使用该格式并保留其它字段为空。
    /// 当 `format` 为空时返回 `ConfigError::InvalidField`。
    pub fn new(format: impl Into<String>) -> Result<Self, ConfigError> {
        let format = format.into();
        if format.trim().is_empty() {
            return Err(ConfigError::InvalidField {
                field: "api.format".to_string(),
                reason: t_with_params("config.errors.cannotBeEmpty", &[]),
            });
        }
        Ok(Self {
            format,
            provider: None,
            base_url: None,
            api_key: None,
            model: None,
            max_tokens: None,
            context_window: None,
            temperature: None,
            top_p: None,
            timeout_ms: None,
            retry_count: None,
            retry_interval_ms: None,
            proxy_url: None,
            input_price_per_million: None,
            output_price_per_million: None,
        })
    }

    /// 合并 API 配置。
    ///
    /// `self` 是基础配置；`overlay` 是优先级更高的覆盖配置。
    /// 返回值采用逐字段覆盖策略，空字段不会覆盖已有字段。
    pub fn merge(&self, overlay: &Self) -> Self {
        let overlay_format = overlay.format.trim();
        let format_selects_provider =
            !overlay_format.is_empty() && !overlay_format.eq_ignore_ascii_case("auto");
        Self {
            format: if overlay.format.trim().is_empty() {
                self.format.clone()
            } else {
                overlay.format.clone()
            },
            provider: overlay.provider.clone().or_else(|| {
                if format_selects_provider {
                    Some(overlay_format.to_string())
                } else {
                    self.provider.clone()
                }
            }),
            base_url: overlay.base_url.clone().or_else(|| self.base_url.clone()),
            api_key: overlay.api_key.clone().or_else(|| self.api_key.clone()),
            model: overlay.model.clone().or_else(|| self.model.clone()),
            max_tokens: overlay.max_tokens.or(self.max_tokens),
            context_window: overlay.context_window.or(self.context_window),
            temperature: overlay.temperature.or(self.temperature),
            top_p: overlay.top_p.or(self.top_p),
            timeout_ms: overlay.timeout_ms.or(self.timeout_ms),
            retry_count: overlay.retry_count.or(self.retry_count),
            retry_interval_ms: overlay.retry_interval_ms.or(self.retry_interval_ms),
            proxy_url: overlay.proxy_url.clone().or_else(|| self.proxy_url.clone()),
            input_price_per_million: overlay
                .input_price_per_million
                .or(self.input_price_per_million),
            output_price_per_million: overlay
                .output_price_per_million
                .or(self.output_price_per_million),
        }
    }
}

/// 从配置层 `env` 字段提取 API 配置覆盖层。
///
/// 对齐 TS `env` 字段语义，将 `ANTHROPIC_*` / `POEMAI_*` 环境变量映射到
/// [`ApiConfig`]。该函数只读取已解析的 `ProjectConfig.env` map，不访问进程
/// 环境变量；在 loader 合并链中位于配置文件之后、`EnvConfig` 之前，确保显式
/// `api` 字段优先于 `env` 字段，而进程环境变量优先于两者。
///
/// # 优先级（同一字段内的 env 变量，后者优先级更高）
///
/// - `api_key`: `POEMAI_API_KEY` > `ANTHROPIC_API_KEY` > `ANTHROPIC_AUTH_TOKEN`
/// - `base_url`: `POEMAI_BASE_URL` > `ANTHROPIC_BASE_URL`
/// - `model`: `POEMAI_MODEL` > `ANTHROPIC_MODEL`
/// - `provider`: `POEMAI_PROVIDER` > `ANTHROPIC_PROVIDER`
/// - `proxy_url`: `POEMAI_PROXY` > `HTTPS_PROXY`
pub fn env_to_api_overlay(env: &std::collections::BTreeMap<String, String>) -> ApiConfig {
    // 优先级从高到低：先检查高优先级变量，存在则立即返回
    let api_key = env
        .get("POEMAI_API_KEY")
        .cloned()
        .or_else(|| env.get("ANTHROPIC_API_KEY").cloned())
        .or_else(|| env.get("ANTHROPIC_AUTH_TOKEN").cloned());

    let base_url = env
        .get("POEMAI_BASE_URL")
        .cloned()
        .or_else(|| env.get("ANTHROPIC_BASE_URL").cloned());

    let model = env
        .get("POEMAI_MODEL")
        .cloned()
        .or_else(|| env.get("ANTHROPIC_MODEL").cloned());

    let provider = env
        .get("POEMAI_PROVIDER")
        .cloned()
        .or_else(|| env.get("ANTHROPIC_PROVIDER").cloned());

    let proxy_url = env
        .get("POEMAI_PROXY")
        .cloned()
        .or_else(|| env.get("HTTPS_PROXY").cloned());

    ApiConfig {
        format: String::new(), // 空字符串不覆盖已有 format
        provider,
        base_url,
        api_key,
        model,
        max_tokens: None,
        context_window: None,
        temperature: env.get("POEMAI_TEMPERATURE").and_then(|v| v.parse().ok()),
        top_p: env.get("POEMAI_TOP_P").and_then(|v| v.parse().ok()),
        timeout_ms: env
            .get("POEMAI_TIMEOUT")
            .or_else(|| env.get("API_TIMEOUT_MS"))
            .and_then(|v| v.parse().ok()),
        retry_count: env.get("POEMAI_RETRY_COUNT").and_then(|v| v.parse().ok()),
        retry_interval_ms: env
            .get("POEMAI_RETRY_INTERVAL_MS")
            .and_then(|v| v.parse().ok()),
        proxy_url,
        input_price_per_million: env
            .get("POEMAI_INPUT_PRICE_PER_MILLION")
            .and_then(|v| v.parse().ok()),
        output_price_per_million: env
            .get("POEMAI_OUTPUT_PRICE_PER_MILLION")
            .and_then(|v| v.parse().ok()),
    }
}

/// 从 settings.json 的 `env` 字段提取 POEM 前缀的 API 配置覆盖层。
///
/// 优先级：POEMAI_* > POEM_*
pub fn env_to_poem_prefix_overlay(env: &std::collections::BTreeMap<String, String>) -> ApiConfig {
    let api_key = env
        .get("POEMAI_API_KEY")
        .cloned()
        .or_else(|| env.get("POEM_API_KEY").cloned());

    let base_url = env
        .get("POEMAI_BASE_URL")
        .cloned()
        .or_else(|| env.get("POEM_BASE_URL").cloned());

    let model = env
        .get("POEMAI_MODEL")
        .cloned()
        .or_else(|| env.get("POEM_MODEL").cloned());

    let provider = env
        .get("POEMAI_PROVIDER")
        .cloned()
        .or_else(|| env.get("POEM_PROVIDER").cloned());

    let proxy_url = env
        .get("POEMAI_PROXY")
        .cloned()
        .or_else(|| env.get("POEM_PROXY").cloned());

    ApiConfig {
        format: String::new(),
        provider,
        base_url,
        api_key,
        model,
        max_tokens: None,
        context_window: None,
        temperature: env.get("POEMAI_TEMPERATURE").and_then(|v| v.parse().ok()),
        top_p: env.get("POEMAI_TOP_P").and_then(|v| v.parse().ok()),
        timeout_ms: env
            .get("POEMAI_TIMEOUT")
            .or_else(|| env.get("POEM_TIMEOUT"))
            .and_then(|v| v.parse().ok()),
        retry_count: env.get("POEMAI_RETRY_COUNT").and_then(|v| v.parse().ok()),
        retry_interval_ms: env
            .get("POEMAI_RETRY_INTERVAL_MS")
            .and_then(|v| v.parse().ok()),
        proxy_url,
        input_price_per_million: env
            .get("POEMAI_INPUT_PRICE_PER_MILLION")
            .or_else(|| env.get("POEM_INPUT_PRICE_PER_MILLION"))
            .and_then(|v| v.parse().ok()),
        output_price_per_million: env
            .get("POEMAI_OUTPUT_PRICE_PER_MILLION")
            .or_else(|| env.get("POEM_OUTPUT_PRICE_PER_MILLION"))
            .and_then(|v| v.parse().ok()),
    }
}

/// 从 settings.json 的 `env` 字段提取 ANTHROPIC/CLAUDE 前缀的 API 配置覆盖层。
///
/// 优先级：ANTHROPIC_* > CLAUDE_*
pub fn env_to_anthropic_prefix_overlay(
    env: &std::collections::BTreeMap<String, String>,
) -> ApiConfig {
    let api_key = env
        .get("ANTHROPIC_API_KEY")
        .cloned()
        .or_else(|| env.get("ANTHROPIC_AUTH_TOKEN").cloned())
        .or_else(|| env.get("CLAUDE_API_KEY").cloned());

    let base_url = env
        .get("ANTHROPIC_BASE_URL")
        .cloned()
        .or_else(|| env.get("CLAUDE_BASE_URL").cloned());

    let model = env
        .get("ANTHROPIC_MODEL")
        .cloned()
        .or_else(|| env.get("CLAUDE_MODEL").cloned());

    let provider = env
        .get("ANTHROPIC_PROVIDER")
        .cloned()
        .or_else(|| env.get("CLAUDE_PROVIDER").cloned());

    let proxy_url = env.get("HTTPS_PROXY").cloned();

    ApiConfig {
        format: String::new(),
        provider,
        base_url,
        api_key,
        model,
        max_tokens: None,
        context_window: None,
        temperature: env
            .get("ANTHROPIC_TEMPERATURE")
            .and_then(|v| v.parse().ok()),
        top_p: None,
        timeout_ms: env.get("ANTHROPIC_TIMEOUT").and_then(|v| v.parse().ok()),
        retry_count: None,
        retry_interval_ms: None,
        proxy_url,
        input_price_per_million: None,
        output_price_per_million: None,
    }
}

impl Default for ApiConfig {
    /// 构造默认 API 配置。
    fn default() -> Self {
        Self {
            format: "auto".to_string(),
            provider: None,
            base_url: None,
            api_key: None,
            model: Some("claude-sonnet-4-20250514".to_string()),
            max_tokens: Some(DEFAULT_MAX_TOKENS),
            context_window: None,
            temperature: Some(1.0),
            top_p: Some(1.0),
            timeout_ms: Some(300000),
            retry_count: Some(10),
            retry_interval_ms: Some(5000),
            proxy_url: None,
            input_price_per_million: None,
            output_price_per_million: None,
        }
    }
}

/// Initiative preference; permission and authorization remain independent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProactivityLevel {
    Low,
    Medium,
    High,
}

impl ProactivityLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

/// 项目配置。
///
/// 该结构对应旧 `.poemrc` 根对象。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectConfig {
    /// TS settings 顶层 `$schema` JSON Schema 引用。
    ///
    /// SettingsSchema 只允许 `POEM_CODE_SETTINGS_SCHEMA_URL` 这个 literal；配置层
    /// 保留该数据面，供编辑器 schema hint 写回和 discovery 使用。
    #[serde(default, rename = "$schema")]
    pub schema_url: Option<String>,
    /// 语言代码。
    pub language: String,
    /// API 配置。
    pub api: ApiConfig,
    /// 记忆配置。
    #[serde(default)]
    pub memory: MemoryConfig,
    /// 权限规则配置。
    #[serde(default)]
    pub permissions: PermissionsConfig,
    /// 非交互会话 I/O 配置。
    ///
    /// 对齐 TS root commander 的 `--output-format`、`--input-format` 和 `--json-schema`
    /// flags；配置层只承载解析后的值，真实 print/SDK 流式执行由 CLI/runtime 接入。
    #[serde(default)]
    pub session: SessionConfig,
    /// MCP server 配置。
    ///
    /// 兼容旧 TS `.mcp.json` / settings 中的 `mcpServers` 形状。配置层只保存原始
    /// server 定义，真实连接由 CLI/runtime 转换到 `poem-mcp` 后执行。
    #[serde(default, rename = "mcpServers")]
    pub mcp_servers: BTreeMap<String, McpServerConfig>,
    /// 旧 settings `enableAllProjectMcpServers` 是否自动批准项目 `.mcp.json` 中的 MCP server。
    #[serde(default, rename = "enableAllProjectMcpServers")]
    pub enable_all_project_mcp_servers: Option<bool>,
    /// 旧 settings `disabledMcpjsonServers` 已拒绝的 `.mcp.json` server 名称。
    #[serde(default, rename = "disabledMcpjsonServers")]
    pub disabled_mcpjson_servers: Vec<String>,
    /// 旧 settings `allowedMcpServers` 企业 MCP server allowlist。
    ///
    /// TS 条目必须且只能包含 `serverName`、`serverCommand` 或 `serverUrl` 之一；
    /// 配置层只结构化保留 policy 数据面，真实 connection gate 仍由 MCP runtime 接入。
    #[serde(default, rename = "allowedMcpServers")]
    pub allowed_mcp_servers: Vec<McpServerPolicyEntry>,
    /// 旧 settings `deniedMcpServers` 企业 MCP server denylist。
    ///
    /// denylist 在 TS 中优先于 allowlist，且即使 `allowManagedMcpServersOnly` 开启也
    /// 仍从所有 source 合并；配置层按数组追加去重保留该数据面。
    #[serde(default, rename = "deniedMcpServers")]
    pub denied_mcp_servers: Vec<McpServerPolicyEntry>,
    /// 旧 settings `env` 环境变量覆盖。
    ///
    /// 配置层只承载数据，真实进程环境注入由 CLI/runtime 决定。
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// 旧 settings `enabledPlugins` 启用插件列表。
    #[serde(default, rename = "enabledPlugins")]
    pub enabled_plugins: Vec<String>,
    /// TS 当前 `enabledPlugins` 的 marketplace-first record 原始数据面。
    ///
    /// 值为 `true` 表示启用，`false`/`undefined` 表示显式禁用或删除，
    /// `string[]` 保留版本约束/扩展格式；`enabled_plugins` 继续作为 runtime
    /// 使用的启用 plugin ID 派生列表。
    #[serde(default, skip_serializing, skip_deserializing)]
    pub enabled_plugins_raw: BTreeMap<String, serde_json::Value>,
    /// 旧 settings `sshConfigs` SSH remote connection 配置。
    ///
    /// TS schema 要求 `id` / `name` / `sshHost`，并说明 `id` 用于跨 settings
    /// source 匹配；配置层只结构化保留数据面，真实 `poem ssh` runtime 仍由后续迁移接入。
    #[serde(default, rename = "sshConfigs")]
    pub ssh_configs: Vec<SshConfigEntry>,
    /// 旧 settings `extraKnownMarketplaces` repository-level marketplace 预注册数据面。
    ///
    /// 对 settings source，TS 要求字典 key 与 `source.name` 一致；配置层按该规则过滤
    /// 无效 entry，但不执行 marketplace cache/install。
    #[serde(default, rename = "extraKnownMarketplaces")]
    pub extra_known_marketplaces: BTreeMap<String, ExtraKnownMarketplaceEntry>,
    /// 旧 settings `strictKnownMarketplaces` enterprise allowlist policy。
    #[serde(default, rename = "strictKnownMarketplaces")]
    pub strict_known_marketplaces: Vec<ConfigMarketplaceSource>,
    /// 旧 settings `blockedMarketplaces` enterprise blocklist policy。
    #[serde(default, rename = "blockedMarketplaces")]
    pub blocked_marketplaces: Vec<ConfigMarketplaceSource>,
    /// 旧 settings `pluginConfigs` 插件配置。
    ///
    /// 承载非敏感 `options` 以及插件 MCP server 用户配置；敏感值按 TS 语义
    /// 不应进入普通 settings。
    #[serde(default, rename = "pluginConfigs")]
    pub plugin_configs: BTreeMap<String, PluginConfig>,
    /// 旧 settings `agents` JSON agent 定义。
    ///
    /// TS 会把该对象作为 flag/policy/user/project settings 的自定义 agent 来源；
    /// 配置层保留原始 JSON value，由 agent runtime 按 source 解析。
    #[serde(default)]
    pub agents: BTreeMap<String, serde_json::Value>,
    /// 旧 settings `alwaysThinkingEnabled` 思考开关。
    #[serde(default, rename = "alwaysThinkingEnabled")]
    pub always_thinking_enabled: Option<bool>,
    /// 旧 settings `outputStyle`：assistant response output style。
    ///
    /// 配置层只结构化保留显式值；Rust `/output-style` 仍保持当前 deprecation/边界语义。
    #[serde(default, rename = "outputStyle")]
    pub output_style: Option<String>,
    #[serde(default)]
    pub proactivity: Option<ProactivityLevel>,
    /// 旧 settings `advisorModel`：server-side advisor tool 使用的 advisor model。
    ///
    /// 配置层只结构化保留显式值；`/advisor` 的 alias/validate/runtime/AppState
    /// 仍由命令与后续迁移处理。
    #[serde(default, rename = "advisorModel")]
    pub advisor_model: Option<String>,
    /// 旧 settings `fastMode`：fast mode 持久化开关。
    ///
    /// 配置层只结构化保留显式值；FastMode runtime/AppState/model switch 仍由后续迁移接入。
    #[serde(default, rename = "fastMode")]
    pub fast_mode: Option<bool>,
    /// 旧 settings `fastModePerSessionOptIn`：fast mode 不跨 session 持久化的 opt-in。
    #[serde(default, rename = "fastModePerSessionOptIn")]
    pub fast_mode_per_session_opt_in: Option<bool>,
    /// 旧 settings `agent`：主线程使用的 built-in/custom agent 名称。
    #[serde(default)]
    pub agent: Option<String>,
    /// 旧 settings `minimumVersion`：切换 stable channel 时阻止降级的最低版本。
    #[serde(default, rename = "minimumVersion")]
    pub minimum_version: Option<String>,
    /// 旧 settings `pluginTrustMessage`：安装插件 trust warning 附加文案。
    ///
    /// TS 只从 managed/policy settings 读取；配置层保留数据面，不声称 policy UI/installer
    /// warning 已完整迁移。
    #[serde(default, rename = "pluginTrustMessage")]
    pub plugin_trust_message: Option<String>,
    /// 旧 settings `apiKeyHelper`：输出认证值的 helper 脚本路径/命令。
    ///
    /// 配置层只结构化保留显式字符串；真实 helper 执行与认证刷新仍由 auth/runtime 接入。
    #[serde(default, rename = "apiKeyHelper")]
    pub api_key_helper: Option<String>,
    /// 旧 settings `awsCredentialExport`：输出 AWS credentials export 的 helper 脚本路径/命令。
    #[serde(default, rename = "awsCredentialExport")]
    pub aws_credential_export: Option<String>,
    /// 旧 settings `awsAuthRefresh`：刷新 AWS authentication 的 helper 命令。
    #[serde(default, rename = "awsAuthRefresh")]
    pub aws_auth_refresh: Option<String>,
    /// 旧 settings `gcpAuthRefresh`：刷新 GCP authentication 的 helper 命令。
    #[serde(default, rename = "gcpAuthRefresh")]
    pub gcp_auth_refresh: Option<String>,
    /// 旧 settings `xaaIdp`：XAA (SEP-990) IdP non-secret connection 配置。
    ///
    /// TS 中该字段受 `POEM_CODE_ENABLE_XAA` gate 影响；配置层只保存非 secret 数据面，
    /// 不执行 browser login、keychain secret 保存或 token refresh。
    #[serde(default, rename = "xaaIdp")]
    pub xaa_idp: Option<XaaIdpConfig>,
    /// 旧 settings `sandbox`：SandboxSettingsSchema 数据面。
    ///
    /// TS schema 对 sandbox 使用 `.passthrough()`；配置层保留完整 JSON 对象，只校验
    /// 已公开稳定字段类型。真实 SandboxManager/runtime/UI 仍由沙箱层处理。
    #[serde(default)]
    pub sandbox: Option<serde_json::Value>,
    /// 旧 settings `hooks`：按 hook event 分组的 matcher/hook 配置。
    ///
    /// 对齐 TS `HooksSchema` 保存完整 JSON 数据面并校验 event、matcher 和 hook
    /// 判别联合形状；真实 hook 注册、执行、managed-only gate 和 UI snapshot 仍由
    /// hooks runtime/TUI 模块处理。
    #[serde(default)]
    pub hooks: Option<serde_json::Value>,
    /// 旧 settings `remote.defaultEnvironmentId`：远程 session 默认环境 ID。
    ///
    /// TS 将其放在嵌套 `remote` 对象下；配置层只结构化读取/写回该叶子字段，
    /// `remote` 下其它未知字段仍通过 legacy passthrough 保留给远程 runtime。
    #[serde(default, skip_serializing, skip_deserializing)]
    pub remote_default_environment_id: Option<String>,
    /// 旧 settings `worktree.symlinkDirectories`：创建 worktree 后从主仓库符号链接的目录。
    #[serde(default, skip_serializing, skip_deserializing)]
    pub worktree_symlink_directories: Vec<String>,
    /// 旧 settings `worktree.sparsePaths`：创建 worktree 时使用的 sparse-checkout 路径。
    #[serde(default, skip_serializing, skip_deserializing)]
    pub worktree_sparse_paths: Vec<String>,
    /// 旧全局配置 `verbose` 详细输出开关。
    ///
    /// 该字段只结构化保留 TS ConfigTool/global setting 的显式覆盖值；
    /// AppState 即时同步仍由后续 UI/runtime 迁移接入。
    #[serde(default)]
    pub verbose: Option<bool>,
    /// 旧全局配置 `preferredNotifChannel` 首选通知通道。
    ///
    /// 该字段只结构化保留 TS ConfigTool/global setting 的显式覆盖值；
    /// 真实终端/系统通知 runtime 仍由后续迁移接入。
    #[serde(default, rename = "preferredNotifChannel")]
    pub preferred_notif_channel: Option<String>,
    /// 旧全局配置 `editorMode` 键盘绑定模式。
    ///
    /// 该字段只结构化保留 TS ConfigTool/global setting 的显式覆盖值；
    /// TUI 输入模式热更新仍由后续 UI/runtime 迁移接入。
    #[serde(default, rename = "editorMode")]
    pub editor_mode: Option<String>,
    /// 旧全局配置 `teammateMode` 队友生成模式。
    ///
    /// 该字段只结构化保留 TS ConfigTool/global setting 的显式覆盖值；
    /// 多 agent backend runtime/snapshot 热更新仍由后续迁移接入。
    #[serde(default, rename = "teammateMode")]
    pub teammate_mode: Option<String>,
    /// 旧全局配置 `theme` UI 主题设置。
    ///
    /// 该字段只结构化保留 TS ConfigTool/global setting 的显式覆盖值；
    /// ThemeProvider/useTheme runtime preview 仍由后续 UI 迁移接入。
    #[serde(default)]
    pub theme: Option<String>,
    /// 旧 settings `fileSuggestion` 自定义文件建议命令配置。
    ///
    /// 配置层只结构化保留 `{ type: "command", command }` 数据面；真实 @ mention
    /// file suggestion command execution、workspace trust 与 UI runtime 仍由后续迁移接入。
    #[serde(default, rename = "fileSuggestion")]
    pub file_suggestion: Option<FileSuggestionConfig>,
    /// 旧 settings `voiceEnabled` 语音听写开关。
    ///
    /// 该字段只结构化保留 TS ConfigTool/settings setting 的显式覆盖值；
    /// 真实 VoiceProvider/STT/TTS/OAuth/mic runtime 仍由后续迁移接入。
    #[serde(default, rename = "voiceEnabled")]
    pub voice_enabled: Option<bool>,
    /// 旧全局配置 `remoteControlAtStartup` 启动时启用 Remote Control。
    ///
    /// `None` 对齐 TS 的 `default`/undefined 语义，真实默认值由 bridge feature gate 和
    /// 运行时判断决定；配置层只保留显式 true/false。
    #[serde(default, rename = "remoteControlAtStartup")]
    pub remote_control_at_startup: Option<bool>,
    /// 旧 settings `classifierPermissionsEnabled` Bash(prompt:...) AI 分类权限开关。
    ///
    /// TS 仅在 `USER_TYPE=ant` 时暴露该字段；配置层保守结构化显式值，真实
    /// classifier/runtime gate 仍由权限运行层决定。
    #[serde(default, rename = "classifierPermissionsEnabled")]
    pub classifier_permissions_enabled: Option<bool>,
    /// 旧 settings `minSleepDurationMs` Sleep tool 最小 sleep 时长。
    ///
    /// TS 仅在 PROACTIVE/KAIROS feature 下进入 SettingsSchema；配置层结构化保留
    /// 非负整数，真实 proactive/sleep runtime gate 由工具运行层处理。
    #[serde(default, rename = "minSleepDurationMs")]
    pub min_sleep_duration_ms: Option<u64>,
    /// 旧 settings `maxSleepDurationMs` Sleep tool 最大 sleep 时长。
    ///
    /// TS 允许 -1 表示 indefinite sleep；其它负数非法。配置层保留显式整数值。
    #[serde(default, rename = "maxSleepDurationMs")]
    pub max_sleep_duration_ms: Option<i64>,
    /// 旧 settings `promptSuggestionEnabled` 提示建议开关。
    ///
    /// TS 语义为缺失或 true 时启用，false 时禁用；配置层只结构化保留显式值。
    #[serde(default, rename = "promptSuggestionEnabled")]
    pub prompt_suggestion_enabled: Option<bool>,
    /// 旧 settings `showClearContextOnPlanAccept` plan 接受时是否显示清理上下文选项。
    #[serde(default, rename = "showClearContextOnPlanAccept")]
    pub show_clear_context_on_plan_accept: Option<bool>,
    /// 旧 settings `channelsEnabled` Teams/Enterprise channel notifications opt-in。
    #[serde(default, rename = "channelsEnabled")]
    pub channels_enabled: Option<bool>,
    /// 旧 settings `prefersReducedMotion` 无障碍减少动画开关。
    /// TUI 使用该值跳过启动动画并冻结 spinner/光标等纯视觉动画。
    #[serde(default, rename = "prefersReducedMotion")]
    pub prefers_reduced_motion: Option<bool>,
    /// 旧 settings `showThinkingSummaries` transcript thinking summaries 展示开关。
    #[serde(default, rename = "showThinkingSummaries")]
    pub show_thinking_summaries: Option<bool>,
    /// 旧 settings `statusLine` 自定义命令配置。
    ///
    /// 配置层只结构化保留 `{ type: "command", command, padding? }` 数据面；
    /// 真实命令执行、workspace trust、TUI 渲染仍由后续迁移接入。
    #[serde(default, rename = "statusLine")]
    pub status_line: Option<StatusLineConfig>,
    /// 旧 settings `disableAllHooks`：禁用 hooks 和 statusLine 执行。
    ///
    /// 配置层只结构化保留显式值；hooks runtime/UI 已在对应模块按 settings source 解释。
    #[serde(default, rename = "disableAllHooks")]
    pub disable_all_hooks: Option<bool>,
    /// 旧 settings `defaultShell`：input-box `!` 使用的 shell。
    ///
    /// TS 允许 `bash` 或 `powershell`，默认仍由运行时决定。
    #[serde(default, rename = "defaultShell")]
    pub default_shell: Option<String>,
    /// 旧 settings `allowManagedHooksOnly`：只运行 managed settings 中的 hooks。
    #[serde(default, rename = "allowManagedHooksOnly")]
    pub allow_managed_hooks_only: Option<bool>,
    /// 旧 settings `allowedHttpHookUrls`：HTTP hook URL pattern allowlist。
    #[serde(default, rename = "allowedHttpHookUrls")]
    pub allowed_http_hook_urls: Vec<String>,
    /// 旧 settings `httpHookAllowedEnvVars`：HTTP hook header 插值可用 env var allowlist。
    #[serde(default, rename = "httpHookAllowedEnvVars")]
    pub http_hook_allowed_env_vars: Vec<String>,
    /// 旧 settings `respectGitignore`：文件选择器是否遵守 `.gitignore`。
    #[serde(default, rename = "respectGitignore")]
    pub respect_gitignore: Option<bool>,
    /// 旧 settings `attribution`：commit/PR attribution 文案自定义。
    ///
    /// 配置层只结构化保留显式字段；真实 commit/PR prompt 和 git/gh runtime 仍由后续迁移接入。
    #[serde(default)]
    pub attribution: Option<AttributionConfig>,
    /// 旧 settings `includeCoAuthoredBy`：deprecated attribution 兼容开关。
    #[serde(default, rename = "includeCoAuthoredBy")]
    pub include_co_authored_by: Option<bool>,
    /// 旧 settings `includeGitInstructions`：是否注入内置 commit/PR 工作流说明。
    #[serde(default, rename = "includeGitInstructions")]
    pub include_git_instructions: Option<bool>,
    /// 旧 settings `availableModels`：企业 model allowlist。
    #[serde(default, rename = "availableModels")]
    pub available_models: Option<Vec<String>>,
    /// 旧 settings `modelOverrides`：PoemAI model ID 到 provider-specific model ID 的映射。
    ///
    /// CLI/TUI/GUI 共享查询与模型子查询会在 provider 映射前应用该覆盖。
    #[serde(default, rename = "modelOverrides")]
    pub model_overrides: BTreeMap<String, String>,
    /// 旧 settings `forceLoginMethod`：强制 OAuth 登录方式。
    #[serde(default, rename = "forceLoginMethod")]
    pub force_login_method: Option<String>,
    /// 旧 settings `spinnerTipsEnabled`：spinner tips 开关。
    #[serde(default, rename = "spinnerTipsEnabled")]
    pub spinner_tips_enabled: Option<bool>,
    /// 旧 settings `spinnerVerbs`：spinner loading verbs 自定义配置。
    ///
    /// TS 支持 `mode: "append" | "replace"` 与 `verbs: string[]`；配置层只结构化
    /// 保留该数据面，真实 TUI spinner 文案 runtime 仍由后续迁移接入。
    #[serde(default, rename = "spinnerVerbs")]
    pub spinner_verbs: Option<SpinnerVerbsConfig>,
    /// 旧 settings `spinnerTipsOverride`：spinner tips 自定义配置。
    ///
    /// TS 支持可选 `excludeDefault` 与 `tips: string[]`；配置层只结构化保留该数据面。
    #[serde(default, rename = "spinnerTipsOverride")]
    pub spinner_tips_override: Option<SpinnerTipsOverrideConfig>,
    /// 旧 settings `syntaxHighlightingDisabled`：diff 语法高亮禁用开关。
    #[serde(default, rename = "syntaxHighlightingDisabled")]
    pub syntax_highlighting_disabled: Option<bool>,
    /// 旧 settings `terminalTitleFromRename`：`/rename` 是否更新终端标题。
    #[serde(default, rename = "terminalTitleFromRename")]
    pub terminal_title_from_rename: Option<bool>,
    /// 旧 settings `effortLevel`：支持模型的持久化 reasoning effort。
    ///
    /// TS 对 ant 用户额外允许 `max`；配置层保留合法数据面，具体可用性仍由
    /// `/effort`、ModelPicker 和模型能力 runtime 判断。
    #[serde(default, rename = "effortLevel")]
    pub effort_level: Option<String>,
    /// 旧 settings `forceLoginOrgUUID`：OAuth 登录时强制组织 UUID。
    #[serde(default, rename = "forceLoginOrgUUID")]
    pub force_login_org_uuid: Option<String>,
    /// 旧 settings `otelHeadersHelper`：输出 OpenTelemetry headers 的 helper 脚本路径。
    #[serde(default, rename = "otelHeadersHelper")]
    pub otel_headers_helper: Option<String>,
    /// 旧 settings `feedbackSurveyRate`：会话质量反馈出现概率，范围 0..=1。
    #[serde(default, rename = "feedbackSurveyRate")]
    pub feedback_survey_rate: Option<f64>,
    /// 旧 settings `companyAnnouncements`：启动时展示的企业公告列表。
    #[serde(default, rename = "companyAnnouncements")]
    pub company_announcements: Vec<String>,
    /// 旧 settings `autoUpdatesChannel`：自动更新 release channel。
    #[serde(default, rename = "autoUpdatesChannel")]
    pub auto_updates_channel: Option<String>,
    /// 旧 settings `disableDeepLinkRegistration`：禁用 OS protocol handler 注册。
    #[serde(default, rename = "disableDeepLinkRegistration")]
    pub disable_deep_link_registration: Option<String>,
    /// 旧 settings `poemaiMdExcludes`：排除加载的 POEMAI.md glob/绝对路径。
    #[serde(default, rename = "poemaiMdExcludes")]
    pub poemai_md_excludes: Vec<String>,
    /// 旧 KAIROS settings `assistant` assistant mode 开关。
    ///
    /// 配置层只结构化保留显式值；custom prompt、brief view、scheduled check-in
    /// skills 等 assistant runtime 仍由后续迁移接入。
    #[serde(default)]
    pub assistant: Option<bool>,
    /// 旧 KAIROS settings `assistantName` assistant 展示名。
    #[serde(default, rename = "assistantName")]
    pub assistant_name: Option<String>,
    /// 旧 Teams/Enterprise settings `allowedChannelPlugins` channel plugin allowlist。
    ///
    /// TS 语义为设置时替换默认 PoemAI allowlist；真实 channel runtime 与 managed
    /// policy enforcement 仍由后续迁移接入。
    #[serde(default, rename = "allowedChannelPlugins")]
    pub allowed_channel_plugins: Option<Vec<ChannelPluginAllowlistEntry>>,
    /// 旧 KAIROS/KAIROS_BRIEF settings `defaultView`。
    #[serde(default, rename = "defaultView")]
    pub default_view: Option<String>,
    /// 旧全局配置 `taskCompleteNotifEnabled` 任务完成移动推送开关。
    #[serde(default, rename = "taskCompleteNotifEnabled")]
    pub task_complete_notif_enabled: Option<bool>,
    /// 旧全局配置 `inputNeededNotifEnabled` 等待输入/权限移动推送开关。
    #[serde(default, rename = "inputNeededNotifEnabled")]
    pub input_needed_notif_enabled: Option<bool>,
    /// 旧全局配置 `agentPushNotifEnabled` agent 主动移动推送开关。
    #[serde(default, rename = "agentPushNotifEnabled")]
    pub agent_push_notif_enabled: Option<bool>,
    /// 旧全局配置 `autoCompactEnabled` 自动压缩开关。
    /// 当前值由 CLI/GUI 共享查询运行时注入 core compaction 与提示词提醒链。
    #[serde(default, rename = "autoCompactEnabled")]
    pub auto_compact_enabled: Option<bool>,
    /// 旧全局配置 `fileCheckpointingEnabled` 文件 checkpoint 开关。
    /// 当前值控制 TUI `/rewind` 是否从完整工具结果恢复 Write/Edit/MultiEdit 文件状态。
    #[serde(default, rename = "fileCheckpointingEnabled")]
    pub file_checkpointing_enabled: Option<bool>,
    /// 旧全局配置 `terminalProgressBarEnabled` 终端进度条开关。
    /// 当前值控制 TUI 查询生命周期的 OSC 9;4 progress indicator。
    #[serde(default, rename = "terminalProgressBarEnabled")]
    pub terminal_progress_bar_enabled: Option<bool>,
    /// 全局配置 `todoFeatureEnabled` todo/task tracking 运行时开关。
    #[serde(default, rename = "todoFeatureEnabled")]
    pub todo_feature_enabled: Option<bool>,
    /// 旧全局配置 `showTurnDuration` 回合耗时提示开关。
    /// 当前值控制查询成功后是否在 TUI 状态栏显示该回合耗时。
    #[serde(default, rename = "showTurnDuration")]
    pub show_turn_duration: Option<bool>,
    /// 旧 settings `cleanupPeriodDays` transcript 保留天数。
    ///
    /// TS 中 0 表示完全禁用 session transcript 持久化；其它清理策略由启动期 cleanup
    /// runtime 处理。配置层只结构化保留该值，供 query/session runtime 判断是否写盘。
    #[serde(default, rename = "cleanupPeriodDays")]
    pub cleanup_period_days: Option<u64>,
    /// 是否跳过 WebFetch domain blocklist 预检。
    ///
    /// 对齐旧 TS settings `skipWebFetchPreflight`。`None` 表示未设置，运行时使用
    /// 旧版默认 false；`Some(true)` 会让 WebFetch 跳过 domain_info 预检。
    #[serde(default, rename = "skipWebFetchPreflight")]
    pub skip_web_fetch_preflight: Option<bool>,
    /// 是否只使用托管 settings 中的权限规则。
    ///
    /// 对齐 TS 顶层 settings `allowManagedPermissionRulesOnly`。该字段在 TS 中
    /// 只由 `policySettings` 触发实际语义；配置层保留来源合并后的值，运行层可
    /// 结合 managed settings 来源决定是否清空 user/project/local/cli/session 规则。
    #[serde(default, rename = "allowManagedPermissionRulesOnly")]
    pub allow_managed_permission_rules_only: Option<bool>,
    /// 是否只从托管 settings 读取 MCP allowlist policy。
    ///
    /// 对齐 TS 顶层 settings `allowManagedMcpServersOnly`。该字段只在
    /// `policySettings` 中触发实际语义；配置层保留来源合并后的显式值。
    #[serde(default, rename = "allowManagedMcpServersOnly")]
    pub allow_managed_mcp_servers_only: Option<bool>,
    /// 是否把自定义 surface 锁定为仅 plugin/policy/built-in 来源。
    ///
    /// 对齐 TS managed settings `strictPluginOnlyCustomization`，可为 bool 或
    /// surface 数组。运行时按 policySettings 来源解释该字段。
    #[serde(default, rename = "strictPluginOnlyCustomization")]
    pub strict_plugin_only_customization: Option<StrictPluginOnlyCustomization>,
    /// 旧 settings `hasCompletedOnboarding` 引导完成标记。
    #[serde(default, rename = "hasCompletedOnboarding")]
    pub has_completed_onboarding: bool,
    /// 是否已经确认过成本阈值提示。
    ///
    /// 该字段兼容旧 TS 全局配置 `hasAcknowledgedCostThreshold`。
    #[serde(default, rename = "hasAcknowledgedCostThreshold")]
    pub has_acknowledged_cost_threshold: bool,
    /// 是否永久关闭空闲返回提示。
    ///
    /// 该字段兼容旧 TS 全局配置 `idleReturnDismissed`。
    #[serde(default, rename = "idleReturnDismissed")]
    pub idle_return_dismissed: bool,
    /// 差异展示工具。
    ///
    /// 该字段兼容旧 TS 全局配置 `diffTool`，合法值为 `auto` 或 `terminal`。
    #[serde(default = "default_diff_tool", rename = "diffTool")]
    pub diff_tool: String,
    /// 自定义 plan 文件目录。
    ///
    /// 对齐旧 TS settings `plansDirectory`。相对路径由运行时按 workspace root
    /// 解析，并必须保持在项目根目录内；未设置时使用配置 home 下的 `plans`。
    #[serde(default, rename = "plansDirectory")]
    pub plans_directory: Option<String>,
    /// 是否自动连接 IDE。
    ///
    /// 该字段兼容旧 TS 全局配置 `autoConnectIde`；`None` 表示用户尚未明确选择。
    #[serde(default, rename = "autoConnectIde")]
    pub auto_connect_ide: Option<bool>,
    /// 是否自动安装 IDE 扩展。
    ///
    /// 该字段兼容旧 TS 全局配置 `autoInstallIdeExtension`；`None` 表示使用旧版默认 true。
    #[serde(default, rename = "autoInstallIdeExtension")]
    pub auto_install_ide_extension: Option<bool>,
    /// 是否已经展示过 IDE auto-connect 确认框。
    ///
    /// 该字段兼容旧 TS 全局配置 `hasIdeAutoConnectDialogBeenShown`。
    #[serde(default, rename = "hasIdeAutoConnectDialogBeenShown")]
    pub has_ide_auto_connect_dialog_been_shown: bool,
    /// IDE onboarding 是否已按终端展示。
    ///
    /// 该字段兼容旧 TS 全局配置 `hasIdeOnboardingBeenShown`。
    #[serde(default, rename = "hasIdeOnboardingBeenShown")]
    pub has_ide_onboarding_been_shown: BTreeMap<String, bool>,
    /// 是否禁用 auto 模式。
    ///
    /// 对齐 TS 顶层 settings `disableAutoMode`。TS 运行时同时检查顶层
    /// `disableAutoMode` 和 `permissions.disableAutoMode`，任一处为 `disable`
    /// 都会阻止进入 auto/yolo。
    #[serde(default, rename = "disableAutoMode")]
    pub disable_auto_mode: Option<String>,
    /// 是否跳过 dangerous/bypass permissions 提示。
    ///
    /// TS 只信任 user/local/flag/policy source，projectSettings 不参与运行时判断。
    #[serde(default, rename = "skipDangerousModePermissionPrompt")]
    pub skip_dangerous_mode_permission_prompt: Option<bool>,
    /// 是否跳过 auto mode opt-in 提示。
    ///
    /// TS 只信任 user/local/flag/policy source，projectSettings 不参与运行时判断。
    #[serde(default, rename = "skipAutoPermissionPrompt")]
    pub skip_auto_permission_prompt: Option<bool>,
    /// plan 模式是否启用 auto mode 语义。
    ///
    /// TS 默认 true，任一 trusted source 显式设置 false 时关闭。
    #[serde(default, rename = "useAutoModeDuringPlan")]
    pub use_auto_mode_during_plan: Option<bool>,
    /// auto mode 分类器提示配置。
    ///
    /// TS 只从 trusted source 聚合，排除 projectSettings。
    #[serde(default, rename = "autoMode")]
    pub auto_mode: Option<AutoModePromptConfig>,
    /// 权限模式。
    #[serde(default = "default_permission_mode")]
    pub permission_mode: String,
    /// UI 模式。
    #[serde(default = "default_ui_mode")]
    pub ui_mode: String,
    /// 旧 TS settings 中 Rust 尚未建模的字段。
    ///
    /// TS `SettingsSchema` 是 `.passthrough()`，无论字段当前是否被 feature gate
    /// 验证，都会保留在 settings 对象中。Rust 迁移层也必须保留这些字段，避免
    /// hooks/statusLine/model policy/plugin policy 等配置在读写或多层合并时丢失。
    #[serde(default, flatten)]
    pub legacy_extra: BTreeMap<String, serde_json::Value>,
}

/// 旧 settings `pluginConfigs.<plugin>` 配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PluginConfig {
    /// MCP server 用户配置值。
    #[serde(default, rename = "mcpServers")]
    pub mcp_servers: BTreeMap<String, BTreeMap<String, serde_json::Value>>,
    /// 非敏感用户配置值。
    #[serde(default)]
    pub options: BTreeMap<String, serde_json::Value>,
}

/// TS `allowedChannelPlugins` 的 plugin-only allowlist entry。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelPluginAllowlistEntry {
    pub marketplace: String,
    pub plugin: String,
}

/// TS `sshConfigs` SSH connection 配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshConfigEntry {
    pub id: String,
    pub name: String,
    pub ssh_host: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssh_port: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssh_identity_file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_directory: Option<String>,
}

/// TS `MarketplaceSourceSchema` 的 settings 数据面。
///
/// 配置层只保留/校验 source 形状，不执行 marketplace 下载、安装或 plugin runtime 刷新。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source")]
pub enum ConfigMarketplaceSource {
    #[serde(rename = "url")]
    Url {
        url: String,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        headers: BTreeMap<String, String>,
    },
    #[serde(rename = "github")]
    GitHub {
        repo: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[serde(rename = "ref")]
        reference: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty", rename = "sparsePaths")]
        sparse_paths: Vec<String>,
    },
    #[serde(rename = "git")]
    Git {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[serde(rename = "ref")]
        reference: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty", rename = "sparsePaths")]
        sparse_paths: Vec<String>,
    },
    #[serde(rename = "npm")]
    Npm { package: String },
    #[serde(rename = "file")]
    File { path: String },
    #[serde(rename = "directory")]
    Directory { path: String },
    #[serde(rename = "hostPattern")]
    HostPattern {
        #[serde(rename = "hostPattern")]
        host_pattern: String,
    },
    #[serde(rename = "pathPattern")]
    PathPattern {
        #[serde(rename = "pathPattern")]
        path_pattern: String,
    },
    #[serde(rename = "settings")]
    Settings {
        name: String,
        #[serde(default)]
        plugins: Vec<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        owner: Option<serde_json::Value>,
    },
}

/// TS `extraKnownMarketplaces.<name>` entry。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtraKnownMarketplaceEntry {
    pub source: ConfigMarketplaceSource,
}

/// TS `spinnerVerbs` 自定义配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpinnerVerbsConfig {
    /// 合并模式：`append` 或 `replace`。
    pub mode: String,
    /// 自定义 spinner verbs。
    #[serde(default)]
    pub verbs: Vec<String>,
}

/// TS `spinnerTipsOverride` 自定义配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SpinnerTipsOverrideConfig {
    /// 是否在存在自定义 tips 时排除默认 tips。
    #[serde(default, rename = "excludeDefault")]
    pub exclude_default: Option<bool>,
    /// 自定义 spinner tips。
    #[serde(default)]
    pub tips: Vec<String>,
}

/// TS `fileSuggestion` 自定义命令配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSuggestionConfig {
    /// 固定为 `command`。
    #[serde(rename = "type")]
    pub kind: String,
    /// 要执行的 file suggestion shell command。
    pub command: String,
}

/// TS `attribution` 自定义 commit/PR attribution 文案。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AttributionConfig {
    /// Git commit attribution trailers/text；空字符串表示隐藏 attribution。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Pull request description attribution text；空字符串表示隐藏 attribution。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<String>,
}

/// TS `xaaIdp` XAA IdP connection 配置。
///
/// 仅保存非 secret IdP 设置；client secret、id_token、browser login 和 secure storage
/// 仍由 MCP/XAA runtime 处理。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XaaIdpConfig {
    /// OIDC discovery issuer URL。
    pub issuer: String,
    /// IdP client id。
    pub client_id: String,
    /// 固定 loopback callback port；可选正整数。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback_port: Option<u16>,
}

/// TS `statusLine` 自定义命令配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusLineConfig {
    /// 固定为 `command`。
    #[serde(rename = "type")]
    pub kind: String,
    /// 要执行的 status line shell command。
    pub command: String,
    /// 左右 padding。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding: Option<i64>,
}

/// MCP server enterprise allow/deny policy 条目。
///
/// 对齐 TS `AllowedMcpServerEntrySchema` / `DeniedMcpServerEntrySchema`：每个条目
/// 只能按 serverName、serverCommand 或 serverUrl 中的一种方式匹配。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerPolicyEntry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_command: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_url: Option<String>,
}

/// 可由 managed policy 锁定为 plugin-only 的自定义 surface。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CustomizationSurface {
    Skills,
    Agents,
    Hooks,
    Mcp,
}

/// TS `strictPluginOnlyCustomization` 的 bool/array 两种形状。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StrictPluginOnlyCustomization {
    All(bool),
    Surfaces(Vec<CustomizationSurface>),
}

impl StrictPluginOnlyCustomization {
    /// 指定 surface 是否被锁定为仅 plugin/policy/built-in 来源。
    pub fn locks_surface(&self, surface: CustomizationSurface) -> bool {
        match self {
            Self::All(locked) => *locked,
            Self::Surfaces(surfaces) => surfaces.contains(&surface),
        }
    }
}

/// 权限规则配置。
///
/// 对齐旧 TS settings 中的 `permissions.allow` / `permissions.deny` / `permissions.ask` 字段；
/// 其中 WebFetch 沙箱域名规则使用 `WebFetch(domain:example.com)` 形式。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PermissionsConfig {
    /// 始终允许规则。
    #[serde(default)]
    pub allow: Vec<String>,
    /// 始终拒绝规则。
    #[serde(default)]
    pub deny: Vec<String>,
    /// 始终询问规则。
    #[serde(default)]
    pub ask: Vec<String>,
    /// 权限请求等待用户响应的最长时间（秒）。None 使用运行时默认值。
    #[serde(
        default,
        alias = "responseTimeoutSecs",
        alias = "permissionResponseTimeoutSecs"
    )]
    pub response_timeout_secs: Option<u64>,
    /// 附加允许工作目录。
    ///
    /// 对齐旧 settings `permissions.additionalDirectories`，供权限上下文或
    /// `add-dir` 类命令恢复会话工作目录范围。
    #[serde(default, rename = "additionalDirectories")]
    pub additional_directories: Vec<String>,
    /// 是否禁用 bypass permissions 模式。
    ///
    /// 对齐 TS settings `permissions.disableBypassPermissionsMode`，合法持久化值为
    /// `"disable"`；`None` 表示未设置。
    #[serde(default, rename = "disableBypassPermissionsMode")]
    pub disable_bypass_permissions_mode: Option<String>,
    /// 是否禁用 auto mode。
    ///
    /// 对齐 TS settings `permissions.disableAutoMode`，合法持久化值为
    /// `"disable"`；`None` 表示未设置。
    #[serde(default, rename = "disableAutoMode")]
    pub disable_auto_mode: Option<String>,
}

/// auto mode 分类器提示配置。
///
/// 对齐 TS 顶层 settings `autoMode`。`deny` 在 TS 中只对 `USER_TYPE=ant`
/// 迁移到 soft_deny，配置层保留原始字段，聚合 helper 再按调用方环境决定。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AutoModePromptConfig {
    /// 允许规则提示。
    #[serde(default)]
    pub allow: Vec<String>,
    /// 软拒绝规则提示。
    #[serde(default, rename = "soft_deny")]
    pub soft_deny: Vec<String>,
    /// 拒绝规则提示。
    #[serde(default)]
    pub deny: Vec<String>,
    /// 环境提示。
    #[serde(default)]
    pub environment: Vec<String>,
}

impl AutoModePromptConfig {
    /// 返回配置是否没有任何提示条目。
    pub fn is_empty(&self) -> bool {
        self.allow.is_empty()
            && self.soft_deny.is_empty()
            && self.deny.is_empty()
            && self.environment.is_empty()
    }

    /// 按 TS getAutoModeConfig 语义追加另一层配置。
    pub fn append_from(&mut self, overlay: &Self, user_type_is_ant: bool) {
        self.allow.extend(overlay.allow.clone());
        self.soft_deny.extend(overlay.soft_deny.clone());
        if user_type_is_ant {
            self.soft_deny.extend(overlay.deny.clone());
        }
        self.environment.extend(overlay.environment.clone());
    }
}

/// 非交互会话 I/O 配置。
///
/// 该结构承载旧 TS root commander 中只在 `--print`/SDK 场景生效的格式选项。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SessionConfig {
    /// 输出格式：`text`、`json` 或 `stream-json`。
    #[serde(default, rename = "outputFormat")]
    pub output_format: Option<String>,
    /// 输入格式：`text` 或 `stream-json`。
    #[serde(default, rename = "inputFormat")]
    pub input_format: Option<String>,
    /// 结构化输出 JSON Schema。
    #[serde(default, rename = "jsonSchema")]
    pub json_schema: Option<serde_json::Value>,
    /// 覆盖默认 system prompt。
    ///
    /// 对齐 TS root commander 的 `--system-prompt` / `--system-prompt-file`；配置层
    /// 承载最终文本，真实 prompt 构建由后续 runtime 接入。
    #[serde(default, rename = "systemPrompt")]
    pub system_prompt: Option<String>,
    /// 追加到默认 system prompt 末尾的文本。
    ///
    /// 对齐 TS root commander 的 `--append-system-prompt` /
    /// `--append-system-prompt-file`。
    #[serde(default, rename = "appendSystemPrompt")]
    pub append_system_prompt: Option<String>,
}

impl SessionConfig {
    /// 合并会话配置。
    pub fn merge(&self, overlay: &Self) -> Self {
        Self {
            output_format: overlay
                .output_format
                .clone()
                .or_else(|| self.output_format.clone()),
            input_format: overlay
                .input_format
                .clone()
                .or_else(|| self.input_format.clone()),
            json_schema: overlay
                .json_schema
                .clone()
                .or_else(|| self.json_schema.clone()),
            system_prompt: overlay
                .system_prompt
                .clone()
                .or_else(|| self.system_prompt.clone()),
            append_system_prompt: overlay
                .append_system_prompt
                .clone()
                .or_else(|| self.append_system_prompt.clone()),
        }
    }
}

/// MCP server 配置。
///
/// 该结构是配置层的轻量形状，避免 `poem-config` 反向依赖 `poem-mcp`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct McpOAuthConfig {
    #[serde(default, rename = "clientId")]
    pub client_id: Option<String>,
    #[serde(default, rename = "clientSecret")]
    pub client_secret: Option<String>,
    #[serde(default, rename = "callbackPort")]
    pub callback_port: Option<u16>,
    #[serde(default, rename = "authServerMetadataUrl")]
    pub auth_server_metadata_url: Option<String>,
    #[serde(default, rename = "redirectUri")]
    pub redirect_uri: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
}

impl McpOAuthConfig {
    fn merge(&self, overlay: &Self) -> Self {
        Self {
            client_id: overlay.client_id.clone().or_else(|| self.client_id.clone()),
            client_secret: overlay
                .client_secret
                .clone()
                .or_else(|| self.client_secret.clone()),
            callback_port: overlay.callback_port.or(self.callback_port),
            auth_server_metadata_url: overlay
                .auth_server_metadata_url
                .clone()
                .or_else(|| self.auth_server_metadata_url.clone()),
            redirect_uri: overlay
                .redirect_uri
                .clone()
                .or_else(|| self.redirect_uri.clone()),
            scopes: if overlay.scopes.is_empty() {
                self.scopes.clone()
            } else {
                overlay.scopes.clone()
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct McpServerConfig {
    /// transport 类型；旧 stdio 配置可省略。
    #[serde(rename = "type", default)]
    pub transport: Option<String>,
    /// stdio 命令。
    #[serde(default)]
    pub command: Option<String>,
    /// stdio 参数。
    #[serde(default)]
    pub args: Vec<String>,
    /// 远程 server URL。
    #[serde(default)]
    pub url: Option<String>,
    /// stdio 环境变量。
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// stdio 子进程工作目录。相对路径配置会在运行时解析为绝对路径。
    #[serde(default, alias = "cwd", alias = "workingDirectory")]
    pub working_directory: Option<String>,
    /// 远程 header。
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// OAuth/auth token 摘要。
    #[serde(default, rename = "authToken")]
    pub auth_token: Option<String>,
    #[serde(default)]
    pub oauth: Option<McpOAuthConfig>,
    /// 是否启用；缺省等同启用。
    #[serde(default)]
    pub disabled: bool,
}

impl McpServerConfig {
    /// 合并 server 配置。
    pub fn merge(&self, overlay: &Self) -> Self {
        let mut env = self.env.clone();
        env.extend(overlay.env.clone());
        let mut headers = self.headers.clone();
        headers.extend(overlay.headers.clone());
        Self {
            transport: overlay.transport.clone().or_else(|| self.transport.clone()),
            command: overlay.command.clone().or_else(|| self.command.clone()),
            args: if overlay.args.is_empty() {
                self.args.clone()
            } else {
                overlay.args.clone()
            },
            url: overlay.url.clone().or_else(|| self.url.clone()),
            env,
            working_directory: overlay
                .working_directory
                .clone()
                .or_else(|| self.working_directory.clone()),
            headers,
            auth_token: overlay
                .auth_token
                .clone()
                .or_else(|| self.auth_token.clone()),
            oauth: match (&self.oauth, &overlay.oauth) {
                (Some(base), Some(overlay)) => Some(base.merge(overlay)),
                (None, Some(overlay)) => Some(overlay.clone()),
                (Some(base), None) => Some(base.clone()),
                (None, None) => None,
            },
            disabled: self.disabled || overlay.disabled,
        }
    }
}

fn merge_mcp_servers(
    base: &BTreeMap<String, McpServerConfig>,
    overlay: &BTreeMap<String, McpServerConfig>,
) -> BTreeMap<String, McpServerConfig> {
    let mut merged = base.clone();
    for (name, server) in overlay {
        let next = merged
            .get(name)
            .map(|existing| existing.merge(server))
            .unwrap_or_else(|| server.clone());
        merged.insert(name.clone(), next);
    }
    merged
}

fn merge_optional_auto_mode(
    base: &Option<AutoModePromptConfig>,
    overlay: &Option<AutoModePromptConfig>,
) -> Option<AutoModePromptConfig> {
    match (base, overlay) {
        (Some(base), Some(overlay)) => {
            let mut merged = base.clone();
            merged.allow.extend(overlay.allow.clone());
            merged.soft_deny.extend(overlay.soft_deny.clone());
            merged.deny.extend(overlay.deny.clone());
            merged.environment.extend(overlay.environment.clone());
            Some(merged)
        }
        (None, Some(overlay)) => Some(overlay.clone()),
        (Some(base), None) => Some(base.clone()),
        (None, None) => None,
    }
}

fn merge_json_maps_like_ts(
    base: &mut BTreeMap<String, serde_json::Value>,
    overlay: &BTreeMap<String, serde_json::Value>,
) {
    for (key, overlay_value) in overlay {
        match (base.get_mut(key), overlay_value) {
            (
                Some(serde_json::Value::Object(base_object)),
                serde_json::Value::Object(overlay_object),
            ) => merge_json_objects_like_ts(base_object, overlay_object),
            (
                Some(serde_json::Value::Array(base_array)),
                serde_json::Value::Array(overlay_array),
            ) => {
                append_json_array_unique(base_array, overlay_array);
            }
            _ => {
                base.insert(key.clone(), overlay_value.clone());
            }
        }
    }
}

fn merge_optional_json_object_like_ts(
    base: &Option<serde_json::Value>,
    overlay: &Option<serde_json::Value>,
) -> Option<serde_json::Value> {
    match (base, overlay) {
        (None, None) => None,
        (Some(value), None) => Some(value.clone()),
        (None, Some(value)) => Some(value.clone()),
        (Some(base_value), Some(overlay_value)) => {
            let (Some(base_object), Some(overlay_object)) =
                (base_value.as_object(), overlay_value.as_object())
            else {
                return Some(overlay_value.clone());
            };
            let mut merged = base_object.clone();
            merge_json_objects_like_ts(&mut merged, overlay_object);
            Some(serde_json::Value::Object(merged))
        }
    }
}

fn merge_json_objects_like_ts(
    base: &mut serde_json::Map<String, serde_json::Value>,
    overlay: &serde_json::Map<String, serde_json::Value>,
) {
    for (key, overlay_value) in overlay {
        match (base.get_mut(key), overlay_value) {
            (
                Some(serde_json::Value::Object(base_object)),
                serde_json::Value::Object(overlay_object),
            ) => merge_json_objects_like_ts(base_object, overlay_object),
            (
                Some(serde_json::Value::Array(base_array)),
                serde_json::Value::Array(overlay_array),
            ) => {
                append_json_array_unique(base_array, overlay_array);
            }
            _ => {
                base.insert(key.clone(), overlay_value.clone());
            }
        }
    }
}

fn append_json_array_unique(base: &mut Vec<serde_json::Value>, overlay: &[serde_json::Value]) {
    for item in overlay {
        if !base.iter().any(|existing| existing == item) {
            base.push(item.clone());
        }
    }
}

impl PermissionsConfig {
    /// 合并权限规则。
    pub fn merge(&self, overlay: &Self) -> Self {
        let mut allow = self.allow.clone();
        append_permission_rules(&mut allow, &overlay.allow);
        let mut deny = self.deny.clone();
        append_permission_rules(&mut deny, &overlay.deny);
        let mut ask = self.ask.clone();
        append_permission_rules(&mut ask, &overlay.ask);
        let mut additional_directories = self.additional_directories.clone();
        append_unique_rules(&mut additional_directories, &overlay.additional_directories);
        Self {
            allow,
            deny,
            ask,
            response_timeout_secs: overlay.response_timeout_secs.or(self.response_timeout_secs),
            additional_directories,
            disable_bypass_permissions_mode: overlay
                .disable_bypass_permissions_mode
                .clone()
                .or_else(|| self.disable_bypass_permissions_mode.clone()),
            disable_auto_mode: overlay
                .disable_auto_mode
                .clone()
                .or_else(|| self.disable_auto_mode.clone()),
        }
    }
}

/// 记忆配置。
///
/// 该结构承载 TS `.poem/settings.json` 中与 auto/team memory 相关的稳定字段，
/// 也兼容 Rust `.poemrc.json` 迁移阶段的 `memory` 对象。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MemoryConfig {
    /// 是否启用 auto memory。
    ///
    /// `None` 表示使用 TS 默认语义：未被环境或设置关闭时为启用。
    #[serde(default)]
    pub auto_memory_enabled: Option<bool>,
    /// auto memory 根目录覆盖。
    ///
    /// 该字段对应 TS `autoMemoryDirectory` / Cowork override，必须由调用方做路径安全校验。
    #[serde(default)]
    pub auto_memory_directory: Option<PathBuf>,
    /// 是否启用后台 memory consolidation（auto-dream）。
    ///
    /// `None` 表示使用 TS GrowthBook/server-side 默认；显式 bool 覆盖默认值。
    #[serde(default)]
    pub auto_dream_enabled: Option<bool>,
    /// 是否启用 team memory。
    ///
    /// TS 中还受 `feature('TEAMMEM')` 和 GrowthBook 控制；Rust 迁移阶段只在该字段或环境明确启用时接入工具 guard。
    #[serde(default)]
    pub team_memory_enabled: bool,
    /// team memory 根目录覆盖。
    ///
    /// 未设置时由 auto memory 根目录追加 `team` 推导。
    #[serde(default)]
    pub team_memory_directory: Option<PathBuf>,
}

impl MemoryConfig {
    /// 合并记忆配置。
    ///
    /// `self` 是基础配置；`overlay` 是高优先级覆盖。`None` 不覆盖已有可选字段。
    pub fn merge(&self, overlay: &Self) -> Self {
        Self {
            auto_memory_enabled: overlay.auto_memory_enabled.or(self.auto_memory_enabled),
            auto_memory_directory: overlay
                .auto_memory_directory
                .clone()
                .or_else(|| self.auto_memory_directory.clone()),
            auto_dream_enabled: overlay.auto_dream_enabled.or(self.auto_dream_enabled),
            team_memory_enabled: self.team_memory_enabled || overlay.team_memory_enabled,
            team_memory_directory: overlay
                .team_memory_directory
                .clone()
                .or_else(|| self.team_memory_directory.clone()),
        }
    }

    /// 根据配置和项目根推导 team memory 根目录。
    ///
    /// `workspace_root` 是当前项目根；返回值仅在 team memory 明确启用且 auto memory 未关闭时存在。
    pub fn resolve_team_memory_root(&self, workspace_root: &Path) -> Option<PathBuf> {
        if !self.team_memory_enabled || self.auto_memory_enabled == Some(false) {
            return None;
        }
        if let Some(root) = &self.team_memory_directory {
            return Some(root.clone());
        }
        let auto_root = self
            .auto_memory_directory
            .clone()
            .unwrap_or_else(|| default_auto_memory_root(workspace_root));
        Some(auto_root.join("team"))
    }
}

/// 计算默认 auto memory 根目录。
///
/// `workspace_root` 是项目根；返回值对齐 TS `<configHome>/projects/<sanitize(project)>/memory` 的核心路径形状。
pub fn default_auto_memory_root(workspace_root: &Path) -> PathBuf {
    default_config_home_dir()
        .join("projects")
        .join(sanitize_path_component(&workspace_root.to_string_lossy()))
        .join("memory")
}

/// 返回默认配置目录。
///
/// 该函数按环境变量优先读取旧 Poem/Claude 兼容目录，未设置时使用用户主目录下 `.poem`。
fn default_config_home_dir() -> PathBuf {
    std::env::var_os("POEM_CONFIG_DIR")
        .or_else(|| std::env::var_os("CLAUDE_CONFIG_DIR"))
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .map(|home| PathBuf::from(home).join(".poem"))
        })
        .unwrap_or_else(|| PathBuf::from(".poem"))
}

/// 将路径字符串转换为可用作目录名的组件。
///
/// `source` 是原始路径；返回值对齐 TS `sanitizePath` 的核心规则：非 ASCII 字母数字替换为 `-`。
fn sanitize_path_component(source: &str) -> String {
    const MAX_SANITIZED_LENGTH: usize = 200;
    let sanitized = source
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character
            } else {
                '-'
            }
        })
        .collect::<String>();
    if sanitized.len() <= MAX_SANITIZED_LENGTH {
        return sanitized;
    }
    let hash = djb2_hash_base36(source);
    format!("{}-{hash}", &sanitized[..MAX_SANITIZED_LENGTH])
}

/// 计算 TS fallback `djb2Hash` 风格的 base36 哈希。
fn djb2_hash_base36(source: &str) -> String {
    let mut hash: i32 = 5381;
    for byte in source.bytes() {
        hash = hash.wrapping_mul(33).wrapping_add(byte as i32);
    }
    let magnitude = i64::from(hash).abs();
    to_base36(magnitude as u64)
}

/// 将无符号整数转为 base36。
fn to_base36(mut value: u64) -> String {
    if value == 0 {
        return "0".to_string();
    }
    let mut digits = Vec::new();
    while value > 0 {
        let digit = (value % 36) as u8;
        digits.push(match digit {
            0..=9 => (b'0' + digit) as char,
            _ => (b'a' + digit - 10) as char,
        });
        value /= 36;
    }
    digits.iter().rev().collect()
}

/// 默认权限模式。
fn default_permission_mode() -> String {
    "ask".to_string()
}

/// 默认 UI 模式。
fn default_ui_mode() -> String {
    "tui".to_string()
}

/// 默认差异展示工具。
fn default_diff_tool() -> String {
    "auto".to_string()
}

/// 追加去重规则。
fn append_unique_rules(target: &mut Vec<String>, source: &[String]) {
    for rule in source {
        if !rule.trim().is_empty() && !target.iter().any(|existing| existing == rule) {
            target.push(rule.clone());
        }
    }
}

fn merge_optional_unique_string_arrays(
    base: &Option<Vec<String>>,
    overlay: &Option<Vec<String>>,
) -> Option<Vec<String>> {
    match (base, overlay) {
        (None, None) => None,
        (Some(base), None) => Some(base.clone()),
        (None, Some(overlay)) => Some(overlay.clone()),
        (Some(base), Some(overlay)) => {
            let mut merged = base.clone();
            append_unique_rules(&mut merged, overlay);
            Some(merged)
        }
    }
}

fn append_permission_rules(target: &mut Vec<String>, source: &[String]) {
    for rule in source {
        if !rule.trim().is_empty() {
            target.push(rule.clone());
        }
    }
}

fn append_unique_mcp_policy_entries(
    target: &mut Vec<McpServerPolicyEntry>,
    source: &[McpServerPolicyEntry],
) {
    for entry in source {
        if !target.iter().any(|existing| existing == entry) {
            target.push(entry.clone());
        }
    }
}

fn merge_ssh_configs_by_id(target: &mut Vec<SshConfigEntry>, source: &[SshConfigEntry]) {
    for entry in source {
        if let Some(existing) = target.iter_mut().find(|existing| existing.id == entry.id) {
            *existing = entry.clone();
        } else {
            target.push(entry.clone());
        }
    }
}

fn append_unique_marketplace_sources(
    target: &mut Vec<ConfigMarketplaceSource>,
    source: &[ConfigMarketplaceSource],
) {
    for entry in source {
        if !target.iter().any(|existing| existing == entry) {
            target.push(entry.clone());
        }
    }
}

impl ProjectConfig {
    /// 构造项目配置。
    ///
    /// `language` 是语言代码；`api` 是 API 配置。
    /// 当语言为空时返回 `ConfigError::InvalidField`。
    pub fn new(language: impl Into<String>, api: ApiConfig) -> Result<Self, ConfigError> {
        let language = canonicalize_language(&language.into())?;
        Ok(Self {
            schema_url: None,
            language,
            api,
            memory: MemoryConfig::default(),
            permissions: PermissionsConfig::default(),
            session: SessionConfig::default(),
            mcp_servers: BTreeMap::new(),
            enable_all_project_mcp_servers: None,
            disabled_mcpjson_servers: Vec::new(),
            allowed_mcp_servers: Vec::new(),
            denied_mcp_servers: Vec::new(),
            env: BTreeMap::new(),
            enabled_plugins: Vec::new(),
            enabled_plugins_raw: BTreeMap::new(),
            ssh_configs: Vec::new(),
            extra_known_marketplaces: BTreeMap::new(),
            strict_known_marketplaces: Vec::new(),
            blocked_marketplaces: Vec::new(),
            plugin_configs: BTreeMap::new(),
            agents: BTreeMap::new(),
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
            allowed_http_hook_urls: Vec::new(),
            http_hook_allowed_env_vars: Vec::new(),
            respect_gitignore: None,
            attribution: None,
            include_co_authored_by: None,
            include_git_instructions: None,
            available_models: None,
            model_overrides: BTreeMap::new(),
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
            company_announcements: Vec::new(),
            auto_updates_channel: None,
            disable_deep_link_registration: None,
            poemai_md_excludes: Vec::new(),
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
            disable_auto_mode: None,
            skip_dangerous_mode_permission_prompt: None,
            skip_auto_permission_prompt: None,
            use_auto_mode_during_plan: None,
            auto_mode: None,
            has_completed_onboarding: false,
            has_acknowledged_cost_threshold: false,
            idle_return_dismissed: false,
            diff_tool: "auto".to_string(),
            plans_directory: None,
            auto_connect_ide: None,
            auto_install_ide_extension: None,
            has_ide_auto_connect_dialog_been_shown: false,
            has_ide_onboarding_been_shown: BTreeMap::new(),
            permission_mode: "ask".to_string(),
            ui_mode: "tui".to_string(),
            legacy_extra: BTreeMap::new(),
        })
    }

    /// 解析旧 `.poemrc` 兼容样本。
    ///
    /// `source` 是配置 JSON 文本；返回值是提取出的项目配置。
    pub fn parse_legacy_json_sample(source: &str) -> Result<Self, ConfigError> {
        let value: serde_json::Value =
            serde_json::from_str(source).map_err(|e| ConfigError::InvalidField {
                field: "json".to_string(),
                reason: t_with_params("config.jsonParseFailed", &[("error", &e.to_string())]),
            })?;

        let looks_like_project_config = value.get("api").is_some() || value.get("format").is_some();
        let language = value
            .get("language")
            .and_then(|v| v.as_str())
            .or_else(|| (!looks_like_project_config).then_some(""))
            .ok_or_else(|| ConfigError::MissingField {
                field: "language".to_string(),
            })?;

        let format = value
            .get("format")
            .and_then(|v| v.as_str())
            .or_else(|| {
                value
                    .get("api")
                    .and_then(|api| api.get("format"))
                    .and_then(|v| v.as_str())
            })
            .or_else(|| {
                value
                    .get("api")
                    .and_then(serde_json::Value::as_object)
                    .map(|_| "auto")
            })
            .or_else(|| (!looks_like_project_config).then_some(""))
            .ok_or_else(|| ConfigError::MissingField {
                field: "api.format".to_string(),
            })?;

        let mut api = ApiConfig::new(format).unwrap_or_else(|_| ApiConfig {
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
        });

        api.context_window = value
            .get("api")
            .and_then(|api| api.get("context_window"))
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok());
        api.provider = value
            .get("provider")
            .and_then(|v| v.as_str())
            .or_else(|| {
                value
                    .get("api")
                    .and_then(|api| api.get("provider"))
                    .and_then(|v| v.as_str())
            })
            .map(|s| s.to_string());

        api.base_url = value
            .get("baseUrl")
            .and_then(|v| v.as_str())
            .or_else(|| {
                value
                    .get("api")
                    .and_then(|api| api.get("base_url"))
                    .and_then(|v| v.as_str())
            })
            .or_else(|| {
                value
                    .get("api")
                    .and_then(|api| api.get("baseUrl"))
                    .and_then(|v| v.as_str())
            })
            .map(|s| s.to_string());

        api.api_key = value
            .get("apiKey")
            .and_then(|v| v.as_str())
            .or_else(|| value.get("api_key").and_then(|v| v.as_str()))
            .or_else(|| {
                value
                    .get("api")
                    .and_then(|api| api.get("api_key"))
                    .and_then(|v| v.as_str())
            })
            .or_else(|| {
                value
                    .get("api")
                    .and_then(|api| api.get("apiKey"))
                    .and_then(|v| v.as_str())
            })
            .map(|s| s.to_string());

        api.model = value
            .get("model")
            .and_then(|v| v.as_str())
            .or_else(|| {
                value
                    .get("api")
                    .and_then(|api| api.get("model"))
                    .and_then(|v| v.as_str())
            })
            .map(|s| s.to_string());

        api.max_tokens = value
            .get("maxTokens")
            .and_then(|v| v.as_u64())
            .or_else(|| {
                value
                    .get("api")
                    .and_then(|api| api.get("max_tokens"))
                    .and_then(|v| v.as_u64())
            })
            .or_else(|| {
                value
                    .get("api")
                    .and_then(|api| api.get("maxTokens"))
                    .and_then(|v| v.as_u64())
            })
            .map(|n| n as u32);

        api.temperature = value
            .get("temperature")
            .and_then(|v| v.as_f64())
            .or_else(|| {
                value
                    .get("api")
                    .and_then(|api| api.get("temperature"))
                    .and_then(|v| v.as_f64())
            });

        api.top_p = value
            .get("topP")
            .and_then(|v| v.as_f64())
            .or_else(|| {
                value
                    .get("api")
                    .and_then(|api| api.get("top_p"))
                    .and_then(|v| v.as_f64())
            })
            .or_else(|| {
                value
                    .get("api")
                    .and_then(|api| api.get("topP"))
                    .and_then(|v| v.as_f64())
            });

        api.timeout_ms = value
            .get("timeout")
            .and_then(|v| v.as_u64())
            .or_else(|| {
                value
                    .get("api")
                    .and_then(|api| api.get("timeout_ms"))
                    .and_then(|v| v.as_u64())
            })
            .or_else(|| {
                value
                    .get("api")
                    .and_then(|api| api.get("timeout"))
                    .and_then(|v| v.as_u64())
            });

        api.retry_count = value
            .get("retry")
            .and_then(|v| v.as_u64())
            .or_else(|| value.get("retries").and_then(|v| v.as_u64()))
            .or_else(|| {
                value
                    .get("api")
                    .and_then(|api| api.get("retry_count"))
                    .and_then(|v| v.as_u64())
            })
            .or_else(|| {
                value
                    .get("api")
                    .and_then(|api| api.get("retry"))
                    .and_then(|v| v.as_u64())
            })
            .map(|n| n as u32);

        api.proxy_url = value
            .get("proxy")
            .and_then(|v| v.as_str())
            .or_else(|| {
                value
                    .get("api")
                    .and_then(|api| api.get("proxy_url"))
                    .and_then(|v| v.as_str())
            })
            .or_else(|| {
                value
                    .get("api")
                    .and_then(|api| api.get("proxy"))
                    .and_then(|v| v.as_str())
            })
            .map(|s| s.to_string());

        let is_partial_settings_overlay =
            language.trim().is_empty() || api.format.trim().is_empty();
        let mut config = Self::new(language.to_string(), api.clone()).unwrap_or(Self {
            schema_url: None,
            language: language.to_string(),
            api,
            memory: MemoryConfig::default(),
            permissions: PermissionsConfig::default(),
            session: SessionConfig::default(),
            mcp_servers: BTreeMap::new(),
            enable_all_project_mcp_servers: None,
            disabled_mcpjson_servers: Vec::new(),
            allowed_mcp_servers: Vec::new(),
            denied_mcp_servers: Vec::new(),
            env: BTreeMap::new(),
            enabled_plugins: Vec::new(),
            enabled_plugins_raw: BTreeMap::new(),
            ssh_configs: Vec::new(),
            extra_known_marketplaces: BTreeMap::new(),
            strict_known_marketplaces: Vec::new(),
            blocked_marketplaces: Vec::new(),
            plugin_configs: BTreeMap::new(),
            agents: BTreeMap::new(),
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
            allowed_http_hook_urls: Vec::new(),
            http_hook_allowed_env_vars: Vec::new(),
            respect_gitignore: None,
            attribution: None,
            include_co_authored_by: None,
            include_git_instructions: None,
            available_models: None,
            model_overrides: BTreeMap::new(),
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
            company_announcements: Vec::new(),
            auto_updates_channel: None,
            disable_deep_link_registration: None,
            poemai_md_excludes: Vec::new(),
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
            diff_tool: "auto".to_string(),
            plans_directory: None,
            auto_connect_ide: None,
            auto_install_ide_extension: None,
            has_ide_auto_connect_dialog_been_shown: false,
            has_ide_onboarding_been_shown: BTreeMap::new(),
            disable_auto_mode: None,
            skip_dangerous_mode_permission_prompt: None,
            skip_auto_permission_prompt: None,
            use_auto_mode_during_plan: None,
            auto_mode: None,
            permission_mode: if is_partial_settings_overlay {
                String::new()
            } else {
                "ask".to_string()
            },
            ui_mode: if is_partial_settings_overlay {
                String::new()
            } else {
                "tui".to_string()
            },
            legacy_extra: BTreeMap::new(),
        });
        if is_partial_settings_overlay {
            config.permission_mode.clear();
            config.ui_mode.clear();
            config.diff_tool.clear();
        }

        if let Some(permission_mode) = value
            .get("permissionMode")
            .and_then(|v| v.as_str())
            .or_else(|| {
                value
                    .get("permissions")
                    .and_then(|permissions| permissions.get("defaultMode"))
                    .and_then(|v| v.as_str())
            })
        {
            config.permission_mode = permission_mode.to_string();
        }

        if let Some(ui_mode) = value.get("uiMode").and_then(|v| v.as_str()) {
            config.ui_mode = ui_mode.to_string();
        }

        if let Some(diff_tool) = value.get("diffTool").and_then(|v| v.as_str()) {
            config.diff_tool = diff_tool.to_string();
        }
        config.disable_auto_mode = value
            .get("disableAutoMode")
            .and_then(|item| item.as_str())
            .filter(|item| !item.trim().is_empty())
            .map(ToString::to_string);
        config.skip_dangerous_mode_permission_prompt = value
            .get("skipDangerousModePermissionPrompt")
            .and_then(|item| item.as_bool());
        config.skip_auto_permission_prompt = value
            .get("skipAutoPermissionPrompt")
            .and_then(|item| item.as_bool());
        config.use_auto_mode_during_plan = value
            .get("useAutoModeDuringPlan")
            .and_then(|item| item.as_bool());
        config.auto_mode = parse_auto_mode_prompt_config(value.get("autoMode"));
        config.auto_connect_ide = value.get("autoConnectIde").and_then(|v| v.as_bool());
        config.auto_install_ide_extension = value
            .get("autoInstallIdeExtension")
            .and_then(|v| v.as_bool());
        config.has_ide_auto_connect_dialog_been_shown = value
            .get("hasIdeAutoConnectDialogBeenShown")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        config.has_ide_onboarding_been_shown = value
            .get("hasIdeOnboardingBeenShown")
            .and_then(|value| {
                value.as_object().map(|object| {
                    object
                        .iter()
                        .filter_map(|(key, value)| {
                            value.as_bool().map(|shown| (key.clone(), shown))
                        })
                        .collect()
                })
            })
            .unwrap_or_default();

        config.memory = parse_memory_config(&value);
        config.permissions = parse_permissions_config(&value);
        config.session = parse_session_config(&value)?;
        config.mcp_servers = parse_mcp_servers_config(&value)?;
        config.enable_all_project_mcp_servers = value
            .get("enableAllProjectMcpServers")
            .and_then(|item| item.as_bool());
        config.disabled_mcpjson_servers =
            parse_string_array_field(value.get("disabledMcpjsonServers"));
        config.allowed_mcp_servers =
            parse_mcp_server_policy_entries(value.get("allowedMcpServers"));
        config.denied_mcp_servers = parse_mcp_server_policy_entries(value.get("deniedMcpServers"));
        config.env = parse_env_map_field(value.get("env"));
        let (enabled_plugins_raw, enabled_plugins) =
            parse_enabled_plugins_field(value.get("enabledPlugins"));
        config.enabled_plugins_raw = enabled_plugins_raw;
        config.enabled_plugins = enabled_plugins;
        config.ssh_configs = parse_ssh_configs_field(value.get("sshConfigs"));
        config.extra_known_marketplaces =
            parse_extra_known_marketplaces_field(value.get("extraKnownMarketplaces"));
        config.strict_known_marketplaces =
            parse_marketplace_sources_field(value.get("strictKnownMarketplaces"));
        config.blocked_marketplaces =
            parse_marketplace_sources_field(value.get("blockedMarketplaces"));
        config.plugin_configs = parse_plugin_configs_field(value.get("pluginConfigs"));
        config.agents = parse_json_object_field(value.get("agents"));
        config.always_thinking_enabled = value
            .get("alwaysThinkingEnabled")
            .and_then(|item| item.as_bool());
        config.output_style = value
            .get("outputStyle")
            .and_then(|item| item.as_str())
            .filter(|item| !item.trim().is_empty())
            .map(str::to_string);
        config.proactivity = value
            .get("proactivity")
            .filter(|item| !item.is_null())
            .map(|item| {
                serde_json::from_value(item.clone()).map_err(|error| ConfigError::InvalidField {
                    field: "proactivity".into(),
                    reason: error.to_string(),
                })
            })
            .transpose()?;
        config.advisor_model = value
            .get("advisorModel")
            .and_then(|item| item.as_str())
            .filter(|item| !item.trim().is_empty())
            .map(str::to_string);
        config.fast_mode = value.get("fastMode").and_then(|item| item.as_bool());
        config.fast_mode_per_session_opt_in = value
            .get("fastModePerSessionOptIn")
            .and_then(|item| item.as_bool());
        config.agent = value
            .get("agent")
            .and_then(|item| item.as_str())
            .filter(|item| !item.trim().is_empty())
            .map(str::to_string);
        config.minimum_version = value
            .get("minimumVersion")
            .and_then(|item| item.as_str())
            .filter(|item| !item.trim().is_empty())
            .map(str::to_string);
        config.plugin_trust_message = value
            .get("pluginTrustMessage")
            .and_then(|item| item.as_str())
            .filter(|item| !item.trim().is_empty())
            .map(str::to_string);
        config.api_key_helper = value
            .get("apiKeyHelper")
            .and_then(|item| item.as_str())
            .filter(|item| !item.trim().is_empty())
            .map(str::to_string);
        config.aws_credential_export = value
            .get("awsCredentialExport")
            .and_then(|item| item.as_str())
            .filter(|item| !item.trim().is_empty())
            .map(str::to_string);
        config.aws_auth_refresh = value
            .get("awsAuthRefresh")
            .and_then(|item| item.as_str())
            .filter(|item| !item.trim().is_empty())
            .map(str::to_string);
        config.gcp_auth_refresh = value
            .get("gcpAuthRefresh")
            .and_then(|item| item.as_str())
            .filter(|item| !item.trim().is_empty())
            .map(str::to_string);
        config.xaa_idp = parse_xaa_idp_config(value.get("xaaIdp"));
        config.sandbox = parse_sandbox_config(value.get("sandbox"));
        config.hooks = parse_hooks_config(value.get("hooks"));
        config.remote_default_environment_id = value
            .get("remote")
            .and_then(|item| item.get("defaultEnvironmentId"))
            .and_then(|item| item.as_str())
            .filter(|item| !item.trim().is_empty())
            .map(str::to_string);
        config.worktree_symlink_directories = parse_string_array_field(
            value
                .get("worktree")
                .and_then(|item| item.get("symlinkDirectories")),
        );
        config.worktree_sparse_paths = parse_string_array_field(
            value
                .get("worktree")
                .and_then(|item| item.get("sparsePaths")),
        );
        config.verbose = value.get("verbose").and_then(|item| item.as_bool());
        config.preferred_notif_channel = value
            .get("preferredNotifChannel")
            .and_then(|item| item.as_str())
            .filter(|item| !item.trim().is_empty())
            .map(str::to_string);
        config.editor_mode = value
            .get("editorMode")
            .and_then(|item| item.as_str())
            .filter(|item| !item.trim().is_empty())
            .map(str::to_string);
        config.teammate_mode = value
            .get("teammateMode")
            .and_then(|item| item.as_str())
            .filter(|item| !item.trim().is_empty())
            .map(str::to_string);
        config.theme = value
            .get("theme")
            .and_then(|item| item.as_str())
            .filter(|item| !item.trim().is_empty())
            .map(str::to_string);
        config.file_suggestion = parse_file_suggestion_config(value.get("fileSuggestion"));
        config.voice_enabled = value.get("voiceEnabled").and_then(|item| item.as_bool());
        config.remote_control_at_startup = value
            .get("remoteControlAtStartup")
            .and_then(|item| item.as_bool());
        config.classifier_permissions_enabled = value
            .get("classifierPermissionsEnabled")
            .and_then(|item| item.as_bool());
        config.min_sleep_duration_ms = value.get("minSleepDurationMs").and_then(|item| {
            item.as_u64().or_else(|| {
                item.as_i64()
                    .filter(|duration| *duration >= 0)
                    .map(|duration| duration as u64)
            })
        });
        config.max_sleep_duration_ms = value
            .get("maxSleepDurationMs")
            .and_then(|item| item.as_i64())
            .filter(|duration| *duration >= -1);
        config.prompt_suggestion_enabled = value
            .get("promptSuggestionEnabled")
            .and_then(|item| item.as_bool());
        config.show_clear_context_on_plan_accept = value
            .get("showClearContextOnPlanAccept")
            .and_then(|item| item.as_bool());
        config.channels_enabled = value.get("channelsEnabled").and_then(|item| item.as_bool());
        config.prefers_reduced_motion = value
            .get("prefersReducedMotion")
            .and_then(|item| item.as_bool());
        config.show_thinking_summaries = value
            .get("showThinkingSummaries")
            .and_then(|item| item.as_bool());
        config.status_line = parse_status_line_config(value.get("statusLine"));
        config.disable_all_hooks = value.get("disableAllHooks").and_then(|item| item.as_bool());
        config.default_shell = value
            .get("defaultShell")
            .and_then(|item| item.as_str())
            .filter(|item| matches!(*item, "bash" | "powershell"))
            .map(str::to_string);
        config.allow_managed_hooks_only = value
            .get("allowManagedHooksOnly")
            .and_then(|item| item.as_bool());
        config.allowed_http_hook_urls = parse_string_array_field(value.get("allowedHttpHookUrls"));
        config.http_hook_allowed_env_vars =
            parse_string_array_field(value.get("httpHookAllowedEnvVars"));
        config.respect_gitignore = value
            .get("respectGitignore")
            .and_then(|item| item.as_bool());
        config.attribution = parse_attribution_config(value.get("attribution"));
        config.include_co_authored_by = value
            .get("includeCoAuthoredBy")
            .and_then(|item| item.as_bool());
        config.include_git_instructions = value
            .get("includeGitInstructions")
            .and_then(|item| item.as_bool());
        config.available_models = value
            .get("availableModels")
            .map(|_| parse_string_array_field(value.get("availableModels")));
        config.model_overrides = parse_string_map_field(value.get("modelOverrides"));
        config.force_login_method = value
            .get("forceLoginMethod")
            .and_then(|item| item.as_str())
            .filter(|item| matches!(*item, "poemaiai" | "console"))
            .map(str::to_string);
        config.spinner_tips_enabled = value
            .get("spinnerTipsEnabled")
            .and_then(|item| item.as_bool());
        config.spinner_verbs = parse_spinner_verbs_config(value.get("spinnerVerbs"));
        config.spinner_tips_override =
            parse_spinner_tips_override_config(value.get("spinnerTipsOverride"));
        config.syntax_highlighting_disabled = value
            .get("syntaxHighlightingDisabled")
            .and_then(|item| item.as_bool());
        config.terminal_title_from_rename = value
            .get("terminalTitleFromRename")
            .and_then(|item| item.as_bool());
        config.effort_level = value
            .get("effortLevel")
            .and_then(|item| item.as_str())
            .filter(|item| matches!(*item, "low" | "medium" | "high" | "max"))
            .map(str::to_string);
        config.force_login_org_uuid = value
            .get("forceLoginOrgUUID")
            .and_then(|item| item.as_str())
            .filter(|item| !item.trim().is_empty())
            .map(str::to_string);
        config.otel_headers_helper = value
            .get("otelHeadersHelper")
            .and_then(|item| item.as_str())
            .filter(|item| !item.trim().is_empty())
            .map(str::to_string);
        config.feedback_survey_rate = value
            .get("feedbackSurveyRate")
            .and_then(|item| item.as_f64())
            .filter(|rate| (0.0..=1.0).contains(rate));
        config.company_announcements = parse_string_array_field(value.get("companyAnnouncements"));
        config.auto_updates_channel = value
            .get("autoUpdatesChannel")
            .and_then(|item| item.as_str())
            .filter(|item| matches!(*item, "latest" | "stable"))
            .map(str::to_string);
        config.disable_deep_link_registration = value
            .get("disableDeepLinkRegistration")
            .and_then(|item| item.as_str())
            .filter(|item| *item == "disable")
            .map(str::to_string);
        config.poemai_md_excludes = parse_string_array_field(value.get("poemaiMdExcludes"));
        config.assistant = value.get("assistant").and_then(|item| item.as_bool());
        config.assistant_name = value
            .get("assistantName")
            .and_then(|item| item.as_str())
            .filter(|item| !item.trim().is_empty())
            .map(str::to_string);
        config.allowed_channel_plugins =
            parse_allowed_channel_plugins_field(value.get("allowedChannelPlugins"));
        config.default_view = value
            .get("defaultView")
            .and_then(|item| item.as_str())
            .filter(|item| matches!(*item, "chat" | "transcript"))
            .map(str::to_string);
        config.task_complete_notif_enabled = value
            .get("taskCompleteNotifEnabled")
            .and_then(|item| item.as_bool());
        config.input_needed_notif_enabled = value
            .get("inputNeededNotifEnabled")
            .and_then(|item| item.as_bool());
        config.agent_push_notif_enabled = value
            .get("agentPushNotifEnabled")
            .and_then(|item| item.as_bool());
        config.auto_compact_enabled = value
            .get("autoCompactEnabled")
            .and_then(|item| item.as_bool());
        config.file_checkpointing_enabled = value
            .get("fileCheckpointingEnabled")
            .and_then(|item| item.as_bool());
        config.terminal_progress_bar_enabled = value
            .get("terminalProgressBarEnabled")
            .and_then(|item| item.as_bool());
        config.todo_feature_enabled = value
            .get("todoFeatureEnabled")
            .and_then(|item| item.as_bool());
        config.show_turn_duration = value
            .get("showTurnDuration")
            .and_then(|item| item.as_bool());
        config.cleanup_period_days = value.get("cleanupPeriodDays").and_then(|item| {
            item.as_u64().or_else(|| {
                item.as_i64()
                    .filter(|days| *days >= 0)
                    .map(|days| days as u64)
            })
        });
        config.skip_web_fetch_preflight = value
            .get("skipWebFetchPreflight")
            .and_then(|item| item.as_bool());
        config.allow_managed_permission_rules_only = value
            .get("allowManagedPermissionRulesOnly")
            .and_then(|item| item.as_bool());
        config.allow_managed_mcp_servers_only = value
            .get("allowManagedMcpServersOnly")
            .and_then(|item| item.as_bool());
        config.strict_plugin_only_customization =
            parse_strict_plugin_only_customization(value.get("strictPluginOnlyCustomization"));
        config.has_completed_onboarding = value
            .get("hasCompletedOnboarding")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        config.has_acknowledged_cost_threshold = value
            .get("hasAcknowledgedCostThreshold")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        config.idle_return_dismissed = value
            .get("idleReturnDismissed")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        config.plans_directory = value
            .get("plansDirectory")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        config.schema_url = value
            .get("$schema")
            .and_then(|item| item.as_str())
            .filter(|item| *item == POEM_CODE_SETTINGS_SCHEMA_URL)
            .map(str::to_string);
        config.legacy_extra = parse_legacy_extra_fields(&value);
        // Preserve explicit clears separately from missing Option values.
        let editable = crate::settings_patch::extract(&value);
        let cleared: Vec<_> = API_CLEARABLE_FIELDS
            .iter()
            .copied()
            .filter(|field| editable.get(*field).is_some_and(serde_json::Value::is_null))
            .collect();
        if !cleared.is_empty() {
            config
                .legacy_extra
                .insert(API_CLEARS.into(), serde_json::json!(cleared));
        }

        if editable
            .get("native_memory_directory")
            .is_some_and(serde_json::Value::is_null)
        {
            config.legacy_extra.insert(
                "__poemMemoryDirectoryCleared".into(),
                serde_json::json!(true),
            );
        }
        // 传统设置保留用户的原始语言别名，以便向后兼容的往返。
        // 运行时验证仍然通过 `canonicalize_language` 接受和验证
        // 别名，而新配置使用规范的 `zh-CN`/`en-US` 值。
        config.language = language.to_string();

        Ok(config)
    }

    /// 渲染为稳定的配置摘要。
    pub fn render_summary(&self) -> String {
        format!(
            "language={};api.format={};api.model={}",
            self.language,
            self.api.format,
            self.api.model.as_deref().unwrap_or("<unset>")
        )
    }

    pub fn apply_api_overlay(&mut self, overlay: &ApiConfig) {
        self.api = self.api.merge(overlay);
        let mut clears = api_clears(&self.legacy_extra);
        clears.retain(|field| !api_field_is_set(overlay, field));
        if clears.is_empty() {
            self.legacy_extra.remove(API_CLEARS);
        } else {
            self.legacy_extra
                .insert(API_CLEARS.into(), serde_json::json!(clears));
        }
    }

    /// 合并项目配置。
    ///
    /// `self` 是基础配置；`overlay` 是优先级更高的覆盖配置。
    pub fn merge(&self, overlay: &Self) -> Self {
        Self {
            schema_url: overlay
                .schema_url
                .clone()
                .or_else(|| self.schema_url.clone()),
            language: if overlay.language.trim().is_empty() {
                self.language.clone()
            } else {
                canonicalize_language(&overlay.language)
                    .unwrap_or_else(|_| overlay.language.clone())
            },
            api: merge_api_with_clears(&self.api, &overlay.api, &overlay.legacy_extra),
            memory: {
                let mut memory = self.memory.merge(&overlay.memory);
                if overlay
                    .legacy_extra
                    .get("__poemMemoryDirectoryCleared")
                    .and_then(serde_json::Value::as_bool)
                    == Some(true)
                {
                    memory.auto_memory_directory = None;
                }
                memory
            },
            permissions: self.permissions.merge(&overlay.permissions),
            session: self.session.merge(&overlay.session),
            mcp_servers: merge_mcp_servers(&self.mcp_servers, &overlay.mcp_servers),
            enable_all_project_mcp_servers: overlay
                .enable_all_project_mcp_servers
                .or(self.enable_all_project_mcp_servers),
            disabled_mcpjson_servers: {
                let mut servers = self.disabled_mcpjson_servers.clone();
                append_unique_rules(&mut servers, &overlay.disabled_mcpjson_servers);
                servers
            },
            allowed_mcp_servers: {
                let mut entries = self.allowed_mcp_servers.clone();
                append_unique_mcp_policy_entries(&mut entries, &overlay.allowed_mcp_servers);
                entries
            },
            denied_mcp_servers: {
                let mut entries = self.denied_mcp_servers.clone();
                append_unique_mcp_policy_entries(&mut entries, &overlay.denied_mcp_servers);
                entries
            },
            env: {
                let mut env = self.env.clone();
                env.extend(overlay.env.clone());
                env
            },
            enabled_plugins_raw: {
                let mut plugins = self.enabled_plugins_raw.clone();
                plugins.extend(overlay.enabled_plugins_raw.clone());
                plugins
            },
            enabled_plugins: derive_enabled_plugins_from_raw(&{
                let mut plugins = self.enabled_plugins_raw.clone();
                plugins.extend(overlay.enabled_plugins_raw.clone());
                plugins
            }),
            ssh_configs: {
                let mut configs = self.ssh_configs.clone();
                merge_ssh_configs_by_id(&mut configs, &overlay.ssh_configs);
                configs
            },
            extra_known_marketplaces: {
                let mut marketplaces = self.extra_known_marketplaces.clone();
                marketplaces.extend(overlay.extra_known_marketplaces.clone());
                marketplaces
            },
            strict_known_marketplaces: {
                let mut sources = self.strict_known_marketplaces.clone();
                append_unique_marketplace_sources(&mut sources, &overlay.strict_known_marketplaces);
                sources
            },
            blocked_marketplaces: {
                let mut sources = self.blocked_marketplaces.clone();
                append_unique_marketplace_sources(&mut sources, &overlay.blocked_marketplaces);
                sources
            },
            plugin_configs: {
                let mut configs = self.plugin_configs.clone();
                for (plugin, overlay_config) in &overlay.plugin_configs {
                    configs
                        .entry(plugin.clone())
                        .and_modify(|base| {
                            for (server_name, overlay_server_config) in &overlay_config.mcp_servers
                            {
                                base.mcp_servers
                                    .entry(server_name.clone())
                                    .and_modify(|server_config| {
                                        merge_json_maps_like_ts(
                                            server_config,
                                            overlay_server_config,
                                        );
                                    })
                                    .or_insert_with(|| overlay_server_config.clone());
                            }
                            merge_json_maps_like_ts(&mut base.options, &overlay_config.options);
                        })
                        .or_insert_with(|| overlay_config.clone());
                }
                configs
            },
            agents: {
                let mut agents = self.agents.clone();
                agents.extend(overlay.agents.clone());
                agents
            },
            always_thinking_enabled: overlay
                .always_thinking_enabled
                .or(self.always_thinking_enabled),
            output_style: overlay
                .output_style
                .clone()
                .or_else(|| self.output_style.clone()),
            proactivity: overlay.proactivity.or(self.proactivity),
            advisor_model: overlay
                .advisor_model
                .clone()
                .or_else(|| self.advisor_model.clone()),
            fast_mode: overlay.fast_mode.or(self.fast_mode),
            fast_mode_per_session_opt_in: overlay
                .fast_mode_per_session_opt_in
                .or(self.fast_mode_per_session_opt_in),
            agent: overlay.agent.clone().or_else(|| self.agent.clone()),
            minimum_version: overlay
                .minimum_version
                .clone()
                .or_else(|| self.minimum_version.clone()),
            plugin_trust_message: overlay
                .plugin_trust_message
                .clone()
                .or_else(|| self.plugin_trust_message.clone()),
            api_key_helper: overlay
                .api_key_helper
                .clone()
                .or_else(|| self.api_key_helper.clone()),
            aws_credential_export: overlay
                .aws_credential_export
                .clone()
                .or_else(|| self.aws_credential_export.clone()),
            aws_auth_refresh: overlay
                .aws_auth_refresh
                .clone()
                .or_else(|| self.aws_auth_refresh.clone()),
            gcp_auth_refresh: overlay
                .gcp_auth_refresh
                .clone()
                .or_else(|| self.gcp_auth_refresh.clone()),
            xaa_idp: overlay.xaa_idp.clone().or_else(|| self.xaa_idp.clone()),
            sandbox: if overlay.sandbox.is_some()
                && overlay
                    .legacy_extra
                    .get("sandboxPolicyReplacement")
                    .and_then(serde_json::Value::as_bool)
                    == Some(true)
            {
                overlay.sandbox.clone()
            } else {
                merge_optional_json_object_like_ts(&self.sandbox, &overlay.sandbox)
            },
            hooks: merge_optional_json_object_like_ts(&self.hooks, &overlay.hooks),
            remote_default_environment_id: overlay
                .remote_default_environment_id
                .clone()
                .or_else(|| self.remote_default_environment_id.clone()),
            worktree_symlink_directories: {
                let mut dirs = self.worktree_symlink_directories.clone();
                append_unique_rules(&mut dirs, &overlay.worktree_symlink_directories);
                dirs
            },
            worktree_sparse_paths: {
                let mut paths = self.worktree_sparse_paths.clone();
                append_unique_rules(&mut paths, &overlay.worktree_sparse_paths);
                paths
            },
            verbose: overlay.verbose.or(self.verbose),
            preferred_notif_channel: overlay
                .preferred_notif_channel
                .clone()
                .or_else(|| self.preferred_notif_channel.clone()),
            editor_mode: overlay
                .editor_mode
                .clone()
                .or_else(|| self.editor_mode.clone()),
            teammate_mode: overlay
                .teammate_mode
                .clone()
                .or_else(|| self.teammate_mode.clone()),
            theme: overlay.theme.clone().or_else(|| self.theme.clone()),
            file_suggestion: overlay
                .file_suggestion
                .clone()
                .or_else(|| self.file_suggestion.clone()),
            voice_enabled: overlay.voice_enabled.or(self.voice_enabled),
            remote_control_at_startup: overlay
                .remote_control_at_startup
                .or(self.remote_control_at_startup),
            classifier_permissions_enabled: overlay
                .classifier_permissions_enabled
                .or(self.classifier_permissions_enabled),
            min_sleep_duration_ms: overlay.min_sleep_duration_ms.or(self.min_sleep_duration_ms),
            max_sleep_duration_ms: overlay.max_sleep_duration_ms.or(self.max_sleep_duration_ms),
            prompt_suggestion_enabled: overlay
                .prompt_suggestion_enabled
                .or(self.prompt_suggestion_enabled),
            show_clear_context_on_plan_accept: overlay
                .show_clear_context_on_plan_accept
                .or(self.show_clear_context_on_plan_accept),
            channels_enabled: overlay.channels_enabled.or(self.channels_enabled),
            prefers_reduced_motion: overlay
                .prefers_reduced_motion
                .or(self.prefers_reduced_motion),
            show_thinking_summaries: overlay
                .show_thinking_summaries
                .or(self.show_thinking_summaries),
            status_line: overlay
                .status_line
                .clone()
                .or_else(|| self.status_line.clone()),
            disable_all_hooks: overlay.disable_all_hooks.or(self.disable_all_hooks),
            default_shell: overlay
                .default_shell
                .clone()
                .or_else(|| self.default_shell.clone()),
            allow_managed_hooks_only: overlay
                .allow_managed_hooks_only
                .or(self.allow_managed_hooks_only),
            allowed_http_hook_urls: {
                let mut urls = self.allowed_http_hook_urls.clone();
                append_unique_rules(&mut urls, &overlay.allowed_http_hook_urls);
                urls
            },
            http_hook_allowed_env_vars: {
                let mut vars = self.http_hook_allowed_env_vars.clone();
                append_unique_rules(&mut vars, &overlay.http_hook_allowed_env_vars);
                vars
            },
            respect_gitignore: overlay.respect_gitignore.or(self.respect_gitignore),
            attribution: overlay
                .attribution
                .clone()
                .or_else(|| self.attribution.clone()),
            include_co_authored_by: overlay
                .include_co_authored_by
                .or(self.include_co_authored_by),
            include_git_instructions: overlay
                .include_git_instructions
                .or(self.include_git_instructions),
            available_models: merge_optional_unique_string_arrays(
                &self.available_models,
                &overlay.available_models,
            ),
            model_overrides: {
                let mut overrides = self.model_overrides.clone();
                overrides.extend(overlay.model_overrides.clone());
                overrides
            },
            force_login_method: overlay
                .force_login_method
                .clone()
                .or_else(|| self.force_login_method.clone()),
            spinner_tips_enabled: overlay.spinner_tips_enabled.or(self.spinner_tips_enabled),
            spinner_verbs: overlay
                .spinner_verbs
                .clone()
                .or_else(|| self.spinner_verbs.clone()),
            spinner_tips_override: overlay
                .spinner_tips_override
                .clone()
                .or_else(|| self.spinner_tips_override.clone()),
            syntax_highlighting_disabled: overlay
                .syntax_highlighting_disabled
                .or(self.syntax_highlighting_disabled),
            terminal_title_from_rename: overlay
                .terminal_title_from_rename
                .or(self.terminal_title_from_rename),
            effort_level: overlay
                .effort_level
                .clone()
                .or_else(|| self.effort_level.clone()),
            force_login_org_uuid: overlay
                .force_login_org_uuid
                .clone()
                .or_else(|| self.force_login_org_uuid.clone()),
            otel_headers_helper: overlay
                .otel_headers_helper
                .clone()
                .or_else(|| self.otel_headers_helper.clone()),
            feedback_survey_rate: overlay.feedback_survey_rate.or(self.feedback_survey_rate),
            company_announcements: {
                let mut announcements = self.company_announcements.clone();
                append_unique_rules(&mut announcements, &overlay.company_announcements);
                announcements
            },
            auto_updates_channel: overlay
                .auto_updates_channel
                .clone()
                .or_else(|| self.auto_updates_channel.clone()),
            disable_deep_link_registration: overlay
                .disable_deep_link_registration
                .clone()
                .or_else(|| self.disable_deep_link_registration.clone()),
            poemai_md_excludes: {
                let mut excludes = self.poemai_md_excludes.clone();
                append_unique_rules(&mut excludes, &overlay.poemai_md_excludes);
                excludes
            },
            assistant: overlay.assistant.or(self.assistant),
            assistant_name: overlay
                .assistant_name
                .clone()
                .or_else(|| self.assistant_name.clone()),
            allowed_channel_plugins: overlay
                .allowed_channel_plugins
                .clone()
                .or_else(|| self.allowed_channel_plugins.clone()),
            default_view: overlay
                .default_view
                .clone()
                .or_else(|| self.default_view.clone()),
            task_complete_notif_enabled: overlay
                .task_complete_notif_enabled
                .or(self.task_complete_notif_enabled),
            input_needed_notif_enabled: overlay
                .input_needed_notif_enabled
                .or(self.input_needed_notif_enabled),
            agent_push_notif_enabled: overlay
                .agent_push_notif_enabled
                .or(self.agent_push_notif_enabled),
            auto_compact_enabled: overlay.auto_compact_enabled.or(self.auto_compact_enabled),
            file_checkpointing_enabled: overlay
                .file_checkpointing_enabled
                .or(self.file_checkpointing_enabled),
            terminal_progress_bar_enabled: overlay
                .terminal_progress_bar_enabled
                .or(self.terminal_progress_bar_enabled),
            todo_feature_enabled: overlay.todo_feature_enabled.or(self.todo_feature_enabled),
            show_turn_duration: overlay.show_turn_duration.or(self.show_turn_duration),
            cleanup_period_days: overlay.cleanup_period_days.or(self.cleanup_period_days),
            skip_web_fetch_preflight: overlay
                .skip_web_fetch_preflight
                .or(self.skip_web_fetch_preflight),
            allow_managed_permission_rules_only: overlay
                .allow_managed_permission_rules_only
                .or(self.allow_managed_permission_rules_only),
            allow_managed_mcp_servers_only: overlay
                .allow_managed_mcp_servers_only
                .or(self.allow_managed_mcp_servers_only),
            strict_plugin_only_customization: overlay
                .strict_plugin_only_customization
                .clone()
                .or_else(|| self.strict_plugin_only_customization.clone()),
            has_completed_onboarding: self.has_completed_onboarding
                || overlay.has_completed_onboarding,
            has_acknowledged_cost_threshold: self.has_acknowledged_cost_threshold
                || overlay.has_acknowledged_cost_threshold,
            idle_return_dismissed: self.idle_return_dismissed || overlay.idle_return_dismissed,
            diff_tool: if overlay.diff_tool.trim().is_empty() {
                self.diff_tool.clone()
            } else {
                overlay.diff_tool.clone()
            },
            plans_directory: overlay
                .plans_directory
                .clone()
                .or_else(|| self.plans_directory.clone()),
            auto_connect_ide: overlay.auto_connect_ide.or(self.auto_connect_ide),
            auto_install_ide_extension: overlay
                .auto_install_ide_extension
                .or(self.auto_install_ide_extension),
            has_ide_auto_connect_dialog_been_shown: self.has_ide_auto_connect_dialog_been_shown
                || overlay.has_ide_auto_connect_dialog_been_shown,
            has_ide_onboarding_been_shown: {
                let mut shown = self.has_ide_onboarding_been_shown.clone();
                shown.extend(overlay.has_ide_onboarding_been_shown.clone());
                shown
            },
            disable_auto_mode: overlay
                .disable_auto_mode
                .clone()
                .or_else(|| self.disable_auto_mode.clone()),
            skip_dangerous_mode_permission_prompt: overlay
                .skip_dangerous_mode_permission_prompt
                .or(self.skip_dangerous_mode_permission_prompt),
            skip_auto_permission_prompt: overlay
                .skip_auto_permission_prompt
                .or(self.skip_auto_permission_prompt),
            use_auto_mode_during_plan: overlay
                .use_auto_mode_during_plan
                .or(self.use_auto_mode_during_plan),
            auto_mode: merge_optional_auto_mode(&self.auto_mode, &overlay.auto_mode),
            permission_mode: if overlay.permission_mode.trim().is_empty() {
                self.permission_mode.clone()
            } else {
                overlay.permission_mode.clone()
            },
            ui_mode: if overlay.ui_mode.trim().is_empty() {
                self.ui_mode.clone()
            } else {
                overlay.ui_mode.clone()
            },
            legacy_extra: {
                let mut extra = self.legacy_extra.clone();
                if overlay.memory.auto_memory_directory.is_some() {
                    extra.remove("__poemMemoryDirectoryCleared");
                }
                merge_json_maps_like_ts(&mut extra, &overlay.legacy_extra);
                let mut clears = api_clears(&self.legacy_extra);
                clears.retain(|field| !api_field_is_set(&overlay.api, field));
                clears.extend(api_clears(&overlay.legacy_extra));
                if clears.is_empty() {
                    extra.remove(API_CLEARS);
                } else {
                    extra.insert(API_CLEARS.into(), serde_json::json!(clears));
                }

                extra
            },
        }
    }
}

const API_CLEARS: &str = "__poemApiExplicitClears";
const API_CLEARABLE_FIELDS: &[&str] = &[
    "temperature",
    "top_p",
    "timeout_ms",
    "retry_count",
    "retry_interval_ms",
    "proxy_url",
    "input_price_per_million",
    "output_price_per_million",
];
fn api_clears(extra: &BTreeMap<String, serde_json::Value>) -> std::collections::BTreeSet<String> {
    extra
        .get(API_CLEARS)
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .filter(|field| API_CLEARABLE_FIELDS.contains(field))
        .map(str::to_string)
        .collect()
}
fn api_field_is_set(api: &ApiConfig, field: &str) -> bool {
    match field {
        "temperature" => api.temperature.is_some(),
        "top_p" => api.top_p.is_some(),
        "timeout_ms" => api.timeout_ms.is_some(),
        "retry_count" => api.retry_count.is_some(),
        "retry_interval_ms" => api.retry_interval_ms.is_some(),
        "proxy_url" => api.proxy_url.is_some(),
        "input_price_per_million" => api.input_price_per_million.is_some(),
        "output_price_per_million" => api.output_price_per_million.is_some(),
        _ => false,
    }
}
fn merge_api_with_clears(
    base: &ApiConfig,
    overlay: &ApiConfig,
    extra: &BTreeMap<String, serde_json::Value>,
) -> ApiConfig {
    let mut api = base.merge(overlay);
    for field in api_clears(extra) {
        match field.as_str() {
            "temperature" => api.temperature = None,
            "top_p" => api.top_p = None,
            "timeout_ms" => api.timeout_ms = None,
            "retry_count" => api.retry_count = None,
            "retry_interval_ms" => api.retry_interval_ms = None,
            "proxy_url" => api.proxy_url = None,
            "input_price_per_million" => api.input_price_per_million = None,
            "output_price_per_million" => api.output_price_per_million = None,
            _ => {}
        }
    }
    api
}

impl Default for ProjectConfig {
    /// 构造默认项目配置。
    fn default() -> Self {
        Self {
            schema_url: None,
            language: DEFAULT_LANGUAGE.to_string(),
            api: ApiConfig::default(),
            memory: MemoryConfig::default(),
            permissions: PermissionsConfig::default(),
            session: SessionConfig::default(),
            mcp_servers: BTreeMap::new(),
            enable_all_project_mcp_servers: None,
            disabled_mcpjson_servers: Vec::new(),
            allowed_mcp_servers: Vec::new(),
            denied_mcp_servers: Vec::new(),
            env: BTreeMap::new(),
            enabled_plugins: Vec::new(),
            enabled_plugins_raw: BTreeMap::new(),
            ssh_configs: Vec::new(),
            extra_known_marketplaces: BTreeMap::new(),
            strict_known_marketplaces: Vec::new(),
            blocked_marketplaces: Vec::new(),
            plugin_configs: BTreeMap::new(),
            agents: BTreeMap::new(),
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
            allowed_http_hook_urls: Vec::new(),
            http_hook_allowed_env_vars: Vec::new(),
            respect_gitignore: None,
            attribution: None,
            include_co_authored_by: None,
            include_git_instructions: None,
            available_models: None,
            model_overrides: BTreeMap::new(),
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
            company_announcements: Vec::new(),
            auto_updates_channel: None,
            disable_deep_link_registration: None,
            poemai_md_excludes: Vec::new(),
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
            diff_tool: "auto".to_string(),
            plans_directory: None,
            auto_connect_ide: None,
            auto_install_ide_extension: None,
            has_ide_auto_connect_dialog_been_shown: false,
            has_ide_onboarding_been_shown: BTreeMap::new(),
            disable_auto_mode: None,
            skip_dangerous_mode_permission_prompt: None,
            skip_auto_permission_prompt: None,
            use_auto_mode_during_plan: None,
            auto_mode: None,
            permission_mode: "ask".to_string(),
            ui_mode: "tui".to_string(),
            legacy_extra: BTreeMap::new(),
        }
    }
}

/// 环境变量配置。
///
/// 该结构保存从环境变量提取出的项目兼容配置。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EnvConfig {
    /// API key。
    pub api_key: Option<String>,
    /// API base URL。
    pub base_url: Option<String>,
    /// API provider 名称。
    pub provider: Option<String>,
    /// 模型名称。
    pub model: Option<String>,
    /// 采样温度。
    pub temperature: Option<f64>,
    /// top-p 采样参数。
    pub top_p: Option<f64>,
    /// 超时时间，单位毫秒。
    pub timeout_ms: Option<u64>,
    /// 权限模式。
    pub permission_mode: Option<String>,
    /// UI 模式。
    pub ui_mode: Option<String>,
    /// 代理地址。
    pub proxy_url: Option<String>,
    /// 是否禁用 auto memory。
    pub disable_auto_memory: Option<bool>,
    /// auto memory 目录覆盖。
    pub auto_memory_directory: Option<PathBuf>,
    /// 是否启用 team memory。
    pub team_memory_enabled: Option<bool>,
    /// team memory 目录覆盖。
    pub team_memory_directory: Option<PathBuf>,
    /// 是否启用 TS `--bare` / `POEM_CODE_SIMPLE` 简化模式。
    pub simple_mode: bool,
    /// 原始环境变量 map，用于分层前缀匹配。
    pub raw_map: std::collections::BTreeMap<String, String>,
}

impl EnvConfig {
    /// 从环境变量映射提取配置。
    ///
    /// `values` 是环境变量快照；返回值只包含 PoemAI 关心的字段。
    pub fn from_map(values: &std::collections::BTreeMap<String, String>) -> Self {
        let api_key = values
            .get("POEMAI_API_KEY")
            .cloned()
            .or_else(|| values.get("ANTHROPIC_API_KEY").cloned())
            .or_else(|| values.get("ANTHROPIC_AUTH_TOKEN").cloned());
        let base_url = values
            .get("POEMAI_BASE_URL")
            .cloned()
            .or_else(|| values.get("ANTHROPIC_BASE_URL").cloned())
            .or_else(|| {
                if api_key.is_some() {
                    Some("https://api.anthropic.com".to_string())
                } else {
                    None
                }
            });
        let timeout_ms = values
            .get("POEMAI_TIMEOUT")
            .or_else(|| values.get("API_TIMEOUT_MS"))
            .and_then(|v| v.parse().ok());
        Self {
            api_key,
            base_url,
            provider: values.get("POEMAI_PROVIDER").cloned(),
            model: values.get("POEMAI_MODEL").cloned(),
            temperature: values
                .get("POEMAI_TEMPERATURE")
                .and_then(|v| v.parse().ok()),
            top_p: values.get("POEMAI_TOP_P").and_then(|v| v.parse().ok()),
            timeout_ms,
            permission_mode: values.get("POEMAI_PERMISSION_MODE").cloned(),
            ui_mode: values.get("POEMAI_UI_MODE").cloned(),
            proxy_url: values
                .get("POEMAI_PROXY")
                .cloned()
                .or_else(|| values.get("HTTPS_PROXY").cloned()),
            disable_auto_memory: values
                .get("POEM_CODE_DISABLE_AUTO_MEMORY")
                .or_else(|| values.get("POEMAI_DISABLE_AUTO_MEMORY"))
                .and_then(|value| parse_env_bool(value)),
            auto_memory_directory: values
                .get("POEM_COWORK_MEMORY_PATH_OVERRIDE")
                .or_else(|| values.get("POEM_CODE_REMOTE_MEMORY_DIR"))
                .or_else(|| values.get("POEMAI_AUTO_MEMORY_DIR"))
                .filter(|value| !value.trim().is_empty())
                .map(PathBuf::from),
            team_memory_enabled: values
                .get("POEMAI_TEAM_MEMORY")
                .or_else(|| values.get("POEM_CODE_TEAM_MEMORY"))
                .and_then(|value| parse_env_bool(value)),
            team_memory_directory: values
                .get("POEMAI_TEAM_MEMORY_DIR")
                .or_else(|| values.get("POEM_CODE_TEAM_MEMORY_DIR"))
                .filter(|value| !value.trim().is_empty())
                .map(PathBuf::from),
            simple_mode: values
                .get("POEM_CODE_SIMPLE")
                .and_then(|value| parse_env_bool(value))
                .unwrap_or(false),
            raw_map: values.clone(),
        }
    }

    /// 转换为项目配置覆盖层。
    pub fn to_project_overlay(&self) -> ProjectConfig {
        let mut config = ProjectConfig {
            schema_url: None,
            language: String::new(),
            api: ApiConfig {
                format: String::new(),
                provider: self.provider.clone(),
                base_url: self.base_url.clone(),
                api_key: self.api_key.clone(),
                model: self.model.clone(),
                max_tokens: None,
                context_window: None,
                temperature: self.temperature,
                top_p: self.top_p,
                timeout_ms: self.timeout_ms,
                retry_count: None,
                retry_interval_ms: None,
                proxy_url: self.proxy_url.clone(),
                input_price_per_million: None,
                output_price_per_million: None,
            },
            memory: MemoryConfig {
                auto_memory_enabled: self.disable_auto_memory.map(|disabled| !disabled),
                auto_memory_directory: self.auto_memory_directory.clone(),
                auto_dream_enabled: None,
                team_memory_enabled: self.team_memory_enabled.unwrap_or(false),
                team_memory_directory: self.team_memory_directory.clone(),
            },
            permissions: PermissionsConfig::default(),
            session: SessionConfig::default(),
            mcp_servers: BTreeMap::new(),
            enable_all_project_mcp_servers: None,
            disabled_mcpjson_servers: Vec::new(),
            allowed_mcp_servers: Vec::new(),
            denied_mcp_servers: Vec::new(),
            env: BTreeMap::new(),
            enabled_plugins: Vec::new(),
            enabled_plugins_raw: BTreeMap::new(),
            ssh_configs: Vec::new(),
            extra_known_marketplaces: BTreeMap::new(),
            strict_known_marketplaces: Vec::new(),
            blocked_marketplaces: Vec::new(),
            plugin_configs: BTreeMap::new(),
            agents: BTreeMap::new(),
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
            allowed_http_hook_urls: Vec::new(),
            http_hook_allowed_env_vars: Vec::new(),
            respect_gitignore: None,
            attribution: None,
            include_co_authored_by: None,
            include_git_instructions: None,
            available_models: None,
            model_overrides: BTreeMap::new(),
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
            company_announcements: Vec::new(),
            auto_updates_channel: None,
            disable_deep_link_registration: None,
            poemai_md_excludes: Vec::new(),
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
            plans_directory: None,
            auto_connect_ide: None,
            auto_install_ide_extension: None,
            has_ide_auto_connect_dialog_been_shown: false,
            has_ide_onboarding_been_shown: BTreeMap::new(),
            disable_auto_mode: None,
            skip_dangerous_mode_permission_prompt: None,
            skip_auto_permission_prompt: None,
            use_auto_mode_during_plan: None,
            auto_mode: None,
            permission_mode: self.permission_mode.clone().unwrap_or_default(),
            ui_mode: self.ui_mode.clone().unwrap_or_default(),
            legacy_extra: BTreeMap::new(),
        };
        if config.api.format.is_empty() {
            config.api.format = String::new();
        }
        config
    }
}

/// CLI 配置覆盖。
///
/// 该结构保存 CLI 参数中影响运行时的配置字段。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ConfigOverrides {
    /// 模型名称。
    pub model: Option<String>,
    /// API base URL。
    pub base_url: Option<String>,
    /// API key。
    pub api_key: Option<String>,
    /// API provider 名称。
    pub provider: Option<String>,
    /// 采样温度。
    pub temperature: Option<f64>,
    /// top-p 采样参数。
    pub top_p: Option<f64>,
    /// 权限模式。
    pub permission_mode: Option<String>,
    /// UI 模式。
    pub ui_mode: Option<String>,
    /// CLI `--allowedTools` / `--allowed-tools` 权限允许规则。
    pub allowed_tools: Vec<String>,
    /// CLI `--disallowedTools` / `--disallowed-tools` 权限拒绝规则。
    pub disallowed_tools: Vec<String>,
    /// CLI `--add-dir` 附加允许工作目录。
    pub additional_directories: Vec<String>,
    /// CLI `--output-format` 输出格式。
    pub output_format: Option<String>,
    /// CLI `--input-format` 输入格式。
    pub input_format: Option<String>,
    /// CLI `--json-schema` 结构化输出 schema。
    pub json_schema: Option<serde_json::Value>,
    /// CLI `--system-prompt` / `--system-prompt-file` 覆盖 system prompt。
    pub system_prompt: Option<String>,
    /// CLI `--append-system-prompt` / `--append-system-prompt-file` 追加 system prompt。
    pub append_system_prompt: Option<String>,
    /// CLI `--mcp-config` 动态 MCP server 覆盖。
    pub mcp_servers: BTreeMap<String, McpServerConfig>,
    /// 是否只使用 CLI `--mcp-config` 中的 MCP server。
    pub strict_mcp_config: bool,
    /// CLI `--settings <file-or-json>` 显式 settings 覆盖。
    pub flag_settings: Option<ProjectConfig>,
    /// CLI `--settings <file>` 读取到的文件路径；inline JSON 不写入这里。
    pub flag_settings_path: Option<PathBuf>,
    /// Managed settings / policy 覆盖。
    ///
    /// 该层由宿主注入，不从 CLI 参数解析；loader 会在普通 settings、环境变量和
    /// root flags 之后合并，确保策略字段不可被用户可编辑来源覆盖。
    pub managed_settings: Option<ProjectConfig>,
    /// CLI `--setting-sources <sources>` 允许加载的可编辑 settings 来源。
    ///
    /// 对齐 TS root commander：flag/policy settings 不受该列表限制，只有
    /// user/project/local settings 由该 flag 过滤。
    pub setting_sources: Option<Vec<SettingSource>>,
    /// 是否信任项目级 settings 授予的权限。
    ///
    /// `None`（默认）表示按用户级信任存储
    /// （[`crate::workspace_trust`]）判断；`Some(true)` 强制信任（非交互脚本、
    /// 测试或宿主已完成信任确认）；`Some(false)` 强制不信任。
    ///
    /// 未信任时，项目级 settings 只能收紧权限：`permissions.allow`、
    /// `additionalDirectories`、提权型 `permissionMode` 与“自动批准项目
    /// MCP server”都会被丢弃。
    pub trust_project_settings: Option<bool>,
}

impl ConfigOverrides {
    /// 从 CLI 参数提取配置覆盖。
    pub fn from_cli_args<'a, I>(args: I) -> Self
    where
        I: IntoIterator<Item = &'a str>,
    {
        Self::try_from_cli_args(args).unwrap_or_default()
    }

    /// 从 CLI 参数提取配置覆盖，并返回动态配置解析错误。
    pub fn try_from_cli_args<'a, I>(args: I) -> Result<Self, ConfigError>
    where
        I: IntoIterator<Item = &'a str>,
    {
        let values: Vec<&str> = args.into_iter().collect();
        let (flag_settings, flag_settings_path) =
            parse_cli_settings_config(read_flag_value(&values, "--settings"))?;
        let setting_sources = parse_setting_sources_flag(read_setting_sources_flag(&values))?;
        let (system_prompt, append_system_prompt) = parse_cli_system_prompt_flags(&values)?;
        Ok(Self {
            model: read_flag_value(&values, "--model"),
            base_url: read_flag_value(&values, "--base-url"),
            api_key: read_flag_value(&values, "--api-key"),
            provider: read_flag_value(&values, "--provider"),
            temperature: read_flag_value(&values, "--temperature").and_then(|v| v.parse().ok()),
            top_p: read_flag_value(&values, "--top-p").and_then(|v| v.parse().ok()),
            permission_mode: read_flag_value(&values, "--permission-mode"),
            ui_mode: read_flag_value(&values, "--ui-mode"),
            allowed_tools: parse_cli_tool_list(read_flag_values_for_flags(
                &values,
                &["--allowedTools", "--allowed-tools"],
            )),
            disallowed_tools: parse_cli_tool_list(read_flag_values_for_flags(
                &values,
                &["--disallowedTools", "--disallowed-tools"],
            )),
            additional_directories: read_flag_values(&values, "--add-dir"),
            output_format: read_flag_value(&values, "--output-format"),
            input_format: read_flag_value(&values, "--input-format"),
            json_schema: parse_cli_json_schema(read_flag_value(&values, "--json-schema"))?,
            system_prompt,
            append_system_prompt,
            mcp_servers: parse_cli_mcp_configs(read_flag_values(&values, "--mcp-config"))?,
            strict_mcp_config: has_flag(&values, "--strict-mcp-config"),
            flag_settings,
            flag_settings_path,
            managed_settings: None,
            setting_sources,
            trust_project_settings: None,
        })
    }

    /// 转换为项目配置覆盖层。
    pub fn to_project_overlay(&self) -> ProjectConfig {
        ProjectConfig {
            schema_url: None,
            language: String::new(),
            api: ApiConfig {
                format: String::new(),
                provider: self.provider.clone(),
                base_url: self.base_url.clone(),
                api_key: self.api_key.clone(),
                model: self.model.clone(),
                max_tokens: None,
                context_window: None,
                temperature: self.temperature,
                top_p: self.top_p,
                timeout_ms: None,
                retry_count: None,
                retry_interval_ms: None,
                proxy_url: None,
                input_price_per_million: None,
                output_price_per_million: None,
            },
            memory: MemoryConfig::default(),
            permissions: PermissionsConfig {
                allow: self.allowed_tools.clone(),
                deny: self.disallowed_tools.clone(),
                ask: Vec::new(),
                response_timeout_secs: None,
                additional_directories: self.additional_directories.clone(),
                disable_bypass_permissions_mode: None,
                disable_auto_mode: None,
            },
            session: SessionConfig {
                output_format: self.output_format.clone(),
                input_format: self.input_format.clone(),
                json_schema: self.json_schema.clone(),
                system_prompt: self.system_prompt.clone(),
                append_system_prompt: self.append_system_prompt.clone(),
            },
            mcp_servers: self.mcp_servers.clone(),
            enable_all_project_mcp_servers: None,
            disabled_mcpjson_servers: Vec::new(),
            allowed_mcp_servers: Vec::new(),
            denied_mcp_servers: Vec::new(),
            env: BTreeMap::new(),
            enabled_plugins: Vec::new(),
            enabled_plugins_raw: BTreeMap::new(),
            ssh_configs: Vec::new(),
            extra_known_marketplaces: BTreeMap::new(),
            strict_known_marketplaces: Vec::new(),
            blocked_marketplaces: Vec::new(),
            plugin_configs: BTreeMap::new(),
            agents: BTreeMap::new(),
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
            allowed_http_hook_urls: Vec::new(),
            http_hook_allowed_env_vars: Vec::new(),
            respect_gitignore: None,
            attribution: None,
            include_co_authored_by: None,
            include_git_instructions: None,
            available_models: None,
            model_overrides: BTreeMap::new(),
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
            company_announcements: Vec::new(),
            auto_updates_channel: None,
            disable_deep_link_registration: None,
            poemai_md_excludes: Vec::new(),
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
            plans_directory: None,
            auto_connect_ide: None,
            auto_install_ide_extension: None,
            has_ide_auto_connect_dialog_been_shown: false,
            has_ide_onboarding_been_shown: BTreeMap::new(),
            disable_auto_mode: None,
            skip_dangerous_mode_permission_prompt: None,
            skip_auto_permission_prompt: None,
            use_auto_mode_during_plan: None,
            auto_mode: None,
            permission_mode: self.permission_mode.clone().unwrap_or_default(),
            ui_mode: self.ui_mode.clone().unwrap_or_default(),
            legacy_extra: BTreeMap::new(),
        }
    }
}

/// 可由 `--setting-sources` 过滤的 settings 来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingSource {
    /// 用户全局 settings。
    User,
    /// 项目共享 settings。
    Project,
    /// 项目本地 settings。
    Local,
}

impl SettingSource {
    /// 返回该 source 是否被 CLI 过滤列表允许。
    pub fn is_allowed(source_filter: Option<&[SettingSource]>, source: SettingSource) -> bool {
        source_filter
            .map(|sources| sources.contains(&source))
            .unwrap_or(true)
    }
}

/// 已解析 settings 的完整来源。
///
/// TS 运行时的权限规则不是从合并后的 settings 反推来源，而是按
/// user/project/local/flag/policy source 分别读取。这里保留 source 身份，供
/// 权限上下文和展示层按旧版语义标记规则来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedSettingSourceKind {
    /// 用户全局 settings。
    UserSettings,
    /// 项目共享 settings。
    ProjectSettings,
    /// 项目本地 settings。
    LocalSettings,
    /// CLI `--settings` settings。
    FlagSettings,
    /// 托管策略 settings。
    PolicySettings,
}

impl ResolvedSettingSourceKind {
    /// 旧 TS source 字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UserSettings => "userSettings",
            Self::ProjectSettings => "projectSettings",
            Self::LocalSettings => "localSettings",
            Self::FlagSettings => "flagSettings",
            Self::PolicySettings => "policySettings",
        }
    }

    /// 是否属于 TS auto-mode prompt 逻辑信任的 settings source。
    ///
    /// `projectSettings` 被故意排除，避免项目仓库配置绕过权限提示或注入
    /// auto-mode 分类器规则。
    pub fn is_trusted_for_auto_mode(self) -> bool {
        matches!(
            self,
            Self::UserSettings | Self::LocalSettings | Self::FlagSettings | Self::PolicySettings
        )
    }
}

/// 单个 settings source 解析得到的 overlay。
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedSettingsSource {
    /// settings source。
    pub source: ResolvedSettingSourceKind,
    /// 该 source 解析出的配置 overlay。
    pub config: ProjectConfig,
    /// 文件路径；inline flag 或宿主注入的 policy 没有路径。
    pub path: Option<PathBuf>,
}

impl ResolvedSettingsSource {
    /// 构造已解析 settings source。
    pub fn new(
        source: ResolvedSettingSourceKind,
        config: ProjectConfig,
        path: Option<PathBuf>,
    ) -> Self {
        Self {
            source,
            config,
            path,
        }
    }
}

/// 从旧配置 JSON 中解析 memory 相关字段。
fn parse_memory_config(value: &serde_json::Value) -> MemoryConfig {
    let memory_object = value.get("memory");
    MemoryConfig {
        auto_memory_enabled: value
            .get("autoMemoryEnabled")
            .and_then(|item| item.as_bool())
            .or_else(|| {
                memory_object
                    .and_then(|memory| memory.get("autoMemoryEnabled"))
                    .and_then(|item| item.as_bool())
            }),
        auto_memory_directory: value
            .get("autoMemoryDirectory")
            .and_then(|item| item.as_str())
            .or_else(|| {
                memory_object
                    .and_then(|memory| memory.get("autoMemoryDirectory"))
                    .and_then(|item| item.as_str())
            })
            .filter(|item| !item.trim().is_empty())
            .map(PathBuf::from),
        auto_dream_enabled: value
            .get("autoDreamEnabled")
            .and_then(|item| item.as_bool())
            .or_else(|| {
                memory_object
                    .and_then(|memory| memory.get("autoDreamEnabled"))
                    .and_then(|item| item.as_bool())
            }),
        team_memory_enabled: value
            .get("teamMemoryEnabled")
            .and_then(|item| item.as_bool())
            .or_else(|| {
                memory_object
                    .and_then(|memory| memory.get("teamMemoryEnabled"))
                    .and_then(|item| item.as_bool())
            })
            .unwrap_or(false),
        team_memory_directory: value
            .get("teamMemoryDirectory")
            .and_then(|item| item.as_str())
            .or_else(|| {
                memory_object
                    .and_then(|memory| memory.get("teamMemoryDirectory"))
                    .and_then(|item| item.as_str())
            })
            .filter(|item| !item.trim().is_empty())
            .map(PathBuf::from),
    }
}

/// 从旧配置 JSON 中解析权限规则字段。
fn parse_permissions_config(value: &serde_json::Value) -> PermissionsConfig {
    let permissions = value.get("permissions");
    let mut allow = parse_legacy_string_array_field(value.get("allowedTools"));
    let mut deny = parse_legacy_string_array_field(value.get("disallowedTools"));
    append_permission_rules(
        &mut allow,
        &parse_legacy_string_array_field(permissions.and_then(|item| item.get("allow"))),
    );
    append_permission_rules(
        &mut allow,
        &parse_legacy_string_array_field(permissions.and_then(|item| item.get("allowedTools"))),
    );
    append_permission_rules(
        &mut deny,
        &parse_legacy_string_array_field(permissions.and_then(|item| item.get("deny"))),
    );
    append_permission_rules(
        &mut deny,
        &parse_legacy_string_array_field(permissions.and_then(|item| item.get("deniedTools"))),
    );
    append_permission_rules(
        &mut deny,
        &parse_legacy_string_array_field(permissions.and_then(|item| item.get("disallowedTools"))),
    );
    PermissionsConfig {
        allow,
        deny,
        ask: parse_legacy_string_array_field(permissions.and_then(|item| item.get("ask"))),
        response_timeout_secs: permissions
            .and_then(|item| {
                item.get("response_timeout_secs")
                    .or_else(|| item.get("responseTimeoutSecs"))
                    .or_else(|| item.get("permissionResponseTimeoutSecs"))
            })
            .and_then(|item| item.as_u64())
            .filter(|value| *value > 0),
        additional_directories: parse_legacy_string_array_field(
            permissions.and_then(|item| item.get("additionalDirectories")),
        ),
        disable_bypass_permissions_mode: permissions
            .and_then(|item| item.get("disableBypassPermissionsMode"))
            .and_then(|item| item.as_str())
            .filter(|item| !item.trim().is_empty())
            .map(ToString::to_string),
        disable_auto_mode: permissions
            .and_then(|item| item.get("disableAutoMode"))
            .and_then(|item| item.as_str())
            .filter(|item| !item.trim().is_empty())
            .map(ToString::to_string),
    }
}

/// 从旧配置 JSON 中解析非交互会话格式字段。
fn parse_session_config(value: &serde_json::Value) -> Result<SessionConfig, ConfigError> {
    let session = value.get("session");
    let output_format = value
        .get("outputFormat")
        .and_then(|item| item.as_str())
        .or_else(|| {
            session
                .and_then(|item| item.get("outputFormat"))
                .and_then(|item| item.as_str())
        })
        .filter(|item| !item.trim().is_empty())
        .map(ToString::to_string);
    let input_format = value
        .get("inputFormat")
        .and_then(|item| item.as_str())
        .or_else(|| {
            session
                .and_then(|item| item.get("inputFormat"))
                .and_then(|item| item.as_str())
        })
        .filter(|item| !item.trim().is_empty())
        .map(ToString::to_string);
    let json_schema = value
        .get("jsonSchema")
        .or_else(|| session.and_then(|item| item.get("jsonSchema")))
        .cloned()
        .map(validate_json_schema_value)
        .transpose()?;
    Ok(SessionConfig {
        output_format,
        input_format,
        json_schema,
        system_prompt: value
            .get("systemPrompt")
            .and_then(|item| item.as_str())
            .or_else(|| {
                session
                    .and_then(|item| item.get("systemPrompt"))
                    .and_then(|item| item.as_str())
            })
            .filter(|item| !item.trim().is_empty())
            .map(ToString::to_string),
        append_system_prompt: value
            .get("appendSystemPrompt")
            .and_then(|item| item.as_str())
            .or_else(|| {
                session
                    .and_then(|item| item.get("appendSystemPrompt"))
                    .and_then(|item| item.as_str())
            })
            .filter(|item| !item.trim().is_empty())
            .map(ToString::to_string),
    })
}

/// 从旧配置 JSON 中解析 MCP server 配置。
fn parse_mcp_servers_config(
    value: &serde_json::Value,
) -> Result<BTreeMap<String, McpServerConfig>, ConfigError> {
    let Some(servers_value) = value.get("mcpServers") else {
        return Ok(BTreeMap::new());
    };
    let Some(servers_object) = servers_value.as_object() else {
        return Err(ConfigError::InvalidField {
            field: "mcpServers".to_string(),
            reason: t("config.mustBeObject").to_string(),
        });
    };
    let mut servers = BTreeMap::new();
    for (name, server_value) in servers_object {
        if name.trim().is_empty() {
            return Err(ConfigError::InvalidField {
                field: "mcpServers".to_string(),
                reason: t("config.serverNameCannotBeEmpty").to_string(),
            });
        }
        let server =
            serde_json::from_value::<McpServerConfig>(server_value.clone()).map_err(|error| {
                ConfigError::InvalidField {
                    field: format!("mcpServers.{name}"),
                    reason: error.to_string(),
                }
            })?;
        servers.insert(name.clone(), server);
    }
    Ok(servers)
}

/// 解析字符串数组字段。
fn parse_string_array_field(value: Option<&serde_json::Value>) -> Vec<String> {
    value
        .and_then(|item| item.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str())
                .filter(|item| !item.trim().is_empty())
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// 解析字符串 map 字段。
fn parse_string_map_field(value: Option<&serde_json::Value>) -> BTreeMap<String, String> {
    value
        .and_then(|item| item.as_object())
        .map(|items| {
            items
                .iter()
                .filter_map(|(key, value)| {
                    value
                        .as_str()
                        .filter(|item| !item.trim().is_empty())
                        .map(|item| (key.clone(), item.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 解析 TS `EnvironmentVariablesSchema = z.record(z.string(), z.coerce.string())`。
fn parse_env_map_field(value: Option<&serde_json::Value>) -> BTreeMap<String, String> {
    value
        .and_then(|item| item.as_object())
        .map(|items| {
            items
                .iter()
                .filter_map(|(key, value)| {
                    if key.trim().is_empty() {
                        return None;
                    }
                    coerce_env_value_to_string(value).map(|value| (key.clone(), value))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn coerce_env_value_to_string(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(value) => Some(value.clone()),
        serde_json::Value::Bool(value) => Some(value.to_string()),
        serde_json::Value::Number(value) => Some(value.to_string()),
        serde_json::Value::Null => Some("null".to_string()),
        serde_json::Value::Array(_) | serde_json::Value::Object(_) => None,
    }
}

/// 解析 JSON object 字段，保留每个键对应的原始 JSON value。
fn parse_json_object_field(
    value: Option<&serde_json::Value>,
) -> BTreeMap<String, serde_json::Value> {
    value
        .and_then(|item| item.as_object())
        .map(|items| {
            items
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default()
}

fn parse_allowed_channel_plugins_field(
    value: Option<&serde_json::Value>,
) -> Option<Vec<ChannelPluginAllowlistEntry>> {
    let items = value?.as_array()?;
    Some(
        items
            .iter()
            .filter_map(|item| {
                let object = item.as_object()?;
                let marketplace = object
                    .get("marketplace")
                    .and_then(|value| value.as_str())
                    .filter(|value| !value.trim().is_empty())?;
                let plugin = object
                    .get("plugin")
                    .and_then(|value| value.as_str())
                    .filter(|value| !value.trim().is_empty())?;
                Some(ChannelPluginAllowlistEntry {
                    marketplace: marketplace.to_string(),
                    plugin: plugin.to_string(),
                })
            })
            .collect(),
    )
}

fn parse_xaa_idp_config(value: Option<&serde_json::Value>) -> Option<XaaIdpConfig> {
    let object = value?.as_object()?;
    let issuer = object
        .get("issuer")
        .and_then(|value| value.as_str())
        .filter(|value| is_valid_settings_url(value))?
        .to_string();
    let client_id = object
        .get("clientId")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())?
        .to_string();
    let callback_port = object
        .get("callbackPort")
        .and_then(|value| value.as_u64())
        .filter(|value| (1..=u16::MAX as u64).contains(value))
        .map(|value| value as u16);

    Some(XaaIdpConfig {
        issuer,
        client_id,
        callback_port,
    })
}

fn parse_sandbox_config(value: Option<&serde_json::Value>) -> Option<serde_json::Value> {
    let object = value?.as_object()?;
    sandbox_config_known_fields_are_valid(object).then(|| serde_json::Value::Object(object.clone()))
}

fn parse_hooks_config(value: Option<&serde_json::Value>) -> Option<serde_json::Value> {
    let object = value?.as_object()?;
    hooks_config_is_valid(object).then(|| serde_json::Value::Object(object.clone()))
}

fn hooks_config_is_valid(object: &serde_json::Map<String, serde_json::Value>) -> bool {
    object.iter().all(|(event, matchers)| {
        is_known_hook_event(event)
            && matchers.as_array().is_some_and(|items| {
                items
                    .iter()
                    .all(|matcher| hook_matcher_config_is_valid(event, matcher))
            })
    })
}

fn is_known_hook_event(event: &str) -> bool {
    matches!(
        event,
        "PreToolUse"
            | "PostToolUse"
            | "PostToolUseFailure"
            | "Notification"
            | "UserPromptSubmit"
            | "SessionStart"
            | "SessionEnd"
            | "Stop"
            | "StopFailure"
            | "SubagentStart"
            | "SubagentStop"
            | "PreCompact"
            | "PostCompact"
            | "PermissionRequest"
            | "PermissionDenied"
            | "Setup"
            | "TeammateIdle"
            | "TaskCreated"
            | "TaskCompleted"
            | "Elicitation"
            | "ElicitationResult"
            | "ConfigChange"
            | "WorktreeCreate"
            | "WorktreeRemove"
            | "InstructionsLoaded"
            | "CwdChanged"
            | "FileChanged"
    )
}

fn hook_matcher_config_is_valid(event: &str, value: &serde_json::Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    if object
        .get("matcher")
        .is_some_and(|value| value.as_str().is_none())
    {
        return false;
    }
    object
        .get("hooks")
        .and_then(|value| value.as_array())
        .is_some_and(|hooks| {
            hooks
                .iter()
                .all(|hook| hook_command_config_is_valid(event, hook))
        })
}

fn hook_command_config_is_valid(event: &str, value: &serde_json::Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    if object
        .get("if")
        .is_some_and(|value| value.as_str().is_none())
    {
        return false;
    }
    if object
        .get("timeout")
        .is_some_and(|value| !positive_json_number(value))
    {
        return false;
    }
    if object
        .get("statusMessage")
        .is_some_and(|value| value.as_str().is_none())
    {
        return false;
    }
    if object.get("once").is_some_and(|value| !value.is_boolean()) {
        return false;
    }
    match object.get("type").and_then(|value| value.as_str()) {
        Some("command") => bash_hook_command_config_is_valid(object),
        Some("prompt") | Some("agent") => prompt_like_hook_command_config_is_valid(object),
        Some("http") => http_hook_command_config_is_valid(object),
        Some(_) => false,
        None => legacy_hook_command_config_is_valid(event, object),
    }
}

fn bash_hook_command_config_is_valid(object: &serde_json::Map<String, serde_json::Value>) -> bool {
    object
        .get("command")
        .and_then(|value| value.as_str())
        .is_some_and(|value| !value.trim().is_empty())
        && object
            .get("shell")
            .is_none_or(|value| matches!(value.as_str(), Some("bash" | "powershell")))
        && object.get("async").is_none_or(|value| value.is_boolean())
        && object
            .get("asyncRewake")
            .is_none_or(|value| value.is_boolean())
}

fn prompt_like_hook_command_config_is_valid(
    object: &serde_json::Map<String, serde_json::Value>,
) -> bool {
    object
        .get("prompt")
        .and_then(|value| value.as_str())
        .is_some_and(|value| !value.trim().is_empty())
        && object
            .get("model")
            .is_none_or(|value| value.as_str().is_some())
}

fn http_hook_command_config_is_valid(object: &serde_json::Map<String, serde_json::Value>) -> bool {
    object
        .get("url")
        .and_then(|value| value.as_str())
        .is_some_and(is_valid_settings_url)
        && object
            .get("headers")
            .is_none_or(json_string_record_is_valid)
        && object
            .get("allowedEnvVars")
            .is_none_or(json_string_array_is_valid)
}

fn legacy_hook_command_config_is_valid(
    event: &str,
    object: &serde_json::Map<String, serde_json::Value>,
) -> bool {
    let has_command = object
        .get("command")
        .and_then(|value| value.as_str())
        .is_some_and(|value| !value.trim().is_empty());
    let has_prompt = object
        .get("prompt")
        .and_then(|value| value.as_str())
        .is_some_and(|value| !value.trim().is_empty());
    let has_agent = object
        .get("agent")
        .and_then(|value| value.as_str())
        .is_some();
    let has_http = object
        .get("http")
        .or_else(|| object.get("url"))
        .and_then(|value| value.as_str())
        .is_some_and(is_valid_settings_url);
    let legacy_shape_count = [has_command, has_prompt, has_agent, has_http]
        .into_iter()
        .filter(|value| *value)
        .count();
    legacy_shape_count == 1 && !matches!(event, "")
}

fn positive_json_number(value: &serde_json::Value) -> bool {
    value
        .as_f64()
        .is_some_and(|number| number.is_finite() && number > 0.0)
}

fn sandbox_config_known_fields_are_valid(
    object: &serde_json::Map<String, serde_json::Value>,
) -> bool {
    for key in [
        "enabled",
        "failIfUnavailable",
        "autoAllowBashIfSandboxed",
        "allowUnsandboxedCommands",
        "protectWorkspaceMetadata",
        "enableWeakerNestedSandbox",
        "enableWeakerNetworkIsolation",
    ] {
        if object.get(key).is_some_and(|value| !value.is_boolean()) {
            return false;
        }
    }
    if object
        .get("excludedCommands")
        .is_some_and(|value| !json_string_array_is_valid(value))
    {
        return false;
    }
    if object
        .get("ignoreViolations")
        .is_some_and(|value| !json_string_array_record_is_valid(value))
    {
        return false;
    }
    if object
        .get("network")
        .is_some_and(|value| !sandbox_network_config_is_valid(value))
    {
        return false;
    }
    if object
        .get("filesystem")
        .is_some_and(|value| !sandbox_filesystem_config_is_valid(value))
    {
        return false;
    }
    if object
        .get("ripgrep")
        .is_some_and(|value| !sandbox_ripgrep_config_is_valid(value))
    {
        return false;
    }
    true
}

fn sandbox_network_config_is_valid(value: &serde_json::Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    for key in ["allowedDomains", "allowUnixSockets"] {
        if object
            .get(key)
            .is_some_and(|value| !json_string_array_is_valid(value))
        {
            return false;
        }
    }
    for key in [
        "allowManagedDomainsOnly",
        "allowAllUnixSockets",
        "allowLocalBinding",
    ] {
        if object.get(key).is_some_and(|value| !value.is_boolean()) {
            return false;
        }
    }
    for key in ["httpProxyPort", "socksProxyPort"] {
        if object
            .get(key)
            .is_some_and(|value| value.as_i64().is_none_or(|port| port < 0))
        {
            return false;
        }
    }
    true
}

fn sandbox_filesystem_config_is_valid(value: &serde_json::Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    for key in ["allowWrite", "denyWrite", "denyRead", "allowRead"] {
        if object
            .get(key)
            .is_some_and(|value| !json_string_array_is_valid(value))
        {
            return false;
        }
    }
    !object
        .get("allowManagedReadPathsOnly")
        .is_some_and(|value| !value.is_boolean())
}

fn sandbox_ripgrep_config_is_valid(value: &serde_json::Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    object
        .get("command")
        .and_then(|value| value.as_str())
        .is_some()
        && object.get("args").is_none_or(json_string_array_is_valid)
}

fn json_string_array_record_is_valid(value: &serde_json::Value) -> bool {
    value
        .as_object()
        .is_some_and(|object| object.values().all(json_string_array_is_valid))
}

fn json_string_record_is_valid(value: &serde_json::Value) -> bool {
    value
        .as_object()
        .is_some_and(|object| object.values().all(|item| item.as_str().is_some()))
}

fn json_string_array_is_valid(value: &serde_json::Value) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().all(|item| item.as_str().is_some()))
}

fn is_valid_settings_url(value: &str) -> bool {
    let remainder = value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"));
    let Some(remainder) = remainder else {
        return false;
    };
    let host = remainder.split(['/', '?', '#']).next().unwrap_or_default();
    !host.is_empty() && !host.contains(char::is_whitespace)
}

fn parse_spinner_verbs_config(value: Option<&serde_json::Value>) -> Option<SpinnerVerbsConfig> {
    let object = value?.as_object()?;
    let mode = object
        .get("mode")
        .and_then(|value| value.as_str())
        .filter(|value| matches!(*value, "append" | "replace"))?
        .to_string();
    let verbs = parse_string_array_field(object.get("verbs"));
    Some(SpinnerVerbsConfig { mode, verbs })
}

fn parse_spinner_tips_override_config(
    value: Option<&serde_json::Value>,
) -> Option<SpinnerTipsOverrideConfig> {
    let object = value?.as_object()?;
    let exclude_default = object
        .get("excludeDefault")
        .and_then(|value| value.as_bool());
    let tips = parse_string_array_field(object.get("tips"));
    Some(SpinnerTipsOverrideConfig {
        exclude_default,
        tips,
    })
}

fn parse_file_suggestion_config(value: Option<&serde_json::Value>) -> Option<FileSuggestionConfig> {
    let object = value?.as_object()?;
    let kind = object
        .get("type")
        .and_then(|value| value.as_str())
        .filter(|value| *value == "command")?
        .to_string();
    let command = object
        .get("command")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())?
        .to_string();
    Some(FileSuggestionConfig { kind, command })
}

fn parse_attribution_config(value: Option<&serde_json::Value>) -> Option<AttributionConfig> {
    let object = value?.as_object()?;
    let commit = object
        .get("commit")
        .and_then(|value| value.as_str())
        .map(str::to_string);
    let pr = object
        .get("pr")
        .and_then(|value| value.as_str())
        .map(str::to_string);
    (commit.is_some() || pr.is_some()).then_some(AttributionConfig { commit, pr })
}

fn parse_status_line_config(value: Option<&serde_json::Value>) -> Option<StatusLineConfig> {
    let object = value?.as_object()?;
    let kind = object
        .get("type")
        .and_then(|value| value.as_str())
        .filter(|value| *value == "command")?
        .to_string();
    let command = object
        .get("command")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())?
        .to_string();
    let padding = object.get("padding").and_then(|value| {
        value
            .as_i64()
            .or_else(|| value.as_u64().map(|item| item as i64))
    });
    Some(StatusLineConfig {
        kind,
        command,
        padding,
    })
}

fn parse_mcp_server_policy_entries(value: Option<&serde_json::Value>) -> Vec<McpServerPolicyEntry> {
    value
        .and_then(|item| item.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(parse_mcp_server_policy_entry)
                .collect()
        })
        .unwrap_or_default()
}

fn parse_mcp_server_policy_entry(value: &serde_json::Value) -> Option<McpServerPolicyEntry> {
    let object = value.as_object()?;
    let server_name = object
        .get("serverName")
        .and_then(|value| value.as_str())
        .filter(|name| {
            name.chars()
                .all(|char| char.is_ascii_alphanumeric() || char == '-' || char == '_')
        })
        .map(str::to_string);
    let server_command = object.get("serverCommand").and_then(|value| {
        let items = value.as_array()?;
        if items.is_empty() {
            return None;
        }
        items
            .iter()
            .map(|item| item.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()
    });
    let server_url = object
        .get("serverUrl")
        .and_then(|value| value.as_str())
        .map(str::to_string);
    let defined =
        server_name.is_some() as u8 + server_command.is_some() as u8 + server_url.is_some() as u8;
    (defined == 1).then_some(McpServerPolicyEntry {
        server_name,
        server_command,
        server_url,
    })
}

fn parse_strict_plugin_only_customization(
    value: Option<&serde_json::Value>,
) -> Option<StrictPluginOnlyCustomization> {
    let value = value?;
    if let Some(locked) = value.as_bool() {
        return Some(StrictPluginOnlyCustomization::All(locked));
    }
    let values = value.as_array()?;
    let surfaces = values
        .iter()
        .filter_map(|item| match item.as_str()? {
            "skills" => Some(CustomizationSurface::Skills),
            "agents" => Some(CustomizationSurface::Agents),
            "hooks" => Some(CustomizationSurface::Hooks),
            "mcp" => Some(CustomizationSurface::Mcp),
            _ => None,
        })
        .collect::<Vec<_>>();
    Some(StrictPluginOnlyCustomization::Surfaces(surfaces))
}

/// 解析旧 TS 配置中的字符串数组字段。
///
/// `value` 是配置字段值；旧 `ProjectConfig.allowedTools` 曾经可能被写成 JSON 字符串，
/// 因此这里除原生数组外，还兼容 `"[\"Read\"]"` 这种字符串化数组。
fn parse_legacy_string_array_field(value: Option<&serde_json::Value>) -> Vec<String> {
    match value {
        Some(serde_json::Value::String(source)) => {
            serde_json::from_str::<serde_json::Value>(source)
                .ok()
                .and_then(|parsed| {
                    let parsed_items = parse_string_array_field(Some(&parsed));
                    (!parsed_items.is_empty()).then_some(parsed_items)
                })
                .unwrap_or_default()
        }
        _ => parse_string_array_field(value),
    }
}

fn parse_enabled_plugins_field(
    value: Option<&serde_json::Value>,
) -> (BTreeMap<String, serde_json::Value>, Vec<String>) {
    match value {
        Some(serde_json::Value::Object(object)) => {
            let raw = object
                .iter()
                .filter_map(|(name, enabled)| {
                    if name.trim().is_empty() {
                        return None;
                    }
                    match enabled {
                        serde_json::Value::Bool(_) => Some((name.clone(), enabled.clone())),
                        serde_json::Value::Array(items)
                            if items.iter().all(|item| item.as_str().is_some()) =>
                        {
                            Some((name.clone(), enabled.clone()))
                        }
                        serde_json::Value::Null => Some((name.clone(), serde_json::Value::Null)),
                        _ => None,
                    }
                })
                .collect::<BTreeMap<_, _>>();
            let enabled = derive_enabled_plugins_from_raw(&raw);
            (raw, enabled)
        }
        _ => {
            let enabled = parse_legacy_string_array_field(value);
            let raw = enabled
                .iter()
                .cloned()
                .map(|plugin| (plugin, serde_json::Value::Bool(true)))
                .collect();
            (raw, enabled)
        }
    }
}

fn derive_enabled_plugins_from_raw(raw: &BTreeMap<String, serde_json::Value>) -> Vec<String> {
    raw.iter()
        .filter_map(|(name, enabled)| match enabled {
            serde_json::Value::Bool(true) => Some(name.clone()),
            serde_json::Value::Array(items) if !items.is_empty() => Some(name.clone()),
            _ => None,
        })
        .collect()
}

fn parse_ssh_configs_field(value: Option<&serde_json::Value>) -> Vec<SshConfigEntry> {
    value
        .and_then(|value| value.as_array())
        .map(|items| items.iter().filter_map(parse_ssh_config_entry).collect())
        .unwrap_or_default()
}

fn parse_ssh_config_entry(value: &serde_json::Value) -> Option<SshConfigEntry> {
    let object = value.as_object()?;
    let id = object
        .get("id")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())?
        .to_string();
    let name = object
        .get("name")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())?
        .to_string();
    let ssh_host = object
        .get("sshHost")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())?
        .to_string();
    let ssh_port = object.get("sshPort").and_then(|value| {
        value
            .as_i64()
            .or_else(|| value.as_u64().and_then(|port| i64::try_from(port).ok()))
    });
    let ssh_identity_file = object
        .get("sshIdentityFile")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string);
    let start_directory = object
        .get("startDirectory")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string);

    Some(SshConfigEntry {
        id,
        name,
        ssh_host,
        ssh_port,
        ssh_identity_file,
        start_directory,
    })
}

fn parse_extra_known_marketplaces_field(
    value: Option<&serde_json::Value>,
) -> BTreeMap<String, ExtraKnownMarketplaceEntry> {
    value
        .and_then(|value| value.as_object())
        .map(|object| {
            object
                .iter()
                .filter_map(|(key, value)| {
                    let entry = parse_extra_known_marketplace_entry(value)?;
                    match &entry.source {
                        ConfigMarketplaceSource::Settings { name, .. } if name != key => None,
                        _ => Some((key.clone(), entry)),
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_extra_known_marketplace_entry(
    value: &serde_json::Value,
) -> Option<ExtraKnownMarketplaceEntry> {
    let source = value
        .as_object()
        .and_then(|object| object.get("source"))
        .and_then(parse_marketplace_source)?;
    Some(ExtraKnownMarketplaceEntry { source })
}

fn parse_marketplace_sources_field(
    value: Option<&serde_json::Value>,
) -> Vec<ConfigMarketplaceSource> {
    value
        .and_then(|value| value.as_array())
        .map(|items| items.iter().filter_map(parse_marketplace_source).collect())
        .unwrap_or_default()
}

fn parse_marketplace_source(value: &serde_json::Value) -> Option<ConfigMarketplaceSource> {
    let object = value.as_object()?;
    let source = object.get("source")?.as_str()?;
    match source {
        "url" => Some(ConfigMarketplaceSource::Url {
            url: required_string(object, "url")?,
            headers: parse_string_map_from_object(object.get("headers")),
        }),
        "github" => Some(ConfigMarketplaceSource::GitHub {
            repo: required_string(object, "repo")?,
            reference: optional_string(object, "ref"),
            path: optional_string(object, "path"),
            sparse_paths: parse_string_array_field(object.get("sparsePaths")),
        }),
        "git" => Some(ConfigMarketplaceSource::Git {
            url: required_string(object, "url")?,
            reference: optional_string(object, "ref"),
            path: optional_string(object, "path"),
            sparse_paths: parse_string_array_field(object.get("sparsePaths")),
        }),
        "npm" => Some(ConfigMarketplaceSource::Npm {
            package: required_string(object, "package")?,
        }),
        "file" => Some(ConfigMarketplaceSource::File {
            path: required_string(object, "path")?,
        }),
        "directory" => Some(ConfigMarketplaceSource::Directory {
            path: required_string(object, "path")?,
        }),
        "hostPattern" => Some(ConfigMarketplaceSource::HostPattern {
            host_pattern: required_string(object, "hostPattern")?,
        }),
        "pathPattern" => Some(ConfigMarketplaceSource::PathPattern {
            path_pattern: required_string(object, "pathPattern")?,
        }),
        "settings" => Some(ConfigMarketplaceSource::Settings {
            name: required_string(object, "name")?,
            plugins: object
                .get("plugins")
                .and_then(|plugins| plugins.as_array())
                .map(|plugins| plugins.to_vec())
                .unwrap_or_default(),
            owner: object.get("owner").cloned(),
        }),
        _ => None,
    }
}

fn required_string(
    object: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Option<String> {
    object
        .get(key)
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string)
}

fn optional_string(
    object: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Option<String> {
    object
        .get(key)
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string)
}

fn parse_string_map_from_object(value: Option<&serde_json::Value>) -> BTreeMap<String, String> {
    value
        .and_then(|value| value.as_object())
        .map(|object| {
            object
                .iter()
                .filter_map(|(key, value)| {
                    value.as_str().map(|value| (key.clone(), value.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_plugin_configs_field(value: Option<&serde_json::Value>) -> BTreeMap<String, PluginConfig> {
    let Some(object) = value.and_then(|item| item.as_object()) else {
        return BTreeMap::new();
    };
    object
        .iter()
        .map(|(plugin_id, config)| {
            let mcp_servers = config
                .get("mcpServers")
                .and_then(|mcp_servers| mcp_servers.as_object())
                .map(|mcp_servers| {
                    mcp_servers
                        .iter()
                        .filter_map(|(server_name, server_config)| {
                            let server_config = server_config.as_object()?;
                            let values = server_config
                                .iter()
                                .filter(|&(_key, value)| is_plugin_option_value_like_ts(value))
                                .map(|(key, value)| (key.clone(), value.clone()))
                                .collect::<BTreeMap<_, _>>();
                            Some((server_name.clone(), values))
                        })
                        .collect::<BTreeMap<_, _>>()
                })
                .unwrap_or_default();
            let options = config
                .get("options")
                .and_then(|options| options.as_object())
                .map(|options| {
                    options
                        .iter()
                        .filter(|&(_key, value)| is_plugin_option_value_like_ts(value))
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect::<BTreeMap<_, _>>()
                })
                .unwrap_or_default();
            (
                plugin_id.clone(),
                PluginConfig {
                    mcp_servers,
                    options,
                },
            )
        })
        .collect()
}

fn is_plugin_option_value_like_ts(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::String(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::Bool(_) => true,
        serde_json::Value::Array(items) => items.iter().all(|item| item.as_str().is_some()),
        _ => false,
    }
}

fn parse_auto_mode_prompt_config(
    value: Option<&serde_json::Value>,
) -> Option<AutoModePromptConfig> {
    let object = value.and_then(|item| item.as_object())?;
    let config = AutoModePromptConfig {
        allow: parse_legacy_string_array_field(object.get("allow")),
        soft_deny: parse_legacy_string_array_field(object.get("soft_deny")),
        deny: parse_legacy_string_array_field(object.get("deny")),
        environment: parse_legacy_string_array_field(object.get("environment")),
    };
    (!config.is_empty()).then_some(config)
}

fn parse_legacy_extra_fields(value: &serde_json::Value) -> BTreeMap<String, serde_json::Value> {
    let Some(object) = value.as_object() else {
        return BTreeMap::new();
    };
    object
        .iter()
        .filter(|(key, _)| !is_structured_project_config_key(key))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

pub(crate) const STRUCTURED_PROJECT_CONFIG_KEYS: &[&str] = &[
    "$schema",
    "language",
    "api",
    "format",
    "provider",
    "baseUrl",
    "base_url",
    "apiKey",
    "api_key",
    "model",
    "maxTokens",
    "temperature",
    "topP",
    "timeout",
    "retry",
    "retries",
    "proxy",
    "memory",
    "autoMemoryEnabled",
    "autoMemoryDirectory",
    "autoDreamEnabled",
    "teamMemoryEnabled",
    "teamMemoryDirectory",
    "permissions",
    "permissionMode",
    "uiMode",
    "session",
    "outputFormat",
    "inputFormat",
    "jsonSchema",
    "systemPrompt",
    "appendSystemPrompt",
    "mcpServers",
    "enableAllProjectMcpServers",
    "disabledMcpjsonServers",
    "allowedMcpServers",
    "deniedMcpServers",
    "env",
    "enabledPlugins",
    "sshConfigs",
    "extraKnownMarketplaces",
    "strictKnownMarketplaces",
    "blockedMarketplaces",
    "pluginConfigs",
    "agents",
    "alwaysThinkingEnabled",
    "outputStyle",
    "proactivity",
    "advisorModel",
    "fastMode",
    "fastModePerSessionOptIn",
    "agent",
    "minimumVersion",
    "pluginTrustMessage",
    "apiKeyHelper",
    "awsCredentialExport",
    "awsAuthRefresh",
    "gcpAuthRefresh",
    "xaaIdp",
    "sandbox",
    "hooks",
    "verbose",
    "preferredNotifChannel",
    "editorMode",
    "teammateMode",
    "theme",
    "fileSuggestion",
    "voiceEnabled",
    "remoteControlAtStartup",
    "classifierPermissionsEnabled",
    "minSleepDurationMs",
    "maxSleepDurationMs",
    "promptSuggestionEnabled",
    "showClearContextOnPlanAccept",
    "channelsEnabled",
    "allowedChannelPlugins",
    "prefersReducedMotion",
    "showThinkingSummaries",
    "statusLine",
    "disableAllHooks",
    "defaultShell",
    "allowManagedHooksOnly",
    "allowedHttpHookUrls",
    "httpHookAllowedEnvVars",
    "respectGitignore",
    "attribution",
    "includeCoAuthoredBy",
    "includeGitInstructions",
    "availableModels",
    "modelOverrides",
    "forceLoginMethod",
    "spinnerTipsEnabled",
    "spinnerVerbs",
    "spinnerTipsOverride",
    "syntaxHighlightingDisabled",
    "terminalTitleFromRename",
    "effortLevel",
    "forceLoginOrgUUID",
    "otelHeadersHelper",
    "feedbackSurveyRate",
    "companyAnnouncements",
    "autoUpdatesChannel",
    "disableDeepLinkRegistration",
    "poemaiMdExcludes",
    "assistant",
    "assistantName",
    "defaultView",
    "taskCompleteNotifEnabled",
    "inputNeededNotifEnabled",
    "agentPushNotifEnabled",
    "autoCompactEnabled",
    "fileCheckpointingEnabled",
    "terminalProgressBarEnabled",
    "todoFeatureEnabled",
    "showTurnDuration",
    "cleanupPeriodDays",
    "skipWebFetchPreflight",
    "allowManagedPermissionRulesOnly",
    "allowManagedMcpServersOnly",
    "strictPluginOnlyCustomization",
    "hasCompletedOnboarding",
    "hasAcknowledgedCostThreshold",
    "idleReturnDismissed",
    "diffTool",
    "plansDirectory",
    "autoConnectIde",
    "autoInstallIdeExtension",
    "hasIdeAutoConnectDialogBeenShown",
    "hasIdeOnboardingBeenShown",
    "disableAutoMode",
    "skipDangerousModePermissionPrompt",
    "skipAutoPermissionPrompt",
    "useAutoModeDuringPlan",
    "autoMode",
    "allowedTools",
    "disallowedTools",
];

pub(crate) fn is_structured_project_config_key(key: &str) -> bool {
    STRUCTURED_PROJECT_CONFIG_KEYS.contains(&key)
}

/// 解析环境变量布尔值。
fn parse_env_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// 项目 `.mcp.json` 中因未获用户授权而没有加载的 MCP server。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingProjectMcpServer {
    pub name: String,
    pub transport: String,
    /// stdio 为命令行摘要，远程为 URL（不含 headers/token）。
    pub summary: String,
    pub source_path: Option<PathBuf>,
}

/// 解析后的运行配置。
///
/// 该结构保存配置合并结果和来源路径，供 CLI、core 和 UI 共享。
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedConfig {
    /// 项目配置。
    pub project: ProjectConfig,
    /// Provider 名称。
    pub provider: String,
    /// 权限模式。
    pub permission_mode: String,
    /// UI 模式。
    pub ui_mode: String,
    /// 已读取的配置文件路径。
    pub loaded_files: Vec<PathBuf>,
    /// 按 settings source 保留的原始 overlay。
    pub settings_sources: Vec<ResolvedSettingsSource>,
    /// CLI `--setting-sources` 过滤器。
    ///
    /// `None` 表示未设置，user/project/local 都按默认启用；`Some([])` 表示
    /// 显式禁用所有可编辑 settings 来源。policySettings/flagSettings 不受该
    /// 过滤器限制。
    pub setting_source_filter: Option<Vec<SettingSource>>,
    /// 工作区根目录，用于在 settings source 尚不存在时解析可创建的目标路径。
    ///
    /// 该路径由统一加载器填充；手工构造的测试/宿主配置回退到进程当前目录。
    pub workspace_root: Option<std::path::PathBuf>,
    /// `.mcp.json` 里尚未批准、因此没有加载的 server；运行 `poem mcp approve <名字>` 批准。
    pub pending_project_mcp_servers: Vec<PendingProjectMcpServer>,
}

impl ResolvedConfig {
    /// 构造解析配置。
    pub fn new(project: ProjectConfig, loaded_files: Vec<PathBuf>) -> Self {
        Self::new_with_sources(project, loaded_files, Vec::new())
    }

    /// 构造带 settings source 元数据的解析配置。
    pub fn new_with_sources(
        project: ProjectConfig,
        loaded_files: Vec<PathBuf>,
        settings_sources: Vec<ResolvedSettingsSource>,
    ) -> Self {
        Self::new_with_sources_and_filter(project, loaded_files, settings_sources, None)
    }

    /// 构造带 settings source 元数据和 source 过滤器的解析配置。
    pub fn new_with_sources_and_filter(
        project: ProjectConfig,
        loaded_files: Vec<PathBuf>,
        settings_sources: Vec<ResolvedSettingsSource>,
        setting_source_filter: Option<Vec<SettingSource>>,
    ) -> Self {
        let provider = project
            .api
            .effective_provider_name()
            .unwrap_or("auto")
            .to_string();
        let permission_mode = effective_initial_permission_mode(&project);
        let ui_mode = project.ui_mode.clone();
        Self {
            project,
            provider,
            permission_mode,
            ui_mode,
            loaded_files,
            settings_sources,
            setting_source_filter,
            workspace_root: None,
            pending_project_mcp_servers: Vec::new(),
        }
    }

    /// 记录因未授权而没有加载的 `.mcp.json` server。
    pub fn with_pending_project_mcp_servers(
        mut self,
        pending: Vec<PendingProjectMcpServer>,
    ) -> Self {
        self.pending_project_mcp_servers = pending;
        self
    }

    /// 设置权限配置路径解析所需的工作区根目录。
    pub fn with_workspace_root(mut self, workspace_root: impl Into<std::path::PathBuf>) -> Self {
        self.workspace_root = Some(workspace_root.into());
        self
    }

    /// 渲染脱敏摘要。
    pub fn render_redacted_summary(&self) -> String {
        let api_key = if self.project.api.api_key.is_some() {
            "<redacted>"
        } else {
            "<unset>"
        };
        format!(
            "language={};provider={};model={};api_key={};permission={};ui={}",
            self.project.language,
            self.provider,
            self.project.api.model.as_deref().unwrap_or("<unset>"),
            api_key,
            self.permission_mode,
            self.ui_mode
        )
    }

    /// 是否有 trusted source 跳过 dangerous/bypass 权限提示。
    ///
    /// 对齐 TS `hasSkipDangerousModePermissionPrompt()`，排除 projectSettings。
    pub fn has_skip_dangerous_mode_permission_prompt(&self) -> bool {
        self.settings_sources.iter().any(|settings| {
            settings.source.is_trusted_for_auto_mode()
                && settings
                    .config
                    .skip_dangerous_mode_permission_prompt
                    .unwrap_or(false)
        })
    }

    /// 是否有 trusted source 完成 auto mode opt-in。
    ///
    /// 对齐 TS `hasAutoModeOptIn()`，排除 projectSettings。
    pub fn has_auto_mode_opt_in(&self) -> bool {
        self.settings_sources.iter().any(|settings| {
            settings.source.is_trusted_for_auto_mode()
                && settings.config.skip_auto_permission_prompt.unwrap_or(false)
        })
    }

    /// plan 模式是否应使用 auto mode 语义。
    ///
    /// 对齐 TS `getUseAutoModeDuringPlan()`：默认 true，任一 trusted source
    /// 显式设置 false 时关闭，projectSettings 不参与。
    pub fn use_auto_mode_during_plan(&self) -> bool {
        self.settings_sources.iter().all(|settings| {
            !settings.source.is_trusted_for_auto_mode()
                || settings.config.use_auto_mode_during_plan != Some(false)
        })
    }

    /// 从 trusted source 聚合 autoMode 分类器提示配置。
    ///
    /// 对齐 TS `getAutoModeConfig()`，按 user/local/flag/policy 顺序追加，排除
    /// projectSettings。`USER_TYPE=ant` 时 TS 会把 `deny` 并入 `soft_deny`；
    /// 这里通过参数显式表达该环境差异。
    pub fn trusted_auto_mode_config(&self, user_type_is_ant: bool) -> Option<AutoModePromptConfig> {
        let mut merged = AutoModePromptConfig::default();
        for settings in self
            .settings_sources
            .iter()
            .filter(|settings| settings.source.is_trusted_for_auto_mode())
        {
            if let Some(auto_mode) = settings.config.auto_mode.as_ref() {
                merged.append_from(auto_mode, user_type_is_ant);
            }
        }
        (!merged.is_empty()).then_some(merged)
    }
}

fn effective_initial_permission_mode(project: &ProjectConfig) -> String {
    if project.permission_mode == "bypassPermissions"
        && project
            .permissions
            .disable_bypass_permissions_mode
            .as_deref()
            == Some("disable")
    {
        return "default".to_string();
    }
    if matches!(project.permission_mode.as_str(), "auto" | "yolo")
        && (project.disable_auto_mode.as_deref() == Some("disable")
            || project.permissions.disable_auto_mode.as_deref() == Some("disable"))
    {
        return "default".to_string();
    }
    project.permission_mode.clone()
}

impl Default for ResolvedConfig {
    /// 构造默认解析配置。
    fn default() -> Self {
        Self::new(ProjectConfig::default(), Vec::new())
    }
}

/// 读取 flag 的下一个参数。
fn read_flag_value(values: &[&str], flag: &str) -> Option<String> {
    let equals_prefix = format!("{flag}=");
    values.iter().enumerate().find_map(|(index, value)| {
        if let Some(rest) = value.strip_prefix(&equals_prefix) {
            return (!rest.trim().is_empty()).then(|| rest.to_string());
        }
        if *value == flag {
            return values
                .get(index + 1)
                .filter(|next| !next.trim().is_empty() && !next.starts_with("--"))
                .map(|next| (*next).to_string());
        }
        None
    })
}

fn read_flag_values(values: &[&str], flag: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut index = 0;
    let equals_prefix = format!("{flag}=");
    while index < values.len() {
        let value = values[index];
        if value == flag {
            index += 1;
            while index < values.len() {
                let next = values[index];
                if next.starts_with("--") {
                    break;
                }
                if !next.trim().is_empty() {
                    result.push(next.to_string());
                }
                index += 1;
            }
        } else if let Some(rest) = value.strip_prefix(&equals_prefix) {
            if !rest.trim().is_empty() {
                result.push(rest.to_string());
            }
            index += 1;
        } else {
            index += 1;
        }
    }
    result
}

fn read_flag_values_for_flags(values: &[&str], flags: &[&str]) -> Vec<String> {
    let mut result = Vec::new();
    for flag in flags {
        result.extend(read_flag_values(values, flag));
    }
    result
}

fn read_setting_sources_flag(values: &[&str]) -> Option<String> {
    values.iter().enumerate().find_map(|(index, value)| {
        if let Some(rest) = value.strip_prefix("--setting-sources=") {
            return Some(rest.to_string());
        }
        if *value == "--setting-sources" {
            return values.get(index + 1).map(|next| (*next).to_string());
        }
        None
    })
}

fn has_flag(values: &[&str], flag: &str) -> bool {
    values.contains(&flag)
}

fn parse_cli_tool_list(values: Vec<String>) -> Vec<String> {
    let mut result = Vec::new();
    for value in values {
        let mut current = String::new();
        let mut is_in_parens = false;
        for character in value.chars() {
            match character {
                '(' => {
                    is_in_parens = true;
                    current.push(character);
                }
                ')' => {
                    is_in_parens = false;
                    current.push(character);
                }
                ',' if !is_in_parens => push_trimmed_cli_tool(&mut result, &mut current),
                ' ' if !is_in_parens => push_trimmed_cli_tool(&mut result, &mut current),
                _ => current.push(character),
            }
        }
        push_trimmed_cli_tool(&mut result, &mut current);
    }
    result
}

fn push_trimmed_cli_tool(result: &mut Vec<String>, current: &mut String) {
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        result.push(trimmed.to_string());
    }
    current.clear();
}

fn parse_cli_mcp_configs(
    config_items: Vec<String>,
) -> Result<BTreeMap<String, McpServerConfig>, ConfigError> {
    let mut servers = BTreeMap::new();
    for config_item in config_items
        .into_iter()
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
    {
        let parsed_value = match serde_json::from_str::<serde_json::Value>(&config_item) {
            Ok(value) => value,
            Err(_) => {
                let path = PathBuf::from(&config_item);
                let source = fs::read_to_string(&path).map_err(|error| ConfigError::Io {
                    path: path.clone(),
                    reason: error.to_string(),
                })?;
                serde_json::from_str::<serde_json::Value>(&source).map_err(|error| {
                    ConfigError::InvalidField {
                        field: format!("--mcp-config:{}", path.display()),
                        reason: error.to_string(),
                    }
                })?
            }
        };
        let mut parsed = parse_mcp_servers_config(&parsed_value)?;
        servers.append(&mut parsed);
    }
    Ok(servers)
}

fn parse_cli_json_schema(value: Option<String>) -> Result<Option<serde_json::Value>, ConfigError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let parsed = serde_json::from_str::<serde_json::Value>(trimmed).map_err(|error| {
        ConfigError::InvalidField {
            field: "--json-schema".to_string(),
            reason: error.to_string(),
        }
    })?;
    validate_json_schema_value(parsed)
        .map(Some)
        .map_err(|error| ConfigError::InvalidField {
            field: "--json-schema".to_string(),
            reason: error.to_string(),
        })
}

fn validate_json_schema_value(value: serde_json::Value) -> Result<serde_json::Value, ConfigError> {
    match value {
        serde_json::Value::Object(_) | serde_json::Value::Bool(_) => Ok(value),
        _ => Err(ConfigError::InvalidField {
            field: "jsonSchema".to_string(),
            reason: t("config.mustBeJsonSchemaObjectOrBoolean").to_string(),
        }),
    }
}

fn parse_cli_settings_config(
    settings_item: Option<String>,
) -> Result<(Option<ProjectConfig>, Option<PathBuf>), ConfigError> {
    let Some(settings_item) = settings_item else {
        return Ok((None, None));
    };
    let trimmed = settings_item.trim();
    if trimmed.is_empty() {
        return Ok((None, None));
    }
    if trimmed.starts_with('{') && trimmed.ends_with('}') {
        return ProjectConfig::parse_legacy_json_sample(trimmed)
            .map(|config| (Some(config), None))
            .map_err(|error| ConfigError::InvalidField {
                field: "--settings".to_string(),
                reason: error.to_string(),
            });
    }
    let path = PathBuf::from(trimmed);
    let source = fs::read_to_string(&path).map_err(|error| ConfigError::Io {
        path: path.clone(),
        reason: error.to_string(),
    })?;
    let config = ProjectConfig::parse_legacy_json_sample(&source).map_err(|error| {
        ConfigError::InvalidField {
            field: format!("--settings:{}", path.display()),
            reason: error.to_string(),
        }
    })?;
    Ok((Some(config), Some(path)))
}

fn parse_cli_system_prompt_flags(
    values: &[&str],
) -> Result<(Option<String>, Option<String>), ConfigError> {
    let system_prompt = read_flag_value(values, "--system-prompt");
    let system_prompt_file = read_flag_value(values, "--system-prompt-file");
    let append_system_prompt = read_flag_value(values, "--append-system-prompt");
    let append_system_prompt_file = read_flag_value(values, "--append-system-prompt-file");

    if system_prompt.is_some() && system_prompt_file.is_some() {
        return Err(ConfigError::InvalidField {
            field: "--system-prompt".to_string(),
            reason: t("config.cannotUseBothSystemPromptAndFile").to_string(),
        });
    }
    if append_system_prompt.is_some() && append_system_prompt_file.is_some() {
        return Err(ConfigError::InvalidField {
            field: "--append-system-prompt".to_string(),
            reason: "不能同时使用 --append-system-prompt 和 --append-system-prompt-file"
                .to_string(),
        });
    }

    let system_prompt = match (system_prompt, system_prompt_file) {
        (Some(prompt), None) => Some(prompt),
        (None, Some(path)) => Some(read_prompt_file("--system-prompt-file", &path)?),
        _ => None,
    };
    let append_system_prompt = match (append_system_prompt, append_system_prompt_file) {
        (Some(prompt), None) => Some(prompt),
        (None, Some(path)) => Some(read_prompt_file("--append-system-prompt-file", &path)?),
        _ => None,
    };

    Ok((system_prompt, append_system_prompt))
}

fn read_prompt_file(flag: &str, path: &str) -> Result<String, ConfigError> {
    let path = PathBuf::from(path);
    fs::read_to_string(&path).map_err(|error| ConfigError::Io {
        path,
        reason: format!("{flag}: {error}"),
    })
}

fn parse_setting_sources_flag(
    setting_sources: Option<String>,
) -> Result<Option<Vec<SettingSource>>, ConfigError> {
    let Some(setting_sources) = setting_sources else {
        return Ok(None);
    };
    if setting_sources.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let mut parsed = Vec::new();
    for source in setting_sources.split(',').map(str::trim) {
        let source = match source {
            "user" => SettingSource::User,
            "project" => SettingSource::Project,
            "local" => SettingSource::Local,
            other => {
                return Err(ConfigError::InvalidField {
                    field: "--setting-sources".to_string(),
                    reason: format!(
                        "Invalid setting source: {other}. Valid options are: user, project, local"
                    ),
                });
            }
        };
        parsed.push(source);
    }
    Ok(Some(parsed))
}
