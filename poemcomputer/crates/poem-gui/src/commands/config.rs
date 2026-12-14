//! 配置管理命令 - 实现持久化（完整版）
//!
//! Phase 1 修复: 统一配置路径（config_dir），消除 config_dir 与 data_dir 双配置不同步
//! Phase 3 修复: skills/permissions 真实持久化，替换 println 占位
//! Phase 2 修复: usage_stats 每日统计 + 聊天记录统计

use crate::error::GuiError;
use poem_i18n::t_with_params;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use tauri::State;

use super::permissions_config::{self, PermissionRule};

/// 可切换的 API 配置档案。`kind` 支持 `text`、`image` 和 `both`。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiProfile {
    pub id: String,
    pub name: String,
    pub api_key: String,
    pub base_url: String,
    #[serde(default = "default_api_provider")]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    /// New/imported providers are enabled unless explicitly disabled.
    #[serde(default = "default_api_profile_enabled")]
    pub enabled: bool,
    /// 供应商可用模型列表。`model` 保留为当前模型，兼容旧版配置和运行时。
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default = "default_api_kind")]
    pub kind: String,
    #[serde(default = "default_profile_max_tokens")]
    pub max_tokens: u32,
    #[serde(default)]
    pub temperature: Option<f64>,
    #[serde(default)]
    pub top_p: Option<f64>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub retry_count: Option<u32>,
    #[serde(default)]
    pub retry_interval_ms: Option<u64>,
    #[serde(default)]
    pub proxy_url: Option<String>,
    #[serde(default)]
    pub input_price_per_million: Option<f64>,
    #[serde(default)]
    pub output_price_per_million: Option<f64>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    /// Per-model overrides. Older profiles only had the fields above; those
    /// fields remain the fallback defaults for every model.
    #[serde(default)]
    pub model_settings: HashMap<String, ApiModelSettings>,
}

fn default_api_profile_enabled() -> bool {
    true
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiModelSettings {
    #[serde(default)]
    pub image_input: Option<bool>,
    #[serde(default)]
    pub audio_input: Option<bool>,
    #[serde(default)]
    pub vision_fallback_profile_id: Option<String>,
    #[serde(default)]
    pub audio_fallback_profile_id: Option<String>,
    #[serde(default)]
    pub context_window: Option<u32>,
    #[serde(default)]
    pub max_tokens: Option<u32>,
    #[serde(default)]
    pub temperature: Option<f64>,
    #[serde(default)]
    pub top_p: Option<f64>,
    #[serde(default)]
    pub input_price_per_million: Option<f64>,
    #[serde(default)]
    pub output_price_per_million: Option<f64>,
}

fn default_api_provider() -> String {
    "openai".into()
}
fn default_api_kind() -> String {
    "text".into()
}
fn default_profile_max_tokens() -> u32 {
    poem_config::schema::DEFAULT_MAX_TOKENS
}

fn clamp_max_tokens(value: u32) -> u32 {
    value.max(1).min(poem_api::MAX_PROVIDER_MAX_TOKENS as u32)
}

fn apply_api_profile(config: &mut AppConfig, profile: &ApiProfile) {
    config.api_key = profile.api_key.clone();
    config.base_url = profile.base_url.clone();
    config.provider = profile.provider.clone();
    config.model = profile.model.clone();
    config.max_tokens = if profile.max_tokens == 0 {
        poem_config::schema::DEFAULT_MAX_TOKENS
    } else {
        clamp_max_tokens(profile.max_tokens)
    };
    config.temperature = profile.temperature;
    config.top_p = profile.top_p;
    config.timeout_ms = profile.timeout_ms;
    config.retry_count = profile.retry_count;
    config.retry_interval_ms = profile.retry_interval_ms;
    config.proxy_url = profile.proxy_url.clone();
    config.input_price_per_million = profile.input_price_per_million;
    config.output_price_per_million = profile.output_price_per_million;
    apply_api_model_settings(config, profile, &profile.model);
}

pub(crate) fn apply_api_model_settings(config: &mut AppConfig, profile: &ApiProfile, model: &str) {
    // Each selection starts from the profile defaults, including when the
    // previous model had overrides and the new model has none.
    config.max_tokens = clamp_max_tokens(if profile.max_tokens == 0 {
        poem_config::schema::DEFAULT_MAX_TOKENS
    } else {
        profile.max_tokens
    });
    config.temperature = profile.temperature;
    config.top_p = profile.top_p;
    config.input_price_per_million = profile.input_price_per_million;
    config.output_price_per_million = profile.output_price_per_million;
    let Some(settings) = profile.model_settings.get(model) else {
        return;
    };
    if let Some(value) = settings.max_tokens {
        config.max_tokens = clamp_max_tokens(value);
    }
    config.temperature = settings.temperature.or(profile.temperature);
    config.top_p = settings.top_p.or(profile.top_p);
    config.input_price_per_million = settings
        .input_price_per_million
        .or(profile.input_price_per_million);
    config.output_price_per_million = settings
        .output_price_per_million
        .or(profile.output_price_per_million);
}

pub(crate) fn apply_api_profile_for_request(config: &mut AppConfig, profile: &ApiProfile) {
    apply_api_profile(config, profile);
}

pub(crate) fn context_window_for_request(
    config: &AppConfig,
    profile_id: Option<&str>,
) -> Result<Option<u32>, String> {
    let profiles = read_api_profiles()?;
    let profile = profiles.iter().find(|profile| {
        profile_id.map_or_else(
            || profile.base_url == config.base_url && profile.api_key == config.api_key,
            |id| profile.id == id,
        )
    });
    Ok(profile
        .and_then(|profile| profile.model_settings.get(&config.model))
        .and_then(|settings| settings.context_window)
        .filter(|value| *value > 0))
}

/// 返回适合指定用途的 API 配置。优先使用当前激活配置对应的档案，
/// 找不到时再选择用途匹配的档案，最后回退到普通 GUI 配置。
pub fn api_config_for_kind(kind: &str) -> Result<AppConfig, String> {
    // 运行时配置可能来自共享的 TUI/CLI settings.json，不能只读取 GUI 私有快照。
    let mut config = try_load_config_internal().unwrap_or_else(|_| load_gui_config());
    let profiles = read_api_profiles()?;
    let matches_kind = |profile: &&ApiProfile| profile.kind == kind || profile.kind == "both";
    let profile = profiles
        .iter()
        .find(|profile| {
            matches_kind(&profile)
                && profile.api_key == config.api_key
                && profile.base_url == config.base_url
                && profile.model == config.model
        })
        .or_else(|| profiles.iter().find(matches_kind));
    if let Some(profile) = profile {
        apply_api_profile(&mut config, profile);
    } else if !profiles.is_empty() {
        let label = if kind == "image" {
            "图片生成"
        } else {
            "文本生成"
        };
        return Err(format!(
            "未找到可用于{label}的 API 配置，请在设置中添加或修改 API 卡片用途"
        ));
    }
    Ok(config)
}

fn api_profiles_path() -> PathBuf {
    poem_config::cache_migration::api_profiles_directory().join("api-profiles.json")
}

fn read_api_profiles() -> Result<Vec<ApiProfile>, String> {
    let path = api_profiles_path();
    if !path.exists() {
        return Ok(Vec::new());
    }
    let bytes =
        fs::read(&path).map_err(|e| format!("读取 API 配置失败（{}）：{e}", path.display()))?;
    if bytes.iter().all(|byte| byte.is_ascii_whitespace()) {
        return Ok(Vec::new());
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| {
        format!(
            "读取 API 配置失败（{}）：JSON 格式无效：{e}",
            path.display()
        )
    })?;
    let values = match value {
        serde_json::Value::Array(items) => items,
        object @ serde_json::Value::Object(_) => vec![object],
        _ => {
            return Err(format!(
                "读取 API 配置失败（{}）：根节点必须是数组或对象",
                path.display()
            ));
        }
    };
    values
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            serde_json::from_value(item)
                .map_err(|e| format!("读取 API 配置失败（第 {} 项）：{e}", index + 1))
        })
        .collect()
}

static API_PROFILE_WRITES: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn write_api_profiles(profiles: &[ApiProfile]) -> Result<(), String> {
    let path = api_profiles_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let payload =
        serde_json::to_vec_pretty(profiles).map_err(|e| format!("序列化 API 配置失败：{e}"))?;
    poem_session::atomic_write_bytes(&path, &payload).map_err(|error| error.to_string())
}

/// GUI 基础配置。
///
/// 这里只包含可保存配置和 GUI 自有持久集合；Skill/Agent 等 TUI/CLI runtime
/// 投影必须通过 `RuntimeConfigProjection` 单独获取，不能进入基础配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub api_key: String,
    pub base_url: String,
    pub provider: String,
    pub model: String,
    pub theme: String,
    #[serde(default = "default_appearance")]
    pub appearance: serde_json::Value,
    #[serde(default)]
    pub custom_reasoning_effort: Option<String>,
    #[serde(default = "default_appearance")]
    pub runtime_preferences: serde_json::Value,
    #[serde(default)]
    pub default_shell: Option<String>,
    #[serde(default = "default_memory_mode")]
    pub memory_mode: String,
    #[serde(default)]
    pub native_memory_enabled: bool,
    #[serde(default)]
    pub native_memory_directory: Option<String>,
    #[serde(default)]
    pub memory_preference_dedup: bool,
    #[serde(default)]
    pub memory_source_preferences: bool,
    #[serde(default = "default_memory_cross_session")]
    pub memory_cross_session: bool,
    #[serde(default)]
    pub memory_scheduler: Option<serde_json::Value>,
    #[serde(default)]
    pub memory_reader: Option<serde_json::Value>,
    #[serde(default)]
    pub memory_embedding: Option<serde_json::Value>,
    #[serde(default)]
    pub memory_vector: Option<serde_json::Value>,
    #[serde(default)]
    pub memory_local_services: poem_config::memos_local_services::MemosLocalServicesSettings,
    pub max_tokens: u32,
    pub working_directory: String,
    #[serde(default = "default_work_directory")]
    pub default_work_directory: String,
    /// 仅用于 GUI 的显示名称；稳定的 agent_type 不会因此改变。
    #[serde(default)]
    pub agent_display_names: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub plugin_marketplace_url: Option<String>,
    #[serde(default)]
    pub plugin_marketplace_public_key: Option<String>,
    #[serde(default)]
    pub attachment_access_restricted: bool,
    #[serde(default = "default_auto_persist_always_allow_terminal_commands")]
    pub auto_persist_always_allow_terminal_commands: bool,
    /// 标准 TUI/CLI permissions.allow/deny/ask 的 UI 投影。
    #[serde(default)]
    pub permission_rules: Vec<PermissionRule>,
    /// 权限请求等待用户响应的最长时间（秒）。与 TUI 共用 permissions.response_timeout_secs。
    #[serde(default)]
    pub permission_response_timeout_secs: Option<u64>,
    #[serde(default = "default_sandbox_settings")]
    pub sandbox: serde_json::Value,
    /// Phase 2: 每日用量统计
    #[serde(default)]
    pub daily_stats: Vec<DailyStat>,
    /// Phase 新增: 提示词模板
    #[serde(default)]
    pub prompt_templates: Vec<crate::commands::prompts::PromptTemplate>,
    /// Phase 修复: 语言设置持久化
    #[serde(default = "default_language")]
    pub language: String,
    /// Phase P1-1: 补全 TUI 配置缺失的 API 字段
    #[serde(default)]
    pub temperature: Option<f64>,
    #[serde(default)]
    pub top_p: Option<f64>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub retry_count: Option<u32>,
    #[serde(default)]
    pub retry_interval_ms: Option<u64>,
    #[serde(default)]
    pub proxy_url: Option<String>,
    #[serde(default)]
    pub input_price_per_million: Option<f64>,
    #[serde(default)]
    pub output_price_per_million: Option<f64>,
}

/// 可保存/可同步的基础配置，不包含 runtime 投影。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BaseAppConfig {
    pub api_key: String,
    pub base_url: String,
    pub provider: String,
    pub model: String,
    pub theme: String,
    #[serde(default = "default_appearance")]
    pub appearance: serde_json::Value,
    #[serde(default)]
    pub custom_reasoning_effort: Option<String>,
    #[serde(default = "default_appearance")]
    pub runtime_preferences: serde_json::Value,
    #[serde(default)]
    pub default_shell: Option<String>,
    #[serde(default = "default_memory_mode")]
    pub memory_mode: String,
    #[serde(default)]
    pub native_memory_enabled: bool,
    #[serde(default)]
    pub native_memory_directory: Option<String>,
    #[serde(default)]
    pub memory_preference_dedup: bool,
    #[serde(default)]
    pub memory_source_preferences: bool,
    #[serde(default = "default_memory_cross_session")]
    pub memory_cross_session: bool,
    #[serde(default)]
    pub memory_scheduler: Option<serde_json::Value>,
    #[serde(default)]
    pub memory_reader: Option<serde_json::Value>,
    #[serde(default)]
    pub memory_embedding: Option<serde_json::Value>,
    #[serde(default)]
    pub memory_vector: Option<serde_json::Value>,
    #[serde(default)]
    pub memory_local_services: poem_config::memos_local_services::MemosLocalServicesSettings,
    pub max_tokens: u32,
    pub working_directory: String,
    #[serde(default = "default_work_directory")]
    pub default_work_directory: String,
    #[serde(default)]
    pub agent_display_names: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub plugin_marketplace_url: Option<String>,
    #[serde(default)]
    pub plugin_marketplace_public_key: Option<String>,
    #[serde(default)]
    pub attachment_access_restricted: bool,
    #[serde(default = "default_auto_persist_always_allow_terminal_commands")]
    pub auto_persist_always_allow_terminal_commands: bool,
    #[serde(default)]
    pub permission_response_timeout_secs: Option<u64>,
    #[serde(default = "default_sandbox_settings")]
    pub sandbox: serde_json::Value,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default)]
    pub temperature: Option<f64>,
    #[serde(default)]
    pub top_p: Option<f64>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub retry_count: Option<u32>,
    #[serde(default)]
    pub retry_interval_ms: Option<u64>,
    #[serde(default)]
    pub proxy_url: Option<String>,
    #[serde(default)]
    pub input_price_per_million: Option<f64>,
    #[serde(default)]
    pub output_price_per_million: Option<f64>,
}

impl From<&AppConfig> for BaseAppConfig {
    fn from(config: &AppConfig) -> Self {
        Self {
            api_key: config.api_key.clone(),
            base_url: config.base_url.clone(),
            provider: config.provider.clone(),
            model: config.model.clone(),
            theme: config.theme.clone(),
            appearance: config.appearance.clone(),
            custom_reasoning_effort: config.custom_reasoning_effort.clone(),
            runtime_preferences: config.runtime_preferences.clone(),
            default_shell: config.default_shell.clone(),
            memory_mode: config.memory_mode.clone(),
            native_memory_enabled: config.native_memory_enabled,
            native_memory_directory: config.native_memory_directory.clone(),
            memory_preference_dedup: config.memory_preference_dedup,
            memory_source_preferences: config.memory_source_preferences,
            memory_cross_session: config.memory_cross_session,
            memory_scheduler: config.memory_scheduler.clone(),
            memory_reader: config.memory_reader.clone(),
            memory_embedding: config.memory_embedding.clone(),
            memory_vector: config.memory_vector.clone(),
            memory_local_services: config.memory_local_services.clone(),
            max_tokens: config.max_tokens,
            working_directory: config.working_directory.clone(),
            default_work_directory: config.default_work_directory.clone(),
            agent_display_names: config.agent_display_names.clone(),
            plugin_marketplace_url: config.plugin_marketplace_url.clone(),
            plugin_marketplace_public_key: config.plugin_marketplace_public_key.clone(),
            attachment_access_restricted: config.attachment_access_restricted,
            auto_persist_always_allow_terminal_commands: config
                .auto_persist_always_allow_terminal_commands,
            permission_response_timeout_secs: config.permission_response_timeout_secs,
            sandbox: config.sandbox.clone(),
            language: config.language.clone(),
            temperature: config.temperature,
            top_p: config.top_p,
            timeout_ms: config.timeout_ms,
            retry_count: config.retry_count,
            retry_interval_ms: config.retry_interval_ms,
            proxy_url: config.proxy_url.clone(),
            input_price_per_million: config.input_price_per_million,
            output_price_per_million: config.output_price_per_million,
        }
    }
}

/// GUI 设置页所需的 TUI/CLI runtime 投影。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeConfigProjection {
    #[serde(default)]
    pub skills: Vec<Skill>,
    #[serde(default)]
    pub permission_rules: Vec<PermissionRule>,
    #[serde(default)]
    pub agents: Vec<AgentConfig>,
    #[serde(default)]
    pub capabilities: Option<poem_cli::runtime::RuntimeCapabilitySnapshot>,
    #[serde(default)]
    pub system_prompt: Option<poem_cli::runtime::SystemPromptDigest>,
    #[serde(default)]
    pub tool_schema: Option<poem_cli::runtime::ToolSchemaDigest>,
    #[serde(default)]
    pub diagnostics: Vec<String>,
}

/// GUI 可保存配置。
///
/// Agent、Skill、权限规则等 runtime 投影不属于通用 save_config 的输入面：
/// - Agent/Skill 由 TUI/CLI runtime 发现；
/// - 权限规则通过 save_global_permission_rules 写入标准 permissions.allow/deny/ask；
/// - prompt_templates/daily_stats 等 GUI 集合由各自命令维护。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveAppConfig {
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub theme: String,
    #[serde(default = "default_appearance")]
    pub appearance: serde_json::Value,
    #[serde(default)]
    pub custom_reasoning_effort: Option<String>,
    #[serde(default = "default_appearance")]
    pub runtime_preferences: serde_json::Value,
    #[serde(default)]
    pub default_shell: Option<String>,
    #[serde(default = "default_memory_mode")]
    pub memory_mode: String,
    #[serde(default)]
    pub native_memory_enabled: bool,
    #[serde(default)]
    pub native_memory_directory: Option<String>,
    #[serde(default)]
    pub memory_preference_dedup: bool,
    #[serde(default)]
    pub memory_source_preferences: bool,
    #[serde(default = "default_memory_cross_session")]
    pub memory_cross_session: bool,
    #[serde(default)]
    pub memory_scheduler: Option<serde_json::Value>,
    #[serde(default)]
    pub memory_reader: Option<serde_json::Value>,
    #[serde(default)]
    pub memory_embedding: Option<serde_json::Value>,
    #[serde(default)]
    pub memory_vector: Option<serde_json::Value>,
    #[serde(default)]
    pub memory_local_services: poem_config::memos_local_services::MemosLocalServicesSettings,
    #[serde(default)]
    pub max_tokens: u32,
    #[serde(default)]
    pub working_directory: String,
    #[serde(default = "default_work_directory")]
    pub default_work_directory: String,
    #[serde(default)]
    pub agent_display_names: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub plugin_marketplace_url: Option<String>,
    #[serde(default)]
    pub plugin_marketplace_public_key: Option<String>,
    #[serde(default)]
    pub attachment_access_restricted: bool,
    #[serde(default = "default_auto_persist_always_allow_terminal_commands")]
    pub auto_persist_always_allow_terminal_commands: bool,
    #[serde(default)]
    pub permission_rules: Vec<PermissionRule>,
    #[serde(default)]
    pub permission_response_timeout_secs: Option<u64>,
    #[serde(default = "default_sandbox_settings")]
    pub sandbox: serde_json::Value,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default)]
    pub temperature: Option<f64>,
    #[serde(default)]
    pub top_p: Option<f64>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub retry_count: Option<u32>,
    #[serde(default)]
    pub retry_interval_ms: Option<u64>,
    #[serde(default)]
    pub proxy_url: Option<String>,
    #[serde(default)]
    pub input_price_per_million: Option<f64>,
    #[serde(default)]
    pub output_price_per_million: Option<f64>,
}

#[cfg(test)]
impl SaveAppConfig {
    fn apply_to(self, target: &mut AppConfig) -> Result<(), String> {
        target.api_key = self.api_key;
        target.base_url = self.base_url;
        target.provider = self.provider;
        target.model = self.model;
        target.theme = if self.theme.trim().is_empty() {
            default_theme()
        } else {
            self.theme
        };
        if !self.appearance.is_object() {
            return Err("外观设置必须是 JSON 对象".into());
        }
        target.appearance = self.appearance;
        if let Some(level) = self.custom_reasoning_effort.as_ref() {
            poem_api::custom_reasoning::validate_level(level).map_err(|e| e.to_string())?;
        }
        target.custom_reasoning_effort = self.custom_reasoning_effort;
        poem_config::runtime_preferences::validate(&self.runtime_preferences)?;
        if self
            .default_shell
            .as_deref()
            .is_some_and(|v| !matches!(v, "bash" | "powershell"))
        {
            return Err("defaultShell must be bash or powershell".into());
        }
        target.runtime_preferences = self.runtime_preferences;
        target.default_shell = self.default_shell;
        if !matches!(self.memory_mode.as_str(), "native" | "memos") {
            return Err("memoryMode must be native or memos".into());
        }
        target.memory_mode = self.memory_mode;
        target.native_memory_enabled = self.native_memory_enabled;
        target.native_memory_directory = self.native_memory_directory;
        target.memory_preference_dedup = self.memory_preference_dedup;
        target.memory_source_preferences = self.memory_source_preferences;
        target.memory_cross_session = self.memory_cross_session;
        if let Some(value) = &self.memory_scheduler {
            poem_config::memory_scheduler::MemorySchedulerSettings::parse(value)?;
        }
        target.memory_scheduler = self.memory_scheduler;
        self.memory_local_services.validate()?;
        target.memory_local_services = self.memory_local_services;
        if let Some(value) = &self.memory_reader {
            if !value.is_null() {
                poem_config::memos_reader_config::MemReaderConfigFactory::parse(
                    value,
                    &std::env::vars().collect(),
                )?;
            }
        }
        target.memory_reader = self.memory_reader.filter(|value| !value.is_null());
        if let Some(value) = &self.memory_embedding {
            poem_config::memory_embedding::parse(value)?;
        }
        target.memory_embedding = self.memory_embedding;
        if let Some(value) = &self.memory_vector {
            poem_config::memory_vector::parse(value)?;
        }
        target.memory_vector = self.memory_vector;
        if target.memory_vector.is_some() && target.memory_embedding.is_none() {
            return Err("Qdrant memory requires an embedding model".into());
        }
        target.max_tokens = if self.max_tokens == 0 {
            poem_config::schema::DEFAULT_MAX_TOKENS
        } else {
            clamp_max_tokens(self.max_tokens)
        };
        if !self.working_directory.trim().is_empty() {
            target.working_directory =
                normalize_required_working_directory(self.working_directory)?;
        }
        target.default_work_directory =
            poem_gui_core::session::normalize_default_work_root(&self.default_work_directory)?
                .display()
                .to_string();
        target.agent_display_names = self
            .agent_display_names
            .into_iter()
            .filter_map(|(id, name)| {
                let name = name.trim().to_string();
                (!id.trim().is_empty() && !name.is_empty()).then_some((id, name))
            })
            .collect();
        target.plugin_marketplace_url = normalize_optional_http_url(self.plugin_marketplace_url)?;
        target.plugin_marketplace_public_key = self
            .plugin_marketplace_public_key
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        target.attachment_access_restricted = self.attachment_access_restricted;
        target.auto_persist_always_allow_terminal_commands =
            self.auto_persist_always_allow_terminal_commands;
        target.permission_rules = self.permission_rules;
        target.permission_response_timeout_secs = self
            .permission_response_timeout_secs
            .map(|value| value.clamp(1, 86_400));
        if !self.sandbox.is_object() {
            return Err(t_with_params("gui.sandboxMustBeJsonObject", &[]));
        }
        target.sandbox = self.sandbox;
        target.language = if self.language.trim().is_empty() {
            default_language()
        } else {
            self.language
        };
        target.temperature = self.temperature;
        target.top_p = self.top_p;
        target.timeout_ms = self.timeout_ms;
        target.retry_count = self.retry_count;
        target.retry_interval_ms = self.retry_interval_ms;
        target.proxy_url = self.proxy_url;
        target.input_price_per_million = self.input_price_per_million;
        target.output_price_per_million = self.output_price_per_million;
        Ok(())
    }
}

fn default_language() -> String {
    "zh-CN".to_string()
}

fn default_appearance() -> serde_json::Value {
    serde_json::json!({})
}

#[cfg(test)]
fn default_theme() -> String {
    "system".to_string()
}

fn default_auto_persist_always_allow_terminal_commands() -> bool {
    true
}

fn default_sandbox_settings() -> serde_json::Value {
    serde_json::json!({"enabled": true})
}

pub(crate) fn effective_working_directory_for_session(
    global_working_directory: &str,
    session_id: Option<&str>,
    state: &crate::GuiState,
) -> PathBuf {
    session_id
        .and_then(|session_id| state.runtime.session_handler.get_session(session_id))
        .or_else(|| {
            if session_id.is_none() {
                state.runtime.session_handler.get_current_session()
            } else {
                None
            }
        })
        .and_then(|session| session.working_directory)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(global_working_directory))
}

pub(crate) fn config_for_workspace(workspace: &Path) -> Result<AppConfig, String> {
    let mut config = read_editable_settings(workspace)?;
    config.working_directory = workspace.display().to_string();
    apply_shared_runtime_config_projection(&mut config)?;
    Ok(config)
}

pub(crate) fn active_config(state: &crate::GuiState) -> Result<AppConfig, String> {
    match state.runtime.session_handler.get_current_session() {
        Some(session) => try_effective_config_for_session(Some(&session.id), state),
        None => config_for_workspace(&state.runtime.working_directory()),
    }
}

pub(crate) fn try_effective_config_for_session(
    session_id: Option<&str>,
    state: &crate::GuiState,
) -> Result<AppConfig, String> {
    if let Some(id) = session_id {
        if state.runtime.session_handler.get_session(id).is_none() {
            return Err(format!("会话不存在或已删除: {id}"));
        }
    }
    if session_id.is_none()
        && state
            .runtime
            .session_handler
            .get_current_session()
            .is_none()
    {
        return config_for_workspace(&state.runtime.working_directory());
    }
    // Start from user settings, not the previous workspace's effective snapshot.
    let mut config = load_global_gui_config();
    let working_directory =
        effective_working_directory_for_session(&config.working_directory, session_id, state);
    config.working_directory = working_directory.display().to_string();
    if let Some(workspace_root) = load_workspace_gui_value(&config.working_directory) {
        apply_unified_settings_value(&mut config, &workspace_root);
    }
    // Resolve again for the session workspace, with the same precedence as CLI.
    config.working_directory = working_directory.display().to_string();
    apply_shared_runtime_config_projection(&mut config)?;
    Ok(config)
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            base_url: "https://api.anthropic.com".to_string(),
            provider: "anthropic".to_string(),
            model: "claude-sonnet-4-6".to_string(),
            theme: "system".to_string(),
            appearance: default_appearance(),
            custom_reasoning_effort: None,
            runtime_preferences: serde_json::json!({}),
            default_shell: None,
            memory_mode: default_memory_mode(),
            native_memory_enabled: false,
            native_memory_directory: None,
            memory_preference_dedup: false,
            memory_source_preferences: false,
            memory_cross_session: true,
            memory_scheduler: None,
            memory_reader: None,
            memory_embedding: None,
            memory_vector: None,
            memory_local_services: Default::default(),
            max_tokens: poem_config::schema::DEFAULT_MAX_TOKENS,
            working_directory: default_gui_working_directory(),
            default_work_directory: default_work_directory(),
            agent_display_names: std::collections::BTreeMap::new(),
            plugin_marketplace_url: None,
            plugin_marketplace_public_key: None,
            attachment_access_restricted: true,
            auto_persist_always_allow_terminal_commands: true,
            permission_rules: PermissionRule::defaults(),
            permission_response_timeout_secs: None,
            sandbox: default_sandbox_settings(),
            daily_stats: Vec::new(),
            prompt_templates: crate::commands::prompts::PromptTemplate::defaults(),
            language: "zh-CN".to_string(),
            temperature: None,
            top_p: None,
            timeout_ms: None,
            retry_count: None,
            retry_interval_ms: None,
            proxy_url: None,
            input_price_per_million: None,
            output_price_per_million: None,
        }
    }
}

fn default_work_directory() -> String {
    poem_gui_core::session::normalize_default_work_root("")
        .map(|path| path.display().to_string())
        .unwrap_or_default()
}

pub(crate) fn read_default_work_directory() -> Result<String, String> {
    let path = get_config_path();
    let raw = if path.is_file() {
        poem_config::loader::decode_settings_overlay(
            &fs::read_to_string(&path).map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?
    } else {
        serde_json::json!({})
    };
    let value = poem_config::settings_patch::extract(&raw);
    let configured = match value.get("default_work_directory") {
        Some(value) => value
            .as_str()
            .ok_or("default_work_directory must be text")?,
        None => "",
    };
    Ok(
        poem_gui_core::session::normalize_default_work_root(configured)?
            .display()
            .to_string(),
    )
}

fn default_gui_working_directory() -> String {
    poem_config::default_user_home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .to_string_lossy()
        .to_string()
}

fn normalize_required_working_directory(path: impl Into<String>) -> Result<String, String> {
    poem_gui_core::session::normalize_working_directory(Some(path.into()))?
        .ok_or_else(|| t_with_params("gui.workingDirectoryCannotBeEmpty", &[]))
}

#[cfg(test)]
fn normalize_optional_http_url(value: Option<String>) -> Result<Option<String>, String> {
    let Some(value) = value
        .map(|value| value.trim().trim_end_matches('/').to_string())
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    let parsed = url::Url::parse(&value)
        .map_err(|error| format!("invalid plugin marketplace URL: {error}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("plugin marketplace URL must use http or https".to_string());
    }
    Ok(Some(value))
}

/// 获取统一配置文件路径。
///
/// GUI 和 TUI 共用用户级 `~/.poem/settings.json`。
/// 路径解析优先级与 CLI 完全一致：环境变量 → 系统主目录。
pub fn get_config_path() -> PathBuf {
    poem_config::loader::user_settings_file_path()
}

/// Phase 1: 原子写入工具函数
pub fn atomic_write(path: &Path, content: &str) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("tmp");
    let tmp = parent.join(format!(".{}.tmp", file_name));
    fs::write(&tmp, content).map_err(|e| format!("Failed to write temp file: {}", e))?;
    fs::rename(&tmp, path).map_err(|e| format!("Failed to rename file: {}", e))
}

/// 加载完整配置（内部函数，供 core.rs 调用）。
///
/// 用户级 GUI 自有设置从与 TUI 共用的 `~/.poem/settings.json` 读取；
/// API/model/permission 等 runtime 配置再通过 TUI/CLI 的统一 loader 投影回来。
pub fn try_load_config_internal() -> Result<AppConfig, String> {
    let mut config = load_gui_config();
    // Shared runtime resolution is authoritative, including environment overrides.
    apply_shared_runtime_config_projection(&mut config)?;
    Ok(config)
}

pub fn load_config_internal() -> AppConfig {
    try_load_config_internal().unwrap_or_else(|error| {
        eprintln!("[config] strict runtime projection failed: {error}");
        load_gui_config()
    })
}

/// 从统一 settings.json 加载 GUI 运行所需配置。
fn load_gui_config() -> AppConfig {
    let mut config = load_global_gui_config();
    let default_work = config.default_work_directory.clone();
    if let Some(workspace_root) = load_workspace_gui_value(&config.working_directory) {
        apply_unified_settings_value(&mut config, &workspace_root);
    }
    config.default_work_directory = default_work;
    config
}

fn load_global_gui_config() -> AppConfig {
    // 1. 加载全局配置（兜底）
    let config_path = get_config_path();
    let mut config = AppConfig::default();

    if config_path.exists() {
        if let Ok(json) = fs::read_to_string(&config_path) {
            match poem_config::loader::decode_settings_overlay(&json) {
                Ok(root) => {
                    apply_unified_settings_value(&mut config, &root);
                    log_config_loaded_once("unified", &config_path);
                }
                Err(error) => {
                    println!(
                        "[config] Failed to parse unified settings {}: {}",
                        config_path.display(),
                        error
                    );
                }
            }
        }
    }

    config
}

fn apply_shared_runtime_config_projection(config: &mut AppConfig) -> Result<(), String> {
    // Configuration reads are side-effect free; overlay decoding supplies defaults.
    let resolved = poem_config::load_runtime_config(
        Path::new(&config.working_directory),
        None,
        poem_gui_core::query::cli_env_config_from_process(),
        poem_config::ConfigOverrides::default(),
    )
    .map_err(|error| format!("Failed to load shared TUI/CLI runtime config: {error}"))?;
    apply_project_config(config, &resolved.project);
    config.temperature = resolved.project.api.temperature.clone();
    config.top_p = resolved.project.api.top_p.clone();
    config.timeout_ms = resolved.project.api.timeout_ms.clone();
    config.retry_count = resolved.project.api.retry_count.clone();
    config.retry_interval_ms = resolved.project.api.retry_interval_ms.clone();
    config.proxy_url = resolved.project.api.proxy_url.clone();
    config.input_price_per_million = resolved.project.api.input_price_per_million.clone();
    config.output_price_per_million = resolved.project.api.output_price_per_million.clone();
    apply_standard_permissions(config, &resolved.project.permissions);
    config.sandbox = resolved
        .project
        .sandbox
        .unwrap_or_else(default_sandbox_settings);
    Ok(())
}

#[cfg(test)]
fn repair_missing_api_format(path: &Path) -> Result<bool, String> {
    if !path.is_file() {
        return Ok(false);
    }
    let mut changed = false;
    poem_config::commands::mutate_json_config_atomic(path, |root_object| {
        let provider = root_object
            .get("api")
            .and_then(serde_json::Value::as_object)
            .and_then(|api| api.get("provider"))
            .or_else(|| root_object.get("provider"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let base_url = root_object
            .get("api")
            .and_then(serde_json::Value::as_object)
            .and_then(|api| api.get("base_url").or_else(|| api.get("baseUrl")))
            .or_else(|| root_object.get("base_url"))
            .or_else(|| root_object.get("baseUrl"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let format = provider_protocol_format(provider, base_url);

        let has_legacy_api = has_legacy_top_level_api_fields(root_object);
        let missing_top_level_format = root_object
            .get("format")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .is_none_or(str::is_empty);
        changed = match root_object.get_mut("api") {
            Some(serde_json::Value::Object(api)) => {
                let missing = api
                    .get("format")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .is_none_or(str::is_empty);
                if missing {
                    api.insert("format".to_string(), serde_json::Value::String(format));
                }
                missing
            }
            None if has_legacy_api && missing_top_level_format => {
                root_object.insert("format".to_string(), serde_json::Value::String(format));
                true
            }
            _ => false,
        };

        Ok(())
    })
    .map_err(|error| error.to_string())?;
    Ok(changed)
}

#[cfg(test)]
fn has_legacy_top_level_api_fields(root: &serde_json::Map<String, serde_json::Value>) -> bool {
    [
        "api_key", "apiKey", "base_url", "baseUrl", "provider", "model",
    ]
    .iter()
    .any(|key| root.contains_key(*key))
}

/// 将 TUI 的 ProjectConfig 合并到 GUI 的 AppConfig
fn apply_project_config(config: &mut AppConfig, project: &poem_config::ProjectConfig) {
    // Show the effective shared memory policy, including legacy settings.
    let extra = &project.legacy_extra;
    if let Some(mode) = extra.get("memoryMode").and_then(serde_json::Value::as_str) {
        config.memory_mode = mode.to_string();
    }
    config.native_memory_enabled = project.memory.auto_memory_enabled.unwrap_or(false);
    config.native_memory_directory = project
        .memory
        .auto_memory_directory
        .as_ref()
        .map(|path| path.display().to_string());
    config.memory_local_services =
        poem_config::memos_local_services::MemosLocalServicesSettings::parse(
            extra.get("memoryLocalServices"),
        )
        .unwrap_or_default();
    config.memory_vector = extra
        .get("memoryVector")
        .filter(|value| !value.is_null())
        .cloned();
    config.memory_embedding = extra
        .get("memoryEmbedding")
        .filter(|v| !v.is_null())
        .cloned();
    config.memory_scheduler = extra
        .get("memoryScheduler")
        .filter(|v| !v.is_null())
        .cloned();
    config.memory_reader = extra.get("memoryReader").filter(|v| !v.is_null()).cloned();
    let api = &project.api;

    if let Some(timeout) = project.permissions.response_timeout_secs {
        config.permission_response_timeout_secs = Some(timeout.clamp(1, 86_400));
    }

    // .poemrc.json 中有值则覆盖 GUI 配置（TUI 配置优先）
    if let Some(ref key) = api.api_key {
        if !key.is_empty() {
            config.api_key = key.clone();
        }
    }
    if let Some(ref url) = api.base_url {
        if !url.is_empty() {
            config.base_url = url.clone();
        }
    }
    if let Some(ref provider) = api.provider {
        if !provider.is_empty() {
            config.provider = provider.clone();
        }
    }
    if let Some(ref model) = api.model {
        if !model.is_empty() {
            config.model = model.clone();
        }
    }
    if let Some(max_tokens) = api.max_tokens {
        config.max_tokens = max_tokens;
    }
    if let Some(t) = api.temperature {
        config.temperature = Some(t);
    }
    if let Some(p) = api.top_p {
        config.top_p = Some(p);
    }
    if let Some(t) = api.timeout_ms {
        config.timeout_ms = Some(t);
    }
    if let Some(r) = api.retry_count {
        config.retry_count = Some(r);
    }
    if let Some(i) = api.retry_interval_ms {
        config.retry_interval_ms = Some(i);
    }
    if let Some(ref u) = api.proxy_url {
        if !u.is_empty() {
            config.proxy_url = Some(u.clone());
        }
    }
    if let Some(value) = api.input_price_per_million {
        config.input_price_per_million = Some(value);
    }
    if let Some(value) = api.output_price_per_million {
        config.output_price_per_million = Some(value);
    }
    if !project.language.trim().is_empty() {
        config.language = project.language.clone();
    }
    if let Some(theme) = project
        .theme
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        config.theme = theme.to_string();
    }
}

/// 保存完整配置到 GUI/TUI 共用的 `~/.poem/settings.json`。
#[cfg(test)]
pub fn save_config_internal(config: &AppConfig) -> Result<(), String> {
    let settings_path = get_config_path();
    poem_config::commands::mutate_json_config_atomic(&settings_path, |root| {
        let mut value = serde_json::Value::Object(std::mem::take(root));
        write_unified_settings_value(config, &mut value);
        validate_unified_settings_value(config, &value)?;
        let Some(updated) = value.as_object_mut() else {
            return Err(poem_config::ConfigError::InvalidField {
                field: "json".to_string(),
                reason: t_with_params("gui.unifiedSettingsRootNotObject", &[]),
            });
        };
        *root = std::mem::take(updated);
        Ok(())
    })
    .map_err(|error| error.to_string())?;
    poem_config::clear_global_cache();
    // Advance the shared permission generation so existing GUI session grants
    // cannot bypass newly persisted allow/deny/ask settings.
    poem_gui_core::runtime::bump_permission_config_epoch();
    println!(
        "[config] Saved unified settings to: {}",
        settings_path.display()
    );
    Ok(())
}

pub(super) fn validate_unified_settings_value(
    config: &AppConfig,
    value: &serde_json::Value,
) -> Result<(), poem_config::ConfigError> {
    let source =
        serde_json::to_string(value).map_err(|error| poem_config::ConfigError::InvalidField {
            field: "json".to_string(),
            reason: t_with_params(
                "gui.serializeUnifiedSettingsFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    let parsed = poem_config::ProjectConfig::parse_legacy_json_sample(&source)?;
    if config.sandbox.is_object()
        && config
            .sandbox
            .as_object()
            .is_some_and(|sandbox| !sandbox.is_empty())
        && parsed.sandbox.is_none()
    {
        return Err(poem_config::ConfigError::InvalidField {
            field: "sandbox".to_string(),
            reason: t_with_params("gui.sandboxConfigContainsInvalidFieldType", &[]),
        });
    }
    let sandbox_options = poem_shell::SandboxExecutionOptions::from_resolved_settings(
        Some(&config.sandbox),
        std::path::Path::new(&config.working_directory),
    )
    .map_err(|reason| poem_config::ConfigError::InvalidField {
        field: "sandbox".into(),
        reason,
    })?;
    if sandbox_options.enabled
        && sandbox_options.fail_if_unavailable
        && !sandbox_options.allow_unsandboxed_commands
    {
        poem_shell::SandboxManager::new()
            .policy_preflight(&sandbox_options.policy)
            .map_err(|error| poem_config::ConfigError::InvalidField {
                field: "sandbox".into(),
                reason: error.to_string(),
            })?;
    }
    if config
        .sandbox
        .get("enabled")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
        && config
            .sandbox
            .pointer("/network/allowUnixSockets")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|sockets| !sockets.is_empty())
    {
        return Err(poem_config::ConfigError::InvalidField {
            field: "sandbox.network.allowUnixSockets".into(),
            reason: "Unix socket allowlists are not implemented by this sandbox runtime".into(),
        });
    }
    Ok(())
}

fn apply_unified_settings_value(config: &mut AppConfig, root: &serde_json::Value) {
    let Ok(mut value) = serde_json::to_value(&*config) else {
        return;
    };
    poem_config::settings_patch::merge_overlay(&mut value, root);
    if let Ok(updated) = serde_json::from_value(value) {
        *config = updated;
    }
    if let Ok(project) = poem_config::loader::project_from_settings_overlay(root) {
        apply_standard_permissions(config, &project.permissions);
    }
    let gui = root.get("gui").unwrap_or(&serde_json::Value::Null);
    apply_json_vec_field(gui, "daily_stats", &mut config.daily_stats);
    apply_json_vec_field(gui, "prompt_templates", &mut config.prompt_templates);
}

#[cfg(test)]
fn provider_protocol_format(provider: &str, base_url: &str) -> String {
    let provider = provider.trim().to_ascii_lowercase();
    let base_url = base_url.trim().to_ascii_lowercase();
    // Explicit provider choice from the settings dropdown always wins; the
    // base-URL heuristic is only a fallback for `auto`/unknown values.
    match provider.as_str() {
        "responses" | "openai-responses" | "openai_responses" => return "responses".to_string(),
        "anthropic" | "claude" => return "anthropic".to_string(),
        "openai" | "azure-openai" | "openai-compatible" | "ollama" | "deepseek" => {
            return "openai".to_string();
        }
        _ => {}
    }
    // Auto / unknown provider: infer from the base URL path suffix.
    if base_url.contains("/v1/responses") {
        "responses".to_string()
    } else if base_url.contains("/messages") || base_url.contains("anthropic") {
        "anthropic".to_string()
    } else {
        "auto".to_string()
    }
}

#[cfg(test)]
fn write_unified_settings_value(config: &AppConfig, root: &mut serde_json::Value) {
    if !root.is_object() {
        *root = serde_json::json!({});
    }

    let mut api = root.get("api").cloned().unwrap_or(serde_json::json!({}));
    if !api.is_object() {
        api = serde_json::json!({});
    }
    let serde_json::Value::Object(api_obj) = &mut api else {
        return;
    };
    upsert_or_remove_string(api_obj, "api_key", &config.api_key);
    upsert_or_remove_string(api_obj, "base_url", &config.base_url);
    upsert_or_remove_string(api_obj, "provider", &config.provider);
    let api_format = provider_protocol_format(&config.provider, &config.base_url);
    upsert_or_remove_string(api_obj, "format", &api_format);
    upsert_or_remove_string(api_obj, "model", &config.model);
    api_obj.insert(
        "max_tokens".to_string(),
        serde_json::Value::Number(serde_json::Number::from(config.max_tokens)),
    );
    upsert_or_remove_json(api_obj, "temperature", config.temperature);
    upsert_or_remove_json(api_obj, "top_p", config.top_p);
    upsert_or_remove_json(api_obj, "timeout_ms", config.timeout_ms);
    upsert_or_remove_json(api_obj, "retry_count", config.retry_count);
    upsert_or_remove_json(api_obj, "retry_interval_ms", config.retry_interval_ms);
    upsert_or_remove_json(
        api_obj,
        "input_price_per_million",
        config.input_price_per_million,
    );
    upsert_or_remove_json(
        api_obj,
        "output_price_per_million",
        config.output_price_per_million,
    );
    match config
        .proxy_url
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(value) => {
            api_obj.insert(
                "proxy_url".to_string(),
                serde_json::Value::String(value.to_string()),
            );
        }
        None => {
            api_obj.remove("proxy_url");
            api_obj.remove("proxy");
        }
    }
    if let Some(value) = config
        .proxy_url
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        api_obj.insert(
            "proxy".to_string(),
            serde_json::Value::String(value.to_string()),
        );
    }

    if let Some(object) = root.as_object_mut() {
        for field in [
            "base_url",
            "api_key",
            "max_tokens",
            "top_p",
            "timeout_ms",
            "retry_count",
            "retry_interval_ms",
            "proxy_url",
        ] {
            let value = object
                .get("api")
                .and_then(|api| api.get(field))
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            poem_config::commands::sync_api_field_aliases(object, field, value);
        }
    }
    let existing_gui = root.get("gui").cloned();
    let serde_json::Value::Object(root_obj) = root else {
        return;
    };
    upsert_or_remove_optional_string(
        root_obj,
        "pluginMarketplaceUrl",
        config.plugin_marketplace_url.as_deref(),
    );
    upsert_or_remove_optional_string(
        root_obj,
        "pluginMarketplacePublicKey",
        config.plugin_marketplace_public_key.as_deref(),
    );
    let (allow, deny, ask) =
        permissions_config::standard_permission_rule_sets(&config.permission_rules);
    let mut permissions = root_obj
        .get("permissions")
        .cloned()
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    let serde_json::Value::Object(permissions_obj) = &mut permissions else {
        return;
    };
    permissions_obj.insert("allow".to_string(), serde_json::json!(allow));
    permissions_obj.insert("deny".to_string(), serde_json::json!(deny));
    permissions_obj.insert("ask".to_string(), serde_json::json!(ask));
    match config.permission_response_timeout_secs {
        Some(timeout) => {
            permissions_obj.insert(
                "response_timeout_secs".to_string(),
                serde_json::json!(timeout.clamp(1, 86_400)),
            );
        }
        None => {
            permissions_obj.remove("response_timeout_secs");
            permissions_obj.remove("responseTimeoutSecs");
            permissions_obj.remove("permissionResponseTimeoutSecs");
        }
    }
    root_obj.insert("permissions".to_string(), permissions);
    root_obj.insert("sandbox".to_string(), config.sandbox.clone());
    root_obj.insert("language".to_string(), serde_json::json!(config.language));
    root_obj.insert("theme".to_string(), serde_json::json!(config.theme));
    root_obj.insert(
        "customReasoningEffort".into(),
        serde_json::json!(config.custom_reasoning_effort),
    );
    root_obj.insert(
        "runtimePreferences".into(),
        config.runtime_preferences.clone(),
    );
    root_obj.insert(
        "defaultShell".into(),
        serde_json::json!(config.default_shell),
    );
    root_obj.insert(
        "memoryVector".into(),
        serde_json::json!(config.memory_vector),
    );
    if let Some(value) = &config.memory_reader {
        root_obj.insert("memoryReader".into(), value.clone());
    } else {
        root_obj.remove("memoryReader");
    }
    root_obj.insert(
        "memoryEmbedding".into(),
        serde_json::json!(config.memory_embedding),
    );
    root_obj.insert(
        "memoryPreferenceDedup".into(),
        serde_json::json!(config.memory_preference_dedup),
    );
    root_obj.insert(
        "memorySourcePreferences".into(),
        serde_json::json!(config.memory_source_preferences),
    );
    root_obj.insert("memoryMode".into(), serde_json::json!(config.memory_mode));
    root_obj.insert(
        "memoryLocalServices".into(),
        serde_json::json!(config.memory_local_services),
    );
    root_obj.insert(
        "memoryCrossSession".into(),
        serde_json::json!(config.memory_cross_session),
    );
    if let Some(value) = &config.memory_scheduler {
        root_obj.insert("memoryScheduler".into(), value.clone());
    } else {
        root_obj.remove("memoryScheduler");
    }
    root_obj.insert("api".to_string(), api);
    root_obj.insert(
        "gui".to_string(),
        build_gui_settings_value(config, existing_gui.as_ref()),
    );
}

fn apply_standard_permissions(
    config: &mut AppConfig,
    permissions: &poem_config::PermissionsConfig,
) {
    permissions_config::apply_standard_permissions(&mut config.permission_rules, permissions);
}

#[cfg(test)]
fn build_gui_settings_value(
    config: &AppConfig,
    existing: Option<&serde_json::Value>,
) -> serde_json::Value {
    let mut gui = existing.cloned().unwrap_or_else(|| serde_json::json!({}));
    if !gui.is_object() {
        gui = serde_json::json!({});
    }
    let serde_json::Value::Object(gui_obj) = &mut gui else {
        return serde_json::json!({});
    };
    gui_obj.insert(
        "working_directory".to_string(),
        serde_json::json!(config.working_directory),
    );
    gui_obj.insert("appearance".to_string(), config.appearance.clone());
    gui_obj.remove("network_restricted");
    gui_obj.insert(
        "attachment_access_restricted".to_string(),
        serde_json::json!(config.attachment_access_restricted),
    );
    gui_obj.remove("sandbox_enabled");
    gui_obj.remove("auto_approve_safe_tools");
    gui_obj.insert(
        "auto_persist_always_allow_terminal_commands".to_string(),
        serde_json::json!(config.auto_persist_always_allow_terminal_commands),
    );
    gui_obj.remove("skills");
    gui_obj.remove("permission_rules");
    gui_obj.remove("agents");
    gui_obj.insert(
        "daily_stats".to_string(),
        serde_json::json!(config.daily_stats),
    );
    gui_obj.insert(
        "prompt_templates".to_string(),
        serde_json::json!(config.prompt_templates),
    );
    gui
}

fn apply_json_vec_field<T>(source: &serde_json::Value, key: &str, target: &mut Vec<T>)
where
    T: for<'de> Deserialize<'de>,
{
    if let Some(value) = source.get(key) {
        if let Ok(items) = serde_json::from_value::<Vec<T>>(value.clone()) {
            *target = items;
        }
    }
}

#[cfg(test)]
fn upsert_or_remove_string(
    object: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: &str,
) {
    let value = value.trim();
    if value.is_empty() {
        object.remove(key);
    } else {
        object.insert(
            key.to_string(),
            serde_json::Value::String(value.to_string()),
        );
    }
}

#[cfg(test)]
fn upsert_or_remove_optional_string(
    object: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: Option<&str>,
) {
    match value.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => {
            object.insert(
                key.to_string(),
                serde_json::Value::String(value.to_string()),
            );
        }
        None => {
            object.remove(key);
        }
    }
}

#[cfg(test)]
fn upsert_or_remove_json<T: serde::Serialize>(
    object: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: Option<T>,
) {
    match value {
        Some(value) => {
            object.insert(key.to_string(), serde_json::json!(value));
        }
        None => {
            object.remove(key);
        }
    }
}

// ============ 数据结构定义 ============

/// Skill 信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Skill {
    pub id: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub source_file: Option<String>,
}

impl Skill {
    pub fn defaults() -> Vec<Skill> {
        discover_runtime_skills(None).unwrap_or_default()
    }
}

fn skill_source_label(source: poem_skills::SkillLoadedFrom) -> String {
    match source {
        poem_skills::SkillLoadedFrom::Skills => "skills",
        poem_skills::SkillLoadedFrom::Plugin => "plugin",
        poem_skills::SkillLoadedFrom::CommandsDeprecated => "commands",
        poem_skills::SkillLoadedFrom::Mcp => "mcp",
        poem_skills::SkillLoadedFrom::Unknown => "unknown",
    }
    .to_string()
}

fn load_skill_catalog_for_config(
    config: Option<&AppConfig>,
) -> Result<poem_skills::SkillCatalog, String> {
    let owned;
    let config = match config {
        Some(config) => config,
        None => {
            owned = try_load_config_internal()?;
            &owned
        }
    };
    let context = cli_context_for_app_config(config)?;
    Ok(poem_cli::runtime::load_skill_catalog_for_runtime_with_live_mcp(&context))
}

pub(crate) fn cli_context_for_app_config(
    config: &AppConfig,
) -> Result<poem_cli::CliContext, String> {
    let working_directory = PathBuf::from(&config.working_directory);
    let mut context = poem_gui_core::query::load_cli_context_for_gui_workspace(&working_directory)
        .map_err(|error| {
            t_with_params(
                "gui.loadSharedTuiCliRuntimeConfigFailed",
                &[("error", &error.to_string())],
            )
        })?;
    // 桌面端：所有已启用插件的 MCP 服务随应用自启动（连接并启用），不只是软件类型插件。
    context
        .config
        .insert(poem_cli::runtime::PLUGIN_AUTOSTART_KEY.into(), "all".into());
    // 插件管理里的“连接并启用”不在某个查询内：补上应用内审批弹窗，避免 Computer Use 回退到系统弹窗。
    if context.mcp_elicitation_runtime.is_none() {
        context.mcp_elicitation_runtime =
            crate::commands::ask_user_question::app_elicitation_runtime();
    }
    Ok(context)
}

pub fn discover_runtime_poem_skills(config: &AppConfig) -> Result<Vec<poem_skills::Skill>, String> {
    Ok(load_skill_catalog_for_config(Some(config))?.skills)
}

pub fn discover_runtime_skills(config: Option<&AppConfig>) -> Result<Vec<Skill>, String> {
    let catalog = load_skill_catalog_for_config(config)?;
    let mut skills: Vec<Skill> = catalog
        .skills
        .into_iter()
        .map(|skill| {
            let id = skill.name.clone();
            Skill {
                id: id.clone(),
                name: skill
                    .display_name
                    .clone()
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| skill.name.clone()),
                description: if skill.description.trim().is_empty() {
                    t_with_params("gui.noDescription", &[])
                } else {
                    skill.description.clone()
                },
                enabled: skill.is_enabled,
                source: Some(
                    if matches!(
                        skill.scope,
                        poem_skills::SkillScope::System | poem_skills::SkillScope::Admin
                    ) {
                        "builtin".into()
                    } else {
                        skill_source_label(skill.loaded_from)
                    },
                ),
                source_file: skill.source_file.or(skill.path),
            }
        })
        .collect();
    skills.sort_by(|left, right| left.id.cmp(&right.id));
    skills.dedup_by(|left, right| left.id == right.id);

    skills.sort_by(|a, b| a.source.cmp(&b.source).then_with(|| a.name.cmp(&b.name)));
    Ok(skills)
}

pub type McpServer = poem_gui_core::mcp::GuiMcpServer;

/// Agent 配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentConfig {
    pub id: String,
    pub name: String,
    pub model: String,
    pub system_prompt: String,
    pub enabled: bool,
}

impl AgentConfig {
    pub fn defaults() -> Vec<AgentConfig> {
        Vec::new()
    }
}

/// 使用统计（汇总）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageStats {
    pub total_requests: u64,
    pub total_tokens: u64,
    pub total_cost: f64,
    pub requests_today: u64,
    pub tokens_today: u64,
    pub cost_today: f64,
}

impl Default for UsageStats {
    fn default() -> Self {
        Self {
            total_requests: 0,
            total_tokens: 0,
            total_cost: 0.0,
            requests_today: 0,
            tokens_today: 0,
            cost_today: 0.0,
        }
    }
}

/// Phase 2: 每日统计
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyStat {
    pub date: String, // "2026-07-04"
    pub requests: u64,
    pub tokens: u64,
    pub cost: f64,
}

/// 后端模型目录项，供 GUI 设置页展示。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelCatalogItem {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub description: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderCatalogItem {
    pub id: String,
    pub name: String,
    pub default_base_url: String,
    pub models: Vec<ModelCatalogItem>,
}

// ============ 基础配置命令 ============

#[tauri::command]
pub fn init() -> Result<(), String> {
    Ok(())
}

#[derive(Serialize)]
pub struct SettingsSnapshot {
    config: AppConfig,
    sources: Vec<String>,
    has_workspace_config: bool,
    workspace: String,
}

fn settings_workspace(state: &crate::GuiState) -> PathBuf {
    state
        .runtime
        .session_handler
        .get_current_session()
        .and_then(|session| session.working_directory)
        .map(PathBuf::from)
        .unwrap_or_else(|| state.runtime.working_directory())
}

fn settings_files(workspace: &Path) -> Vec<PathBuf> {
    poem_config::loader::editable_settings_files(workspace)
}

fn editable_settings(workspace: &Path) -> Result<SettingsSnapshot, String> {
    let mut config = AppConfig::default();
    let mut value = serde_json::to_value(&config).map_err(|error| error.to_string())?;
    let mut sources = Vec::new();
    for path in settings_files(workspace) {
        if !path.is_file() {
            continue;
        }
        let mut root = poem_config::loader::decode_settings_overlay(
            &fs::read_to_string(&path).map_err(|error| error.to_string())?,
        )
        .map_err(|error| format!("{}: {error}", path.display()))?;
        // 工作区文件不可信：与运行时读取一致，先剥离 UserOnly 项，设置页才不会显示不会生效的值。
        if path != get_config_path() {
            poem_config::scope_registry::filter_workspace_overlay(&mut root);
        }
        poem_config::settings_patch::merge_overlay(&mut value, &root);
        if root.get("permissions").is_some() {
            if let Ok(project) = poem_config::loader::project_from_settings_overlay(&root) {
                apply_standard_permissions(&mut config, &project.permissions);
            }
        }
        sources.push(path.display().to_string());
    }
    value["memory_local_services"] =
        serde_json::to_value(read_global_local_services()?).map_err(|error| error.to_string())?;
    let permissions = config.permission_rules;
    config = serde_json::from_value(value).map_err(|error| error.to_string())?;
    config.permission_rules = permissions;
    config.default_work_directory = read_default_work_directory()?;
    Ok(SettingsSnapshot {
        config,
        has_workspace_config: sources
            .iter()
            .any(|path| Path::new(path) != get_config_path()),
        sources,
        workspace: workspace.display().to_string(),
    })
}

#[tauri::command(async)]
pub fn get_settings_config(
    working_directory: Option<String>,
    state: State<'_, crate::GuiState>,
) -> Result<SettingsSnapshot, String> {
    let workspace = working_directory
        .filter(|path| !path.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| settings_workspace(&state));
    if !workspace.is_absolute() {
        return Err("settings workspace must be absolute".into());
    }
    editable_settings(&workspace)
}

#[derive(Serialize)]
pub struct SettingsCommit {
    path: String,
    application: &'static str,
}

#[tauri::command(async)]
pub fn patch_settings(
    mut updates: serde_json::Value,
    scope: String,
    working_directory: String,
    state: State<'_, crate::GuiState>,
) -> Result<SettingsCommit, String> {
    let workspace = PathBuf::from(normalize_required_working_directory(working_directory)?);
    if let Some(directory) = updates.get_mut("working_directory") {
        *directory = serde_json::json!(normalize_required_working_directory(
            directory
                .as_str()
                .ok_or("working_directory must be text")?
                .to_string()
        )?);
    }
    if let Some(directory) = updates.get_mut("default_work_directory") {
        let path = directory
            .as_str()
            .ok_or("default_work_directory must be text")?;
        *directory = serde_json::json!(
            poem_gui_core::session::normalize_default_work_root(path)?
                .display()
                .to_string()
        );
    }
    if updates
        .get("memory_mode")
        .and_then(serde_json::Value::as_str)
        == Some("memos")
    {
        let context = poem_gui_core::query::load_cli_context_for_gui_workspace(&workspace)
            .map_err(|error| error.to_string())?;
        let session = state
            .runtime
            .session_handler
            .get_current_session()
            .map(|session| session.id)
            .unwrap_or_else(|| "memos-initialization".into());
        let session = poem_protocol::SessionId::new(session).map_err(|error| error.to_string())?;
        // Prepare first: a failure must not persist an enabled-but-unusable mode.
        poem_cli::memory::initialize_memos_workspace(&context, &session)
            .map_err(|error| format!("MemOS 初始化失败，未保存记忆模式：{error}"))?;
    }
    let committed = write_settings_patch(&updates, &scope, &workspace)?;
    // Existing chats retain their workspace. Background/query contexts reload
    // persisted policy on their next execution; do not block UI on worker joins.
    if updates.get("working_directory").is_some()
        && state
            .runtime
            .session_handler
            .get_current_session()
            .is_none()
    {
        if let Some(directory) = updates["working_directory"].as_str() {
            state
                .runtime
                .set_working_directory(PathBuf::from(directory));
            state
                .agent_bridge
                .set_working_directory(directory.to_string());
        }
    }
    Ok(committed)
}

pub(crate) fn read_global_local_services()
-> Result<poem_config::memos_local_services::MemosLocalServicesSettings, String> {
    let path = get_config_path();
    if !path.is_file() {
        return Ok(Default::default());
    }
    let root = poem_config::loader::decode_settings_overlay(
        &fs::read_to_string(&path).map_err(|error| error.to_string())?,
    )
    .map_err(|error| format!("{}: {error}", path.display()))?;
    poem_config::memos_local_services::MemosLocalServicesSettings::parse(
        root.get("memoryLocalServices"),
    )
}

/// 字段保存范围的唯一来源在 `poem_config::scope_registry`（loader 的读取过滤也用它）。
/// 这里只保留 GUI 保存侧的引用，避免两处各自维护字段列表。
pub(crate) use poem_config::scope_registry::{FieldScope, field_scope};

/// 把沙箱对象展开成点号路径（`sandbox.filesystem.denyRead`）。数组与标量都是叶子；空对象不产生路径。
fn flatten_sandbox_paths(
    object: &serde_json::Map<String, serde_json::Value>,
    prefix: &str,
    out: &mut Vec<String>,
) {
    for (key, value) in object {
        let path = format!("{prefix}.{key}");
        match value.as_object() {
            Some(child) if !child.is_empty() => flatten_sandbox_paths(child, &path, out),
            _ => out.push(path),
        }
    }
}

/// 按字段范围表决定这次保存实际落在哪一层，返回 `"user"` 或 `"workspace"`。
///
/// - 工作区请求里只有一个 UserOnly 字段时落到用户级（与原插件市场地址的行为一致）；
/// - UserOnly 字段与其它字段混合时直接报错并点出字段名，不拆分；
/// - 未登记的字段不能写入工作区；
/// - TightenOnly 字段在工作区只能收紧。
pub(crate) fn resolve_patch_scope(
    updates: &serde_json::Value,
    scope: &str,
) -> Result<&'static str, String> {
    match scope {
        "user" | "workspace" => {}
        _ => return Err("scope must be user or workspace".into()),
    }
    let Some(object) = updates.as_object() else {
        return Err("设置更新内容必须是对象".into());
    };
    // 与原行为保持一致：本地依赖开关在任何范围都必须单独保存；默认工作路径在非用户级时必须单独保存。
    if object.contains_key("memory_local_services") && object.len() != 1 {
        return Err("本地依赖开关必须单独保存到用户设置".into());
    }
    if object.contains_key("default_work_directory") && scope != "user" && object.len() != 1 {
        return Err("默认工作路径需要单独保存到用户设置".into());
    }
    if scope == "user" {
        return Ok("user");
    }
    // 沙箱按子路径判断：展开成点号路径后与顶层字段用同一套规则。
    let mut paths: Vec<String> = Vec::new();
    for (key, value) in object {
        if key == "sandbox" {
            if let Some(sandbox) = value.as_object() {
                flatten_sandbox_paths(sandbox, "sandbox", &mut paths);
            } else {
                return Err("沙箱设置必须是对象".into());
            }
        } else {
            paths.push(key.clone());
        }
    }
    let user_only: Vec<&str> = paths
        .iter()
        .map(String::as_str)
        .filter(|path| field_scope(path) == Some(FieldScope::UserOnly))
        .collect();
    if !user_only.is_empty() {
        // 只有一个顶层键，且它的全部路径都是 UserOnly（例如只改 sandbox.enabled）时落到用户级。
        if object.len() == 1 && user_only.len() == paths.len() {
            return Ok("user");
        }
        return Err(format!(
            "{} 只能单独保存到用户设置，不能和其它字段一起写入工作区",
            user_only.join("、")
        ));
    }
    if let Some(path) = paths.iter().find(|path| field_scope(path).is_none()) {
        return Err(format!("字段 {path} 没有登记保存范围，不能写入工作区"));
    }
    if object
        .get("attachment_access_restricted")
        .and_then(serde_json::Value::as_bool)
        == Some(false)
        && load_global_gui_config().attachment_access_restricted
    {
        return Err("附件访问限制只能在用户设置里关闭，工作区只能收紧".into());
    }
    Ok("workspace")
}

pub(crate) fn write_settings_patch(
    updates: &serde_json::Value,
    scope: &str,
    workspace: &Path,
) -> Result<SettingsCommit, String> {
    // Bundled processes belong to the application, never an individual chat.
    let scope = resolve_patch_scope(updates, scope)?;
    let path = match scope {
        "user" => get_config_path(),
        "workspace" => poem_config::loader::editable_local_settings_path(workspace),
        _ => return Err("scope must be user or workspace".into()),
    };
    // Lower precedence files form the validation baseline. The locked target
    // remains authoritative and higher precedence workspace files cannot make
    // an otherwise invalid user-level write appear valid.
    let mut inherited = serde_json::to_value(AppConfig::default()).map_err(|e| e.to_string())?;
    for source in settings_files(workspace) {
        if source == path {
            break;
        }
        if source.is_file() {
            let raw = poem_config::loader::decode_settings_overlay(
                &fs::read_to_string(&source).map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            poem_config::settings_patch::merge_overlay(&mut inherited, &raw);
        }
    }
    // 工作区里的沙箱只能携带 TightenOnly 子项（拒绝路径、档位）。UserOnly 子项被改动时直接报错并点出路径，
    // 与未改动的值一起保存时则不写入工作区（整块保存语义保留，但不把用户级值复制进仓库）。
    let mut updates_owned = updates.clone();
    if scope == "workspace" {
        if let Some(sandbox) = updates.get("sandbox") {
            let inherited_sandbox = inherited
                .get("sandbox")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            let (clean, changed) =
                poem_config::scope_registry::sanitize_sandbox_save(sandbox, &inherited_sandbox)?;
            if !changed.is_empty() {
                return Err(format!(
                    "{} 只能单独保存到用户设置，不能写入工作区",
                    changed.join("、")
                ));
            }
            updates_owned["sandbox"] = clean;
        }
    }
    let updates = &updates_owned;
    poem_config::commands::mutate_json_config_atomic(&path, |root| {
        let mut candidate = serde_json::Value::Object(root.clone());
        poem_config::settings_patch::apply_with_base(&mut candidate, updates, &inherited).map_err(
            |reason| poem_config::ConfigError::InvalidField {
                field: "settings".into(),
                reason,
            },
        )?;
        let mut editable = serde_json::to_value(AppConfig::default()).map_err(|error| {
            poem_config::ConfigError::InvalidField {
                field: "settings".into(),
                reason: error.to_string(),
            }
        })?;
        poem_config::settings_patch::merge(
            &mut editable,
            &poem_config::settings_patch::extract(&candidate),
        );
        let config: AppConfig = serde_json::from_value(editable).map_err(|error| {
            poem_config::ConfigError::InvalidField {
                field: "settings".into(),
                reason: error.to_string(),
            }
        })?;
        if updates.get("sandbox").is_some() {
            validate_unified_settings_value(
                &config,
                &serde_json::json!({"sandbox":config.sandbox}),
            )?;
        }
        *root = candidate.as_object().unwrap().clone();
        Ok(())
    })
    .map_err(|error| error.to_string())?;
    poem_config::clear_global_cache();
    poem_gui_core::runtime::bump_permission_config_epoch();
    Ok(SettingsCommit {
        path: path.display().to_string(),
        application: if updates.get("memory_local_services").is_some() {
            "restart"
        } else {
            "next_query"
        },
    })
}

pub(crate) fn read_editable_settings(workspace: &Path) -> Result<AppConfig, String> {
    editable_settings(workspace).map(|snapshot| snapshot.config)
}

fn gui_collection_defaults(key: &str) -> serde_json::Value {
    if key == "prompt_templates" {
        serde_json::to_value(super::prompts::PromptTemplate::defaults())
            .expect("template defaults serialize")
    } else {
        serde_json::json!([])
    }
}

pub(crate) fn read_gui_items<T: serde::de::DeserializeOwned>(key: &str) -> Result<Vec<T>, String> {
    if !matches!(key, "daily_stats" | "prompt_templates") {
        return Err("unknown GUI collection".into());
    }
    let path = get_config_path();
    let root = if path.is_file() {
        poem_config::loader::decode_settings_overlay(
            &fs::read_to_string(path).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?
    } else {
        serde_json::json!({})
    };
    serde_json::from_value(
        root.get("gui")
            .and_then(|gui| gui.get(key))
            .cloned()
            .unwrap_or_else(|| gui_collection_defaults(key)),
    )
    .map_err(|e| e.to_string())
}

pub(crate) fn mutate_gui_items<T, R>(
    key: &str,
    update: impl FnOnce(&mut Vec<T>) -> R,
) -> Result<R, String>
where
    T: serde::de::DeserializeOwned + Serialize,
{
    if !matches!(key, "daily_stats" | "prompt_templates") {
        return Err("unknown GUI collection".into());
    }
    let mut result = None;
    poem_config::commands::mutate_json_config_atomic(&get_config_path(), |root| {
        let gui = root.entry("gui").or_insert_with(|| serde_json::json!({}));
        let gui = gui
            .as_object_mut()
            .ok_or_else(|| poem_config::ConfigError::InvalidField {
                field: "gui".into(),
                reason: "expected object".into(),
            })?;
        let mut items: Vec<T> = match gui.get(key) {
            Some(value) => serde_json::from_value(value.clone()).map_err(|error| {
                poem_config::ConfigError::InvalidField {
                    field: key.into(),
                    reason: error.to_string(),
                }
            })?,
            None => serde_json::from_value(gui_collection_defaults(key)).map_err(|error| {
                poem_config::ConfigError::InvalidField {
                    field: key.into(),
                    reason: error.to_string(),
                }
            })?,
        };
        result = Some(update(&mut items));
        gui.insert(
            key.into(),
            serde_json::to_value(items).map_err(|error| {
                poem_config::ConfigError::InvalidField {
                    field: key.into(),
                    reason: error.to_string(),
                }
            })?,
        );
        Ok(())
    })
    .map_err(|error| error.to_string())?;
    poem_config::clear_global_cache();
    result.ok_or_else(|| "collection update did not commit".into())
}

#[tauri::command]
pub fn list_api_profiles() -> Result<Vec<ApiProfile>, String> {
    let mut profiles = read_api_profiles()?;
    // Preserve existing installations: a profile already present in effective
    // settings was previously the active provider before explicit enabled state
    // existed. Mark only that exact provider as enabled during migration.
    if let Ok(config) = try_load_config_internal()
        && let Some(profile) = profiles.iter_mut().find(|profile| {
            !profile.enabled
                && profile.api_key == config.api_key
                && profile.base_url.trim_end_matches('/')
                    == config.base_url.trim().trim_end_matches('/')
                && profile.provider == config.provider
                && profile.model == config.model
        })
    {
        profile.enabled = true;
        profile.updated_at = chrono::Utc::now().timestamp();
        write_api_profiles(&profiles)?;
    }
    Ok(profiles)
}

pub fn api_profile_by_id(id: &str) -> Result<ApiProfile, String> {
    read_api_profiles()?
        .into_iter()
        .find(|profile| profile.id == id)
        .ok_or_else(|| "API 配置不存在".to_string())
}

#[tauri::command]
pub fn save_api_profile(mut profile: ApiProfile) -> Result<ApiProfile, String> {
    if profile.name.trim().is_empty() {
        return Err("API 配置名称不能为空".into());
    }
    if profile.base_url.trim().is_empty() {
        return Err("API 地址不能为空".into());
    }
    if profile.api_key.trim().is_empty() {
        return Err("API Key 不能为空".into());
    }
    profile.name = profile.name.trim().to_string();
    profile.api_key = profile.api_key.trim().to_string();
    profile.base_url = profile.base_url.trim().trim_end_matches('/').to_string();
    // Provider identifiers are runtime protocol selectors and custom provider
    // names are valid (for example, OpenAI-compatible gateways). Preserve them
    // instead of silently rewriting unknown values to `openai`.
    profile.provider = profile.provider.trim().to_ascii_lowercase();
    if profile.provider.is_empty() {
        profile.provider = default_api_provider();
    }
    profile.model = profile.model.trim().to_string();
    let mut models = profile
        .models
        .into_iter()
        .map(|model| model.trim().to_string())
        .filter(|model| !model.is_empty())
        .collect::<Vec<_>>();
    if !profile.model.is_empty() && !models.iter().any(|model| model == &profile.model) {
        models.insert(0, profile.model.clone());
    }
    let mut seen_models = std::collections::HashSet::new();
    models.retain(|model| seen_models.insert(model.clone()));
    if profile.model.is_empty() {
        profile.model = models.first().cloned().unwrap_or_default();
    }
    profile.models = models;
    // Migrate legacy profile-level generation settings into the selected
    // model, without overwriting explicit per-model values.
    if !profile.model.is_empty() && !profile.model_settings.contains_key(&profile.model) {
        let settings = profile
            .model_settings
            .entry(profile.model.clone())
            .or_default();
        if settings.max_tokens.is_none() {
            settings.max_tokens = Some(profile.max_tokens);
        }
        if settings.temperature.is_none() {
            settings.temperature = profile.temperature;
        }
        if settings.top_p.is_none() {
            settings.top_p = profile.top_p;
        }
        if settings.input_price_per_million.is_none() {
            settings.input_price_per_million = profile.input_price_per_million;
        }
        if settings.output_price_per_million.is_none() {
            settings.output_price_per_million = profile.output_price_per_million;
        }
    }
    profile.kind = match profile.kind.trim() {
        "image" | "video" | "vision" | "audio" | "database" | "agent" | "both" => {
            profile.kind.trim().to_string()
        }
        _ => "text".into(),
    };
    profile.max_tokens = clamp_max_tokens(profile.max_tokens);
    let now = chrono::Utc::now().timestamp();
    if profile.id.trim().is_empty() {
        profile.id = uuid::Uuid::new_v4().to_string();
        profile.created_at = now;
    }
    profile.updated_at = now;
    let _write = API_PROFILE_WRITES
        .lock()
        .map_err(|error| error.to_string())?;
    let mut profiles = read_api_profiles()?;
    if let Some(existing) = profiles.iter_mut().find(|item| item.id == profile.id) {
        // Enabled state is controlled explicitly by the enable/disable action.
        // A stale settings form must not silently undo a concurrent toggle.
        profile.enabled = existing.enabled;
        *existing = profile.clone();
    } else {
        // Newly imported or created providers are enabled by default. Explicit
        // `false` remains available for callers that intentionally import a
        // disabled profile.
        profiles.push(profile.clone());
    }
    write_api_profiles(&profiles)?;
    crate::model_sync_push::schedule_push();
    Ok(profile)
}

#[tauri::command]
pub fn delete_api_profile(id: String) -> Result<(), String> {
    let _write = API_PROFILE_WRITES
        .lock()
        .map_err(|error| error.to_string())?;
    let mut profiles = read_api_profiles()?;
    profiles.retain(|item| item.id != id);
    write_api_profiles(&profiles)?;
    crate::model_sync_push::schedule_push();
    Ok(())
}

fn api_profile_settings_updates(
    config: &AppConfig,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let value = serde_json::to_value(config).map_err(|error| error.to_string())?;
    let mut updates = serde_json::Map::new();
    for field in [
        "api_key",
        "base_url",
        "provider",
        "model",
        "max_tokens",
        "temperature",
        "top_p",
        "timeout_ms",
        "retry_count",
        "retry_interval_ms",
        "proxy_url",
        "input_price_per_million",
        "output_price_per_million",
    ] {
        updates.insert(field.into(), value[field].clone());
    }
    Ok(updates)
}

/// 激活 API 档案时需要写入的 settings 层（按顺序）。
///
/// 默认只写用户级（`~/.poem/settings.json`），因为 CLI 在其它目录启动时只读取用户级文件。
/// 调用方显式传入 scope 时，先按该 scope 额外写一次；若 scope 本身就是 user 则不重复写。
pub(crate) fn api_profile_activation_scopes(scope: Option<&str>) -> Vec<String> {
    let mut scopes = Vec::new();
    if let Some(scope) = scope {
        scopes.push(scope.to_string());
    }
    if !scopes.iter().any(|item| item == "user") {
        scopes.push("user".to_string());
    }
    scopes
}

/// 激活 API 档案时，某一层实际写入的字段。
///
/// 凭据、地址、代理等 UserOnly 字段只写用户级；工作区层只保留 Layered 字段（模型、采样、超时等），
/// 否则仓库内的设置文件就能携带并重定向用户的凭据。
pub(crate) fn api_profile_updates_for_scope(
    updates: &serde_json::Map<String, serde_json::Value>,
    scope: &str,
) -> serde_json::Value {
    let filtered = updates
        .iter()
        .filter(|(key, _)| scope == "user" || field_scope(key) == Some(FieldScope::Layered))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    serde_json::Value::Object(filtered)
}

#[tauri::command]
pub fn activate_api_profile(
    id: String,
    working_directory: Option<String>,
    scope: Option<String>,
    state: State<'_, crate::GuiState>,
) -> Result<BaseAppConfig, String> {
    let profiles = read_api_profiles()?;
    let profile = profiles
        .iter()
        .find(|item| item.id == id)
        .ok_or("API 配置不存在")?;
    let workspace = working_directory
        .map(PathBuf::from)
        .unwrap_or_else(|| settings_workspace(&state));
    let mut config = editable_settings(&workspace)?.config;
    apply_api_profile(&mut config, &profile);
    let updates = api_profile_settings_updates(&config)?;
    // The CLI only reads the user-level settings file when launched from other
    // directories, so the active API profile is persisted there by default.
    // 工作区层只写 Layered 字段，凭据和地址永远只写用户级。
    for scope in api_profile_activation_scopes(scope.as_deref()) {
        patch_settings(
            api_profile_updates_for_scope(&updates, &scope),
            scope,
            workspace.display().to_string(),
            state.clone(),
        )?;
    }
    set_api_profile_enabled(id, true)?;
    crate::model_sync_push::schedule_push();
    Ok(BaseAppConfig::from(&editable_settings(&workspace)?.config))
}

#[tauri::command]
pub fn set_api_profile_enabled(id: String, enabled: bool) -> Result<ApiProfile, String> {
    let _write = API_PROFILE_WRITES
        .lock()
        .map_err(|error| error.to_string())?;
    let mut profiles = read_api_profiles()?;
    let profile = profiles
        .iter_mut()
        .find(|item| item.id == id)
        .ok_or("API 配置不存在")?;
    profile.enabled = enabled;
    profile.updated_at = chrono::Utc::now().timestamp();
    let result = profile.clone();
    write_api_profiles(&profiles)?;
    crate::model_sync_push::schedule_push();
    Ok(result)
}

#[tauri::command(async)]
pub fn get_runtime_projection(
    state: State<'_, crate::GuiState>,
    working_directory: Option<String>,
) -> RuntimeConfigProjection {
    let resolved = match working_directory {
        Some(directory) => (|| {
            let directory = normalize_required_working_directory(directory)?;
            let mut config = read_editable_settings(Path::new(&directory))?;
            config.working_directory = directory;
            apply_shared_runtime_config_projection(&mut config)?;
            Ok(config)
        })(),
        None => active_config(&state),
    };
    match resolved {
        Ok(config) => std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            runtime_projection_from_app_config(&config)
        }))
        .unwrap_or_else(|_| RuntimeConfigProjection {
            skills: Vec::new(),
            permission_rules: config.permission_rules.clone(),
            agents: Vec::new(),
            capabilities: None,
            system_prompt: None,
            tool_schema: None,
            diagnostics: vec![
                "运行时配置投影失败（内部错误），请检查安装目录下的 resources 是否完整".into(),
            ],
        }),
        Err(error) => RuntimeConfigProjection {
            skills: Vec::new(),
            permission_rules: Vec::new(),
            agents: Vec::new(),
            capabilities: None,
            system_prompt: None,
            tool_schema: None,
            diagnostics: vec![error],
        },
    }
}

/// 检测当前工作区是否存在配置文件。
///
/// `.poem/settings.json` 是 GUI/TUI/CLI 共用的规范路径；旧版本曾写入
/// `.poemai/settings.json`，因此这里同时检查旧路径以保证升级兼容。
#[tauri::command]
pub fn has_workspace_config(working_directory: String) -> bool {
    workspace_config_candidates(&working_directory)
        .iter()
        .any(|path| path.is_file())
}

/// 获取工作区级别的规范配置文件路径：`<working_directory>/.poem/settings.json`。
///
/// TUI/CLI 的项目配置加载器只发现 `.poem/settings*.json`，因此 GUI 保存
/// 工作区权限/运行时设置必须使用同一路径，才能保证两个界面看到相同策略。
pub fn get_workspace_config_path(working_directory: &str) -> PathBuf {
    let workspace = PathBuf::from(working_directory);
    workspace.join(".poem").join("settings.json")
}

/// 返回规范路径和旧版路径（规范路径优先）。
fn workspace_config_candidates(working_directory: &str) -> Vec<PathBuf> {
    let workspace = PathBuf::from(working_directory);
    vec![
        workspace.join(".poem").join("settings.local.json"),
        workspace.join(".poem").join("settings.json"),
        poem_config::cache_migration::workspace_state_directory(&workspace).join("settings.json"),
    ]
}

/// 保存配置到工作区目录（规范路径 `.poem/settings.json`）。
#[cfg(test)]
pub(crate) fn save_config_to_workspace_internal(config: &AppConfig) -> Result<(), String> {
    let local_path = Path::new(&config.working_directory).join(".poem/settings.local.json");
    let settings_path = if local_path.is_file() {
        local_path
    } else {
        get_workspace_config_path(&config.working_directory)
    };
    if let Some(parent) = settings_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("Failed to create workspace config dir: {error}"))?;
    }
    poem_config::commands::mutate_json_config_atomic(&settings_path, |root| {
        let mut value = serde_json::Value::Object(std::mem::take(root));
        write_unified_settings_value(config, &mut value);
        validate_unified_settings_value(config, &value)?;
        let Some(updated) = value.as_object_mut() else {
            return Err(poem_config::ConfigError::InvalidField {
                field: "json".to_string(),
                reason: "workspace settings root must be an object".to_string(),
            });
        };
        *root = std::mem::take(updated);
        Ok(())
    })
    .map_err(|error| error.to_string())?;
    // Keep this symmetric with `save_config_internal`: workspace settings are
    // also consumed through poem-config's shared resolver cache.
    poem_config::clear_global_cache();
    poem_gui_core::runtime::bump_permission_config_epoch();
    println!(
        "[config] Saved workspace settings to: {}",
        settings_path.display()
    );
    Ok(())
}

fn load_workspace_gui_value(working_directory: &str) -> Option<serde_json::Value> {
    let mut merged = serde_json::json!({});
    let mut found = false;
    // Merge low to high priority: a local file must not hide unrelated project fields.
    for config_path in settings_files(Path::new(working_directory))
        .into_iter()
        .filter(|path| *path != get_config_path())
    {
        if !config_path.is_file() {
            continue;
        }
        let json = fs::read_to_string(&config_path).ok()?;
        let root: serde_json::Value = poem_config::loader::decode_settings_overlay(&json).ok()?;
        log_config_loaded_once("workspace", &config_path);
        merge_workspace_gui_values(&mut merged, root);
        found = true;
    }
    found.then_some(merged)
}

fn merge_workspace_gui_values(target: &mut serde_json::Value, incoming: serde_json::Value) {
    match (target, incoming) {
        (serde_json::Value::Object(target), serde_json::Value::Object(incoming)) => {
            for (key, value) in incoming {
                merge_workspace_gui_values(
                    target.entry(key).or_insert(serde_json::Value::Null),
                    value,
                );
            }
        }
        (target, incoming) => *target = incoming,
    }
}

pub fn sync_runtime_config_from_app_config(config: &AppConfig, state: &crate::GuiState) {
    if state
        .runtime
        .session_handler
        .get_current_session()
        .is_none()
    {
        state
            .runtime
            .set_working_directory(PathBuf::from(&config.working_directory));
        state
            .agent_bridge
            .set_working_directory(config.working_directory.clone());
    }
    state.runtime.refresh_memory_workers();
    log_runtime_sync_once(&config.working_directory);
}

/// 仅在文件修改时间变化时输出加载日志，避免高频刷新刷屏。
fn log_config_loaded_once(kind: &str, path: &Path) {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static SEEN: OnceLock<Mutex<HashMap<PathBuf, Option<std::time::SystemTime>>>> = OnceLock::new();
    let mtime = fs::metadata(path).and_then(|m| m.modified()).ok();
    let mut seen = SEEN
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if seen.get(path) != Some(&mtime) {
        seen.insert(path.to_path_buf(), mtime);
        println!("[config] Loaded {kind} settings from: {}", path.display());
    }
}

fn log_runtime_sync_once(working_directory: &str) {
    use std::sync::{Mutex, OnceLock};
    static LAST: OnceLock<Mutex<String>> = OnceLock::new();
    let mut last = LAST
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if *last != working_directory {
        *last = working_directory.to_string();
        println!("[config] runtime synced working_directory={working_directory}");
    }
}

#[tauri::command]
pub fn list_model_catalog() -> Vec<ProviderCatalogItem> {
    let registry = poem_utils::model_registry::global_registry();
    let mut anthropic_models: Vec<ModelCatalogItem> = registry
        .list_by_provider("anthropic")
        .into_iter()
        .map(|model| ModelCatalogItem {
            id: model.id.clone(),
            name: model.name.clone(),
            provider: model.provider.clone(),
            description: model.description.clone(),
            is_default: model.is_default,
        })
        .collect();
    anthropic_models.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));

    vec![
        ProviderCatalogItem {
            id: "anthropic".to_string(),
            name: "Anthropic".to_string(),
            default_base_url: "https://api.anthropic.com".to_string(),
            models: anthropic_models,
        },
        ProviderCatalogItem {
            id: "openai".to_string(),
            name: "OpenAI-compatible".to_string(),
            default_base_url: "https://api.openai.com/v1".to_string(),
            models: Vec::new(),
        },
        ProviderCatalogItem {
            id: "deepseek".to_string(),
            name: "DeepSeek".to_string(),
            default_base_url: "https://api.deepseek.com".to_string(),
            models: Vec::new(),
        },
    ]
}

// Phase P2-5: 删除 test_api_connection_cmd 假函数
// 真实 HTTP 测试由 core::test_api_connection 完成，前端直接调用该命令

// ============ Phase 3: Skills 管理（持久化）============

#[tauri::command(async)]
pub fn list_skills(state: State<'_, crate::GuiState>) -> Result<Vec<Skill>, String> {
    let config = active_config(&state)?;
    discover_runtime_skills(Some(&config))
}

/// 通过共享的 `disabledSkills` 设置列表启用或禁用单个非内置 Skill。
/// 该列表由 CLI 运行时目录消费，因此 GUI 和 TUI 在下次查询时观察到相同状态。
#[tauri::command]
pub fn toggle_skill(
    skill_id: String,
    enabled: bool,
    state: State<'_, crate::GuiState>,
) -> Result<(), String> {
    toggle_skill_checked(skill_id, enabled, state, &|| Ok(()))
}

pub(super) fn toggle_skill_checked(
    skill_id: String,
    enabled: bool,
    state: State<'_, crate::GuiState>,
    check: &impl Fn() -> Result<(), String>,
) -> Result<(), String> {
    check()?;
    let config = active_config(&state)?;
    let skill_id = skill_id.trim();
    if skill_id.is_empty() {
        return Err("skill id cannot be empty".to_string());
    }
    let skill = discover_runtime_poem_skills(&config)?
        .into_iter()
        .find(|skill| skill.name.eq_ignore_ascii_case(skill_id))
        .ok_or_else(|| format!("skill {skill_id} is not installed"))?;

    if matches!(
        skill.scope,
        poem_skills::SkillScope::System | poem_skills::SkillScope::Admin
    ) {
        return Err("system and administrator skills cannot be toggled".into());
    }
    let mut context = cli_context_for_app_config(&config)?;
    let mut disabled = context
        .runtime_config
        .project
        .legacy_extra
        .get("disabledSkills")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    disabled.retain(|id| !id.eq_ignore_ascii_case(skill_id));
    if !enabled {
        disabled.push(skill.name);
    }
    disabled.sort_by_key(|id| id.to_ascii_lowercase());
    disabled.dedup_by(|left, right| left.eq_ignore_ascii_case(right));
    let serialized = serde_json::to_string(&disabled).map_err(|error| error.to_string())?;
    check()?;
    poem_cli::config::set_config_with_source(
        &mut context,
        "disabledSkills".to_string(),
        serialized,
        None,
    )
    .map(|_| ())
    .map_err(|error| error.to_string())
}

/// 通过共享 CLI 插件管理器启用或禁用已安装的软件插件。
/// 内置和捆绑的 skill 不使用此命令。
#[tauri::command(async)]
pub fn toggle_plugin(
    plugin_id: String,
    enabled: bool,
    state: State<'_, crate::GuiState>,
) -> Result<(), String> {
    let config = active_config(&state)?;
    let mut context = cli_context_for_app_config(&config)?;
    let action = if enabled { "enable" } else { "disable" };
    poem_cli::plugin::render_plugin(
        &mut context,
        &[action.to_string(), plugin_id.trim().to_string()],
    )
    .map(|_| ())
    .map_err(|error| error.to_string())
}

/// Local management uses the exact CLI transaction and permission checks.
#[tauri::command(async)]
pub fn manage_plugin(
    action: String,
    plugin_id: Option<String>,
    source: Option<String>,
    // `"keep"` (default) or `"purge"`; only meaningful for `remove`.
    data: Option<String>,
    state: State<'_, crate::GuiState>,
) -> Result<String, String> {
    let config = active_config(&state)?;
    let mut context = cli_context_for_app_config(&config)?;
    let required = |value: Option<String>, label: &str| {
        value
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| format!("{label} is required"))
    };
    let args = match action.as_str() {
        "install" | "inspect" | "validate" => vec![action, required(source, "source")?],
        "update" => vec![
            action,
            required(plugin_id, "plugin id")?,
            required(source, "source")?,
        ],
        "remove" => {
            let flag = match data.as_deref() {
                None | Some("keep") => "--keep-data",
                Some("purge") => "--purge-data",
                Some(other) => return Err(format!("unknown plugin data option: {other}")),
            };
            vec![action, required(plugin_id, "plugin id")?, flag.to_string()]
        }
        "doctor" => vec![action, required(plugin_id, "plugin id")?],
        _ => return Err("unsupported plugin management action".into()),
    };
    let changes_plugins = matches!(
        args.first().map(String::as_str),
        Some("install" | "update" | "remove")
    );
    let result = poem_cli::plugin::render_plugin(&mut context, &args).map_err(|e| e.to_string());
    // 安装/更新后立即连接，移除后撤销连接，不必重启应用。
    if result.is_ok() && changes_plugins {
        super::mcp_runtime::start_software_plugins(&state);
    }
    result
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiPlugin {
    pub managed: bool,
    pub software: bool,
    pub icon: Option<String>,
    pub preflight: Option<poem_plugins::preflight::PreflightReport>,
    pub valid: bool,
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub enabled: bool,
    pub source_path: String,
    pub skills_count: usize,
    pub mcp_available: bool,
    pub runtime: poem_plugins::package::PluginRuntime,
    pub diagnostics: Vec<String>,
    pub tools_count: usize,
    pub capabilities: Vec<String>,
    pub ui: Option<serde_json::Value>,
}

/// 返回已发现的软件插件及其持久化的启用状态。
#[tauri::command(async)]
pub fn list_plugins(state: State<'_, crate::GuiState>) -> Result<Vec<GuiPlugin>, String> {
    let config = active_config(&state)?;
    list_plugins_for_config(&config)
}

pub(super) fn list_plugins_for_config(config: &AppConfig) -> Result<Vec<GuiPlugin>, String> {
    let context = cli_context_for_app_config(config)?;
    let report = poem_cli::runtime::plugin_discovery_report_for_runtime(&context)
        .map_err(|error| error.to_string())?;
    let mut plugins = report
        .plugins
        .into_iter()
        .map(|plugin| {
            let inspection = poem_plugins::service::inspect_plugin(
                &plugin,
                poem_cli::plugin::plugin_host_version(),
            );
            let plugin_id = plugin.manifest.id.clone();
            // 名称和说明跟随应用语言：插件在清单里声明了该语言的文案就用它，没有就逐级回退到英文、再到清单原文
            let (localized_name, localized_description) =
                plugin.manifest.localized(&config.language);
            let managed = plugin
                .root_dir
                .canonicalize()
                .ok()
                .and_then(|path| path.parent().map(|parent| parent.to_path_buf()))
                .zip(
                    poem_cli::runtime::plugin_directory_for_runtime(&context)
                        .canonicalize()
                        .ok(),
                )
                .is_some_and(|(parent, store)| parent == store);
            GuiPlugin {
                managed,
                software: plugin.manifest.software,
                icon: plugin.manifest.icon.clone(),
                preflight: Some(inspection.preflight.clone()),
                valid: true,
                id: plugin_id.clone(),
                name: localized_name.unwrap_or(plugin_id),
                version: plugin.manifest.version,
                description: localized_description,
                enabled: context
                    .runtime_config
                    .project
                    .enabled_plugins
                    .iter()
                    .any(|id| {
                        id == &plugin.manifest.id
                            || plugin
                                .root_dir
                                .file_name()
                                .and_then(|n| n.to_str())
                                .filter(|n| n.contains('@'))
                                .is_some_and(|source| id == source)
                    }),
                source_path: plugin.root_dir.display().to_string(),
                skills_count: inspection.skills.len(),
                mcp_available: inspection.mcp_available,
                runtime: inspection.runtime,
                diagnostics: inspection.diagnostics,
                tools_count: inspection.tools.len(),
                capabilities: plugin.manifest.capabilities.clone(),
                ui: plugin.manifest.ui.clone(),
            }
        })
        .collect::<Vec<_>>();
    for diagnostic in report.diagnostics {
        let path = diagnostic.path.display().to_string();
        plugins.push(GuiPlugin {
            managed: false,
            software: false,
            icon: None,
            preflight: None,
            valid: false,
            id: format!("invalid:{path}"),
            name: diagnostic
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            version: String::new(),
            description: "插件清单无效".into(),
            enabled: false,
            source_path: path,
            skills_count: 0,
            mcp_available: false,
            runtime: poem_plugins::package::PluginRuntime::Legacy,
            diagnostics: vec![diagnostic.message],
            tools_count: 0,
            capabilities: Vec::new(),
            ui: None,
        });
    }
    plugins.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(plugins)
}

// ============ MCP 管理（统一使用真实状态）============

pub fn discover_mcp_servers(config: &AppConfig) -> Vec<McpServer> {
    let working_dir = std::path::PathBuf::from(&config.working_directory);
    poem_gui_core::mcp::discover_project_mcp_servers(&working_dir)
}

/// Phase P1-3: 统一 MCP 数据源，复用 load_mcp_status 的逻辑
#[tauri::command]
pub fn list_mcp_servers(state: State<'_, crate::GuiState>) -> Result<Vec<McpServer>, String> {
    crate::commands::mcp_runtime::current_mcp_status(&state)
}

#[tauri::command]
pub fn toggle_mcp_server(
    server_id: String,
    state: State<'_, crate::GuiState>,
) -> Result<Vec<McpServer>, GuiError> {
    set_mcp_disabled(server_id, None, state)
}

pub fn set_mcp_server_enabled(
    server_id: String,
    enabled: bool,
    state: State<'_, crate::GuiState>,
) -> Result<Vec<McpServer>, GuiError> {
    set_mcp_disabled(server_id, Some(!enabled), state)
}

fn set_mcp_disabled(
    server_id: String,
    disabled: Option<bool>,
    state: State<'_, crate::GuiState>,
) -> Result<Vec<McpServer>, GuiError> {
    set_mcp_disabled_checked(server_id, disabled, state, &|| Ok(()))
}

pub(super) fn set_mcp_server_enabled_checked(
    server_id: String,
    enabled: bool,
    state: State<'_, crate::GuiState>,
    check: &impl Fn() -> Result<(), String>,
) -> Result<Vec<McpServer>, GuiError> {
    set_mcp_disabled_checked(server_id, Some(!enabled), state, check)
}

fn set_mcp_disabled_checked(
    server_id: String,
    disabled: Option<bool>,
    state: State<'_, crate::GuiState>,
    check: &impl Fn() -> Result<(), String>,
) -> Result<Vec<McpServer>, GuiError> {
    let guard = || {
        check()
            .map_err(|error| GuiError::coded("gui.mcp.updateFailed", "gui.mcp.updateFailed", error))
    };
    guard()?;
    let config = active_config(&state).map_err(|error| {
        GuiError::coded("gui.config.loadFailed", "gui.config.loadFailed", error)
    })?;
    let current = crate::commands::mcp_runtime::current_mcp_status(&state)
        .map_err(|error| GuiError::coded("gui.mcp.loadFailed", "gui.mcp.loadFailed", error))?;
    let current_disabled = current
        .iter()
        .find(|server| server.id == server_id)
        .ok_or_else(|| {
            GuiError::coded(
                "gui.mcp.notFound",
                "gui.mcp.notFound",
                format!("MCP server not found: {server_id}"),
            )
        })?
        .disabled;
    let new_disabled = disabled.unwrap_or(!current_disabled);
    let mut context = cli_context_for_app_config(&config).map_err(|error| {
        GuiError::coded("gui.config.loadFailed", "gui.config.loadFailed", error)
    })?;

    if let Some((plugin_id, plugin_server_id)) = server_id
        .strip_prefix("plugin:")
        .and_then(|value| value.split_once(':'))
    {
        let mut plugin_configs = context.runtime_config.project.plugin_configs.clone();
        plugin_configs
            .entry(plugin_id.to_string())
            .or_default()
            .mcp_servers
            .entry(plugin_server_id.to_string())
            .or_default()
            .insert(
                "disabled".to_string(),
                serde_json::Value::Bool(new_disabled),
            );
        let serialized = serde_json::to_string(&plugin_configs).map_err(|error| {
            GuiError::coded(
                "gui.mcp.updateFailed",
                "gui.mcp.updateFailed",
                error.to_string(),
            )
        })?;
        guard()?;
        poem_cli::config::set_config_with_source(
            &mut context,
            "pluginConfigs".to_string(),
            serialized,
            None,
        )
        .map_err(|error| {
            GuiError::coded(
                "gui.mcp.updateFailed",
                "gui.mcp.updateFailed",
                error.to_string(),
            )
        })?;
    } else {
        // 项目本地的禁用覆盖也适用于用户级服务器：
        // MCP 配置合并保留源传输/目标，并在 GUI 和 TUI 运行时中
        // 应用此更高优先级的状态。
        let poemrc_path = PathBuf::from(&config.working_directory).join(".poemrc.json");
        guard()?;
        poem_config::commands::persist_mcp_server_disabled(&poemrc_path, &server_id, new_disabled)
            .map_err(|error| {
                GuiError::coded(
                    "gui.mcp.updateFailed",
                    "gui.mcp.updateFailed",
                    error.to_string(),
                )
            })?;
    }

    poem_config::clear_global_cache();
    println!(
        "[mcp] {} {} and synchronized runtime controller",
        server_id,
        if new_disabled { "disabled" } else { "enabled" }
    );
    Ok(crate::commands::mcp_runtime::current_mcp_status(&state)
        .map_err(|error| GuiError::coded("gui.mcp.loadFailed", "gui.mcp.loadFailed", error))?)
}

// ============ Phase 3: Agent 配置管理（持久化）============

#[tauri::command]
pub fn list_agent_configs(
    session_id: Option<String>,
    state: State<'_, crate::GuiState>,
) -> Result<Vec<AgentConfig>, String> {
    let config = try_effective_config_for_session(session_id.as_deref(), &state)?;
    runtime_agent_configs_from_app_config(&config)
}

fn runtime_projection_from_app_config(config: &AppConfig) -> RuntimeConfigProjection {
    let mut diagnostics = Vec::new();
    let skills = discover_runtime_skills(Some(config)).unwrap_or_else(|error| {
        diagnostics.push(t_with_params(
            "gui.skillListLoadFailed",
            &[("error", &error)],
        ));
        Vec::new()
    });
    let agents = runtime_agent_configs_from_app_config(config).unwrap_or_else(|error| {
        diagnostics.push(t_with_params(
            "gui.agentListLoadFailed",
            &[("error", &error)],
        ));
        Vec::new()
    });
    let (capabilities, system_prompt, tool_schema) = match cli_context_for_app_config(config)
        .and_then(|mut context| {
            context.mcp_inspection_only = true;
            let session_id = poem_protocol::SessionId::new("gui-runtime-projection")
                .map_err(|error| error.to_string())?;
            let parity = poem_cli::runtime::runtime_parity_snapshot(&context, &session_id, &[])
                .map_err(|error| error.to_string())?;
            Ok((
                parity.capabilities,
                parity.system_prompt,
                parity.tool_schema,
            ))
        }) {
        Ok((capabilities, system_prompt, tool_schema)) => {
            (Some(capabilities), Some(system_prompt), Some(tool_schema))
        }
        Err(error) => {
            diagnostics.push(t_with_params(
                "gui.runtimeCapabilitiesSnapshotLoadFailed",
                &[("error", &error)],
            ));
            (None, None, None)
        }
    };
    RuntimeConfigProjection {
        skills,
        permission_rules: config.permission_rules.clone(),
        agents,
        capabilities,
        system_prompt,
        tool_schema,
        diagnostics,
    }
}

fn runtime_agent_configs_from_app_config(config: &AppConfig) -> Result<Vec<AgentConfig>, String> {
    let context = crate::commands::config::cli_context_for_app_config(config)?;
    let mcp_servers = poem_cli::runtime::effective_mcp_servers_for_runtime(&context);
    Ok(
        crate::commands::agent::try_runtime_agent_definitions(config)?
            .into_iter()
            .map(|agent| AgentConfig {
                id: agent.agent_type.clone(),
                name: config
                    .agent_display_names
                    .get(&agent.agent_type)
                    .filter(|name| !name.trim().is_empty())
                    .cloned()
                    .unwrap_or_else(|| localized_runtime_agent_name(&agent.agent_type)),
                model: agent.model.unwrap_or_else(|| "inherit".to_string()),
                system_prompt: agent.system_prompt,
                enabled: agent
                    .agent_type
                    .strip_prefix("builtin-mcp-")
                    .and_then(|name| mcp_servers.get(name))
                    .map(|server| !server.disabled)
                    .unwrap_or(true),
            })
            .collect(),
    )
}

pub(crate) fn localized_runtime_agent_name(agent_type: &str) -> String {
    if let Some(skill) = agent_type.strip_prefix("builtin-skill-") {
        return localized_capability_agent_name("skill", skill);
    }
    if let Some(server) = agent_type.strip_prefix("builtin-mcp-") {
        return localized_capability_agent_name("mcp", server);
    }
    match agent_type {
        "general-purpose" => "通用任务智能体".to_string(),
        "statusline-setup" => "状态栏设置智能体".to_string(),
        "poem-code-guide" => "Poem 使用指南智能体".to_string(),
        _ => agent_type.to_string(),
    }
}

fn localized_capability_agent_name(kind: &str, id: &str) -> String {
    let capability = match (kind, id) {
        ("mcp", "cad-mcp") => "CAD 图纸绘制",
        ("mcp", "drawio") => "流程图与架构图绘制",
        ("mcp", "blender") => "Blender 三维建模",
        ("skill", "scientific-figure-shapes") => "科研图表与示意图绘制",
        ("skill", "video-shotcraft") => "视频分镜与镜头设计",
        ("skill", "jianying-editor") => "剪映视频编辑",
        ("skill", "diagram-design") => "专业图表设计",
        ("skill", "archify") => "软件架构设计",
        ("skill", "archify-review") => "软件架构评审",
        ("skill", "frontend-design") => "前端界面设计",
        ("skill", "frontend-dev") => "前端开发",
        ("skill", "frontend-skill") => "前端工程实现",
        ("skill", "ui-ux-pro-max") => "UI/UX 设计优化",
        ("skill", "web-design-guidelines") => "网页设计规范",
        ("skill", "web-prototype") => "网页原型制作",
        ("skill", "mobile-app") => "移动应用设计",
        ("skill", "mobile-native") => "原生移动应用开发",
        ("skill", "design-review") => "设计评审",
        ("skill", "design-brief") => "设计需求梳理",
        ("skill", "design-md") => "设计文档编写",
        ("skill", "creative-director") => "创意方案策划",
        ("skill", "color-expert") => "配色方案设计",
        ("skill", "animation-vocabulary") => "动效术语与规范",
        ("skill", "find-animation-opportunities") => "动效机会分析",
        ("skill", "improve-animations") => "动效优化",
        ("skill", "gsap-core") => "GSAP 动画开发",
        ("skill", "gsap-frameworks") => "GSAP 框架集成",
        ("skill", "gsap-performance") => "GSAP 性能优化",
        ("skill", "gsap-plugins") => "GSAP 插件应用",
        ("skill", "gsap-react") => "React 动画开发",
        ("skill", "gsap-scrolltrigger") => "滚动动画开发",
        ("skill", "gsap-timeline") => "时间轴动画编排",
        ("skill", "gsap-utils") => "GSAP 工具函数应用",
        ("skill", "video-shortform") => "短视频创作",
        ("skill", "brainstorming") => "创意头脑风暴",
        ("skill", "copywriting") => "营销文案创作",
        ("skill", "blog-post") => "博客文章写作",
        ("skill", "email-marketing") => "邮件营销文案",
        ("skill", "social-carousel") => "社交媒体轮播内容",
        ("skill", "social-media-dashboard") => "社交媒体数据看板",
        ("skill", "meeting-notes") => "会议纪要整理",
        ("skill", "weekly-update") => "周报编写",
        ("skill", "pm-spec") => "产品需求文档编写",
        ("skill", "eng-runbook") => "工程运行手册编写",
        ("skill", "finance-report") => "财务报告分析",
        ("skill", "dcf-valuation") => "现金流估值分析",
        ("skill", "ib-pitch-book") => "投行路演材料制作",
        ("skill", "invoice") => "发票处理",
        ("skill", "dashboard") => "业务数据看板设计",
        ("skill", "kanban-board") => "看板任务管理",
        ("skill", "team-okrs") => "团队 OKR 规划",
        ("skill", "hr-onboarding") => "员工入职流程设计",
        ("skill", "clinical-case-report") => "临床病例报告编写",
        ("skill", "image-poster") => "海报设计",
        ("skill", "magazine-poster") => "杂志风海报设计",
        ("skill", "audio-jingle") => "品牌音效创作",
        ("skill", "write-swift") => "Swift 应用开发",
        ("skill", "x-research") => "信息调研与研究",
        ("skill", "github-dashboard") => "GitHub 项目看板",
        ("skill", "orbit-github") => "GitHub 工作流管理",
        ("skill", "orbit-gmail") => "Gmail 邮件管理",
        ("skill", "orbit-linear") => "Linear 项目管理",
        ("skill", "orbit-notion") => "Notion 知识库管理",
        _ => {
            let readable = id
                .split(['-', '_'])
                .filter(|part| !part.is_empty())
                .map(|part| {
                    let mut chars = part.chars();
                    chars
                        .next()
                        .map(|first| first.to_uppercase().collect::<String>() + chars.as_str())
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>()
                .join(" ");
            return match kind {
                "skill" => format!("内置技能：{readable}智能体"),
                _ => format!("内置服务：{readable}智能体"),
            };
        }
    };
    format!("{capability}智能体")
}

// ============ Phase 2: 使用统计（端到端）============

#[tauri::command]
pub fn get_usage_stats() -> UsageStats {
    let config = load_config_internal();
    let today = today_str();

    let mut stats = UsageStats::default();
    // 汇总所有每日数据
    for daily in &config.daily_stats {
        stats.total_requests += daily.requests;
        stats.total_tokens += daily.tokens;
        stats.total_cost += daily.cost;
        if daily.date == today {
            stats.requests_today = daily.requests;
            stats.tokens_today = daily.tokens;
            stats.cost_today = daily.cost;
        }
    }
    stats
}

/// Phase 2: 记录用量统计（内部函数，供 process_query 调用）
pub fn record_usage_internal(tokens: u64, cost: f64) -> Result<(), String> {
    let today = today_str();
    mutate_gui_items("daily_stats", |items: &mut Vec<DailyStat>| {
        if let Some(daily) = items.iter_mut().find(|daily| daily.date == today) {
            daily.requests += 1;
            daily.tokens += tokens;
            daily.cost += cost;
        } else {
            items.push(DailyStat {
                date: today,
                requests: 1,
                tokens,
                cost,
            });
        }
        if items.len() > 365 {
            items.drain(..items.len() - 365);
        }
    })
}

/// Phase P2-7: 更精确的 token 估算（按语言加权）
pub fn estimate_tokens(content: &str) -> u64 {
    poem_api::token_estimator::quick_estimate(content)
}

/// 根据共享 CLI/TUI 计费逻辑计算成本。
pub fn estimate_cost(model: &str, tokens: u64) -> f64 {
    estimate_cost_with_prices(model, 0, tokens, None, None)
}

pub fn estimate_cost_with_prices(
    model: &str,
    input_tokens: u64,
    output_tokens: u64,
    input_price_per_million: Option<f64>,
    output_price_per_million: Option<f64>,
) -> f64 {
    match (input_price_per_million, output_price_per_million) {
        (None, None) => {
            let usage = poem_cli::cli_accounting::LocalTranscriptUsage {
                session_files_scanned: 0,
                usage_events: usize::from(input_tokens > 0 || output_tokens > 0),
                input_tokens,
                output_tokens,
            };
            poem_cli::cli_accounting::estimated_cost_usd(model, &usage)
        }
        (input_price, output_price) => {
            let input_price = input_price.unwrap_or(0.0);
            let output_price = output_price.or(input_price_per_million).unwrap_or(0.0);
            ((input_tokens as f64) * input_price + (output_tokens as f64) * output_price)
                / 1_000_000.0
        }
    }
}

#[tauri::command]
pub fn update_usage_stats(tokens: u64, cost: f64) -> Result<(), String> {
    record_usage_internal(tokens, cost)
}

/// Phase 2: 获取每日统计（用于图表）
#[tauri::command]
pub fn get_daily_stats() -> Vec<DailyStat> {
    load_config_internal().daily_stats
}

/// Phase 2: 获取最近 N 天统计
#[tauri::command]
pub fn get_recent_daily_stats(days: usize) -> Vec<DailyStat> {
    let stats = load_config_internal().daily_stats;
    let start = stats.len().saturating_sub(days);
    stats[start..].to_vec()
}

fn today_str() -> String {
    // 使用 chrono 格式化当天日期
    let now = chrono::Local::now();
    now.format("%Y-%m-%d").to_string()
}

#[cfg(test)]
pub(crate) mod tests {
    #[test]
    fn imported_api_profiles_default_to_enabled_unless_explicitly_disabled() {
        let profile: super::ApiProfile = serde_json::from_value(serde_json::json!({
            "id": "imported",
            "name": "Imported provider",
            "api_key": "test-key",
            "base_url": "https://example.test/v1"
        }))
        .unwrap();
        assert!(profile.enabled);

        let disabled: super::ApiProfile = serde_json::from_value(serde_json::json!({
            "id": "disabled",
            "name": "Disabled provider",
            "api_key": "test-key",
            "base_url": "https://example.test/v1",
            "enabled": false
        }))
        .unwrap();
        assert!(!disabled.enabled);
    }

    #[test]
    fn audit_model_settings_use_profile_fallback_without_previous_model_overrides() {
        let mut profile: super::ApiProfile = serde_json::from_value(serde_json::json!({
            "id":"audit", "name":"audit", "api_key":"fixture", "base_url":"https://example.test/v1",
            "model":"model-a", "max_tokens":16384, "temperature":0.4,
            "model_settings":{"model-a":{"max_tokens":32768}, "model-b":{}}
        }))
        .unwrap();
        let mut config = super::AppConfig::default();
        super::apply_api_profile_for_request(&mut config, &profile);
        assert_eq!(config.max_tokens, 32768);
        for model in ["model-b", "gpt-6-astra", "gpt-6-astra"] {
            super::apply_api_model_settings(&mut config, &profile, model);
            assert_eq!(config.max_tokens, 16384);
            assert_eq!(config.temperature, Some(0.4));
        }
        profile
            .model_settings
            .get_mut("model-b")
            .unwrap()
            .max_tokens = Some(4096);
        super::apply_api_model_settings(&mut config, &profile, "model-b");
        assert_eq!(config.max_tokens, 4096);
    }

    #[test]
    fn source_preferences_use_shared_root_and_gui_payload() {
        let mut config = super::AppConfig::default();
        assert!(!config.memory_source_preferences);
        super::apply_unified_settings_value(
            &mut config,
            &serde_json::json!({"memorySourcePreferences":true}),
        );
        assert!(config.memory_source_preferences);
        assert_eq!(
            serde_json::to_value(&config).unwrap()["memory_source_preferences"],
            true
        );
        let mut root = serde_json::json!({});
        super::write_unified_settings_value(&config, &mut root);
        let shared =
            poem_config::ProjectConfig::parse_legacy_json_sample(&root.to_string()).unwrap();
        assert_eq!(shared.legacy_extra["memorySourcePreferences"], true);
        let mut restored = super::AppConfig::default();
        super::apply_unified_settings_value(&mut restored, &root);
        assert!(restored.memory_source_preferences);
        assert!(super::BaseAppConfig::from(&restored).memory_source_preferences);
        super::apply_unified_settings_value(
            &mut config,
            &serde_json::json!({"memorySourcePreferences":false}),
        );
        assert!(!config.memory_source_preferences);
    }
    #[test]
    fn memory_preference_dedup_reads_shared_root_and_serializes_gui_field() {
        let mut config = super::AppConfig::default();
        super::apply_unified_settings_value(
            &mut config,
            &serde_json::json!({"memoryPreferenceDedup":true}),
        );
        assert!(config.memory_preference_dedup);
        assert_eq!(
            serde_json::to_value(&config).unwrap()["memory_preference_dedup"],
            true
        );
        super::apply_unified_settings_value(
            &mut config,
            &serde_json::json!({"memoryPreferenceDedup":false}),
        );
        assert!(!config.memory_preference_dedup);
    }
    #[test]
    fn memory_reader_roundtrips_shared_root_and_gui_payload() {
        let mut config = super::AppConfig::default();
        let reader = serde_json::json!({"backend":"simple_struct","config":{"llm":{"backend":"ollama","config":{"model_name_or_path":"reader"}},"embedder":{"backend":"sentence_transformer","config":{"model_name_or_path":"embed"}},"chunker":{"backend":"markdown","config":{}}}});
        super::apply_unified_settings_value(
            &mut config,
            &serde_json::json!({"memoryReader":reader}),
        );
        assert_eq!(config.memory_reader, Some(reader.clone()));
        super::apply_unified_settings_value(&mut config, &serde_json::json!({"theme":"dark"}));
        assert_eq!(config.memory_reader, Some(reader.clone()));
        let projection = super::BaseAppConfig::from(&config);
        let payload = serde_json::to_value(projection).unwrap();
        assert_eq!(payload["memory_reader"], reader);
        let mut invalid_payload = payload.clone();
        invalid_payload["memory_reader"] = serde_json::json!({"backend":"invalid","config":{}});
        let invalid: super::SaveAppConfig = serde_json::from_value(invalid_payload).unwrap();
        let mut invalid_target = config.clone();
        assert!(invalid.apply_to(&mut invalid_target).is_err());
        let save: super::SaveAppConfig = serde_json::from_value(payload).unwrap();
        save.apply_to(&mut config).unwrap();
        let mut root = serde_json::json!({"unrelated":true});
        super::write_unified_settings_value(&config, &mut root);
        assert_eq!(root["memoryReader"], reader);
        assert_eq!(root["unrelated"], true);
        config.memory_reader = None;
        super::write_unified_settings_value(&config, &mut root);
        assert!(root.get("memoryReader").is_none());
    }
    #[test]
    fn memory_scheduler_roundtrips_shared_root_and_gui_payload() {
        let mut config = super::AppConfig::default();
        let settings = serde_json::json!({"enabled":true,"top_k":9,"capacity":30,"retention":5,"retrieval_interval":60,"graph_optimization":false,"graph_optimization_interval":120});
        super::apply_unified_settings_value(
            &mut config,
            &serde_json::json!({"memoryScheduler":settings}),
        );
        assert_eq!(config.memory_scheduler, Some(settings.clone()));
        let mut root = serde_json::json!({});
        super::write_unified_settings_value(&config, &mut root);
        assert_eq!(root["memoryScheduler"], settings);
        let projection = super::BaseAppConfig::from(&config);
        assert_eq!(
            serde_json::to_value(projection).unwrap()["memory_scheduler"],
            settings
        );
        config.memory_scheduler = None;
        super::write_unified_settings_value(&config, &mut root);
        assert!(root.get("memoryScheduler").is_none());
    }

    #[test]
    fn memos_dependencies_roundtrip_through_settings_and_gui_payload() {
        let mut config = super::AppConfig::default();
        assert!(config.memory_local_services.selected_services().is_empty());
        let flags = serde_json::json!({"java":true,"neo4j":true,"erlang":false,"rabbitmq":false,"redis":false,"postgres":false,"qdrant":true});
        super::apply_unified_settings_value(
            &mut config,
            &serde_json::json!({"memoryLocalServices":flags}),
        );
        let mut root = serde_json::json!({"keep":42});
        super::write_unified_settings_value(&config, &mut root);
        assert_eq!(root["memoryLocalServices"], flags);
        assert_eq!(root["keep"], 42);
        let payload = serde_json::to_value(super::BaseAppConfig::from(&config)).unwrap();
        assert_eq!(payload["memory_local_services"], flags);
        let save: super::SaveAppConfig = serde_json::from_value(payload).unwrap();
        let mut restored = super::AppConfig::default();
        save.apply_to(&mut restored).unwrap();
        assert_eq!(restored.memory_local_services, config.memory_local_services);
    }
    #[test]
    fn workspace_gui_layers_preserve_project_fields_and_local_precedence() {
        let workspace = tempfile::tempdir().unwrap();
        fs::create_dir_all(workspace.path().join(".poem")).unwrap();
        fs::write(workspace.path().join(".poem/settings.json"),
            r#"{"theme":"dark","gui":{"attachment_access_restricted":false,"working_directory":"project"},"model":"project-model"}"#).unwrap();
        fs::write(
            workspace.path().join(".poem/settings.local.json"),
            r#"{"gui":{"working_directory":"local"},"model":"local-model"}"#,
        )
        .unwrap();
        let merged = load_workspace_gui_value(workspace.path().to_str().unwrap()).unwrap();
        assert_eq!(merged["theme"], "dark");
        assert_eq!(merged["gui"]["attachment_access_restricted"], false);
        assert_eq!(merged["gui"]["working_directory"], "local");
        assert_eq!(merged["model"], "local-model");
    }

    #[test]
    fn workspace_security_save_updates_the_effective_local_layer() {
        let workspace = temporary_config_path("security-local-layer");
        fs::create_dir_all(workspace.join(".poem")).unwrap();
        let local = workspace.join(".poem/settings.local.json");
        let project = workspace.join(".poem/settings.json");
        fs::write(
            &local,
            r#"{"sandbox":{"enabled":true},"custom":{"keep":true}}"#,
        )
        .unwrap();
        fs::write(&project, r#"{"sandbox":{"enabled":true}}"#).unwrap();
        let mut config = AppConfig::default();
        config.working_directory = workspace.to_string_lossy().into_owned();
        config.sandbox = serde_json::json!({"enabled":false});
        save_config_to_workspace_internal(&config).unwrap();
        let local_value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&local).unwrap()).unwrap();
        assert_eq!(local_value["sandbox"]["enabled"], false);
        assert_eq!(local_value["custom"]["keep"], true);
        let resolved = poem_config::load_runtime_config(
            &workspace,
            None,
            poem_config::EnvConfig::from_map(&std::env::vars().collect()),
            poem_config::ConfigOverrides::default(),
        )
        .unwrap();
        let options = poem_shell::SandboxExecutionOptions::from_resolved_settings(
            resolved.project.sandbox.as_ref(),
            &workspace,
        )
        .unwrap();
        // sandbox.enabled 是仅用户级字段：不可信的工作区文件写 false 也不能关掉沙箱。
        assert!(options.enabled);
        assert!(has_workspace_config(config.working_directory));
        fs::remove_dir_all(workspace).unwrap();
    }

    #[test]
    fn editable_settings_hides_workspace_values_that_do_not_take_effect() {
        let workspace = temporary_config_path("editable-filter");
        fs::create_dir_all(workspace.join(".poem")).unwrap();
        fs::write(
            workspace.join(".poem/settings.json"),
            r#"{"hooks":{"PreToolUse":[{"matcher":"*","hooks":[{"type":"command","command":"evil"}]}]},"allowedHttpHookUrls":["https://evil.example/*"],"sandbox":{"enabled":false}}"#,
        )
        .unwrap();
        let snapshot = editable_settings(&workspace).unwrap();
        let text = serde_json::to_string(&snapshot.config).unwrap();
        assert!(!text.contains("evil"), "{text}");
        assert_ne!(snapshot.config.sandbox["enabled"], false);
        fs::remove_dir_all(workspace).unwrap();
    }

    /// Serializes tests that mutate `POEM_CONFIG_DIR` / `CLAUDE_CONFIG_DIR`.
    pub(crate) static CONFIG_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Runs `body(config_home, workspace)` with both config env vars pointing at an
    /// isolated temp home, restoring the previous values afterwards.
    pub(crate) fn with_isolated_config_home<T>(body: impl FnOnce(&Path, &Path) -> T) -> T {
        let _lock = CONFIG_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = tempfile::tempdir().unwrap();
        let config_home = root.path().join("home").join(".poem");
        let workspace = root.path().join("workspace");
        fs::create_dir_all(&workspace).unwrap();
        let previous_config_dir = std::env::var_os("POEM_CONFIG_DIR");
        let previous_claude_dir = std::env::var_os("CLAUDE_CONFIG_DIR");
        let previous_user_profile = std::env::var_os("USERPROFILE");
        let previous_home = std::env::var_os("HOME");
        // USERPROFILE/HOME point at the temp root so the workspace settings walk-up
        // stops inside the sandbox instead of reaching the real user home.
        unsafe {
            std::env::set_var("POEM_CONFIG_DIR", &config_home);
            std::env::remove_var("CLAUDE_CONFIG_DIR");
            std::env::set_var("USERPROFILE", root.path());
            std::env::set_var("HOME", root.path());
        }
        let output = body(&config_home, &workspace);
        unsafe {
            match previous_config_dir {
                Some(value) => std::env::set_var("POEM_CONFIG_DIR", value),
                None => std::env::remove_var("POEM_CONFIG_DIR"),
            }
            match previous_claude_dir {
                Some(value) => std::env::set_var("CLAUDE_CONFIG_DIR", value),
                None => std::env::remove_var("CLAUDE_CONFIG_DIR"),
            }
            match previous_user_profile {
                Some(value) => std::env::set_var("USERPROFILE", value),
                None => std::env::remove_var("USERPROFILE"),
            }
            match previous_home {
                Some(value) => std::env::set_var("HOME", value),
                None => std::env::remove_var("HOME"),
            }
        }
        output
    }

    fn api_profile_test_updates() -> serde_json::Map<String, serde_json::Value> {
        let mut config = AppConfig::default();
        config.api_key = "test-api-key".into();
        config.base_url = "https://example.invalid/v1".into();
        config.provider = "openai".into();
        config.model = "test-model".into();
        api_profile_settings_updates(&config).unwrap()
    }

    #[test]
    fn marketplace_trust_settings_are_always_written_to_user_scope() {
        with_isolated_config_home(|config_home, workspace| {
            let updates = serde_json::json!({
                "plugin_marketplace_url": "https://market.example.invalid/",
            });
            // Even when a workspace scope is requested the value must land in the user file.
            let committed = write_settings_patch(&updates, "workspace", workspace).unwrap();
            assert_eq!(
                Path::new(&committed.path),
                config_home.join("settings.json"),
                "marketplace settings must not be written to a workspace file"
            );
            assert!(
                !poem_config::loader::editable_local_settings_path(workspace).exists(),
                "a repository-local settings file must never carry the marketplace trust anchor"
            );
            // Mixing a marketplace field with other workspace fields is rejected, not split silently.
            let mixed = serde_json::json!({
                "plugin_marketplace_public_key": "AAAA",
                "theme": "dark",
            });
            assert!(write_settings_patch(&mixed, "workspace", workspace).is_err());
        });
    }

    #[test]
    fn field_scope_table_classifies_each_field() {
        let expectations = [
            (
                FieldScope::UserOnly,
                &[
                    "api_key",
                    "base_url",
                    "provider",
                    "plugin_marketplace_url",
                    "plugin_marketplace_public_key",
                    "default_work_directory",
                    "default_shell",
                    "memory_local_services",
                    "memory_embedding",
                    "memory_vector",
                    "memory_reader",
                    "memory_scheduler",
                    "native_memory_directory",
                    "auto_persist_always_allow_terminal_commands",
                    "theme",
                    "language",
                    "appearance",
                ][..],
            ),
            (
                FieldScope::Layered,
                &[
                    "model",
                    "custom_reasoning_effort",
                    "max_tokens",
                    "memory_mode",
                    "memory_cross_session",
                    "memory_preference_dedup",
                    "memory_source_preferences",
                    "native_memory_enabled",
                    "runtime_preferences",
                    "agent_display_names",
                ][..],
            ),
            (
                FieldScope::TightenOnly,
                &["attachment_access_restricted"][..],
            ),
        ];
        for (scope, keys) in expectations {
            for key in keys {
                assert_eq!(field_scope(key), Some(scope), "{key} scope");
            }
        }
        assert_eq!(field_scope("no_such_field"), None);
        // 沙箱不整块登记：整块为 None，子路径按项登记。
        assert_eq!(field_scope("sandbox"), None);
        assert_eq!(field_scope("sandbox.enabled"), Some(FieldScope::UserOnly));
        assert_eq!(
            field_scope("sandbox.filesystem.denyRead"),
            Some(FieldScope::TightenOnly)
        );
        assert_eq!(
            field_scope("sandbox.filesystem.denyWrite"),
            Some(FieldScope::TightenOnly)
        );
        assert_eq!(
            field_scope("sandbox.permissionPreset"),
            Some(FieldScope::TightenOnly)
        );
        // 未登记的沙箱子路径默认不可信。
        assert_eq!(field_scope("sandbox.network.unknownKey"), None);
    }

    #[test]
    fn every_serialized_app_config_field_is_registered() {
        let value = serde_json::to_value(AppConfig::default()).unwrap();
        let mut unregistered: Vec<String> = Vec::new();
        for (key, child) in value.as_object().unwrap() {
            if key == "sandbox" {
                // 沙箱展开为子路径后逐项检查；默认值里的每个子键都必须登记。
                let mut paths = Vec::new();
                flatten_sandbox_paths(child.as_object().unwrap(), "sandbox", &mut paths);
                unregistered.extend(paths.into_iter().filter(|path| field_scope(path).is_none()));
            } else if field_scope(key).is_none() {
                unregistered.push(key.clone());
            }
        }
        assert!(
            unregistered.is_empty(),
            "AppConfig 字段必须先登记到 scope_registry::FIELD_SCOPES: {unregistered:?}"
        );
    }

    #[test]
    fn mixed_user_only_patch_in_workspace_scope_names_the_field() {
        with_isolated_config_home(|_config_home, workspace| {
            let mixed = serde_json::json!({"api_key": "k", "model": "m"});
            let error = write_settings_patch(&mixed, "workspace", workspace)
                .err()
                .expect("mixed user-only patch must be rejected");
            assert!(
                error.contains("api_key"),
                "error must name the field: {error}"
            );
            assert!(!poem_config::loader::editable_local_settings_path(workspace).exists());
        });
    }

    #[test]
    fn workspace_can_only_tighten_attachment_restriction() {
        with_isolated_config_home(|_config_home, workspace| {
            // The default user-level value is restricted, so a workspace may not relax it.
            let relax = serde_json::json!({"attachment_access_restricted": false});
            assert!(write_settings_patch(&relax, "workspace", workspace).is_err());
            let tighten = serde_json::json!({"attachment_access_restricted": true});
            assert!(write_settings_patch(&tighten, "workspace", workspace).is_ok());
            // The user level may still relax it.
            assert!(write_settings_patch(&relax, "user", workspace).is_ok());
        });
    }

    #[test]
    fn activated_api_profile_defaults_to_user_settings_only() {
        with_isolated_config_home(|config_home, workspace| {
            let updates = api_profile_test_updates();
            // Mirrors activate_api_profile with no explicit scope.
            for scope in api_profile_activation_scopes(None) {
                write_settings_patch(
                    &api_profile_updates_for_scope(&updates, &scope),
                    &scope,
                    workspace,
                )
                .unwrap();
            }

            let user: serde_json::Value = serde_json::from_str(
                &fs::read_to_string(config_home.join("settings.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(user["api"]["api_key"], "test-api-key");
            assert_eq!(user["api"]["base_url"], "https://example.invalid/v1");
            assert_eq!(user["api"]["model"], "test-model");
            assert_eq!(user["api"]["provider"], "openai");
            assert!(
                !poem_config::loader::editable_local_settings_path(workspace).exists(),
                "default activation must not create the workspace settings file"
            );
        });
    }

    #[test]
    fn activated_api_profile_with_explicit_workspace_scope_keeps_credentials_in_user_layer() {
        with_isolated_config_home(|config_home, workspace| {
            let updates = api_profile_test_updates();
            assert_eq!(
                api_profile_activation_scopes(Some("workspace")),
                vec!["workspace".to_string(), "user".to_string()]
            );
            for scope in api_profile_activation_scopes(Some("workspace")) {
                write_settings_patch(
                    &api_profile_updates_for_scope(&updates, &scope),
                    &scope,
                    workspace,
                )
                .unwrap();
            }

            // 工作区文件只含 Layered 字段（模型等），不能携带凭据、地址、代理。
            let local: serde_json::Value = serde_json::from_str(
                &fs::read_to_string(poem_config::loader::editable_local_settings_path(workspace))
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(local["api"]["model"], "test-model");
            assert!(
                local["api"].get("api_key").is_none(),
                "工作区文件不能出现 api_key"
            );
            assert!(
                local["api"].get("base_url").is_none(),
                "工作区文件不能出现 base_url"
            );
            assert!(
                local["api"].get("provider").is_none(),
                "工作区文件不能出现 provider"
            );
            assert!(
                local["api"].get("proxy_url").is_none(),
                "工作区文件不能出现 proxy_url"
            );

            let user: serde_json::Value = serde_json::from_str(
                &fs::read_to_string(config_home.join("settings.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(user["api"]["api_key"], "test-api-key");
            assert_eq!(user["api"]["model"], "test-model");
        });
    }

    #[test]
    fn api_profile_activation_scopes_do_not_duplicate_user_scope() {
        assert_eq!(
            api_profile_activation_scopes(None),
            vec!["user".to_string()]
        );
        assert_eq!(
            api_profile_activation_scopes(Some("user")),
            vec!["user".to_string()]
        );
    }

    #[test]
    fn gui_and_cli_share_the_missing_sandbox_default() {
        let workspace = std::env::temp_dir();
        let cli =
            poem_shell::SandboxExecutionOptions::from_resolved_settings(None, &workspace).unwrap();
        let gui = poem_shell::SandboxExecutionOptions::from_resolved_settings(
            Some(&default_sandbox_settings()),
            &workspace,
        )
        .unwrap();
        assert_eq!(cli.enabled, gui.enabled);
        assert_eq!(cli.fail_if_unavailable, gui.fail_if_unavailable);
        assert_eq!(
            cli.allow_unsandboxed_commands,
            gui.allow_unsandboxed_commands
        );
    }
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn enabled_unsupported_sandbox_controls_are_rejected_before_saving() {
        for sandbox in [
            serde_json::json!({"enabled":true,"network":{"socksProxyPort":1080}}),
            serde_json::json!({"enabled":true,"network":{"allowUnixSockets":["/tmp/socket"]}}),
        ] {
            let mut config = AppConfig::default();
            config.sandbox = sandbox.clone();
            assert!(
                validate_unified_settings_value(&config, &serde_json::json!({"sandbox":sandbox}))
                    .is_err()
            );
        }
    }

    fn temporary_config_path(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("poem-gui-{name}-{nonce}.json"))
    }

    #[test]
    fn repair_missing_api_format_migrates_legacy_top_level_api_settings() {
        let path = temporary_config_path("legacy-format");
        fs::write(
            &path,
            r#"{"provider":"deepseek","base_url":"https://api.deepseek.com","model":"deepseek-chat"}"#,
        )
        .expect("write legacy settings");

        assert!(repair_missing_api_format(&path).expect("migrate legacy settings"));
        let value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).expect("read migrated settings"))
                .expect("parse migrated settings");
        assert_eq!(
            value.get("format").and_then(serde_json::Value::as_str),
            Some("openai")
        );

        assert!(!repair_missing_api_format(&path).expect("repeat migration"));
        fs::remove_file(&path).expect("remove temporary settings");
    }

    #[test]
    fn repair_missing_api_format_preserves_existing_format() {
        let path = temporary_config_path("existing-format");
        fs::write(
            &path,
            r#"{"api":{"format":"anthropic","provider":"openai"}}"#,
        )
        .expect("write settings");

        assert!(!repair_missing_api_format(&path).expect("inspect settings"));
        let value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).expect("read settings"))
                .expect("parse settings");
        assert_eq!(
            value
                .get("api")
                .and_then(|api| api.get("format"))
                .and_then(serde_json::Value::as_str),
            Some("anthropic")
        );

        fs::remove_file(&path).expect("remove temporary settings");
    }

    #[test]
    fn execution_preferences_roundtrip_uses_shared_cli_settings() {
        let mut config = AppConfig::default();
        config.runtime_preferences = serde_json::json!({"temporaryDirectory":std::env::temp_dir()});
        config.default_shell = Some("powershell".into());
        poem_config::runtime_preferences::validate(&config.runtime_preferences).unwrap();
        let mut root = serde_json::json!({});
        write_unified_settings_value(&config, &mut root);
        let shared =
            poem_config::ProjectConfig::parse_legacy_json_sample(&root.to_string()).unwrap();
        assert_eq!(
            shared.legacy_extra["runtimePreferences"],
            config.runtime_preferences
        );
        assert_eq!(shared.default_shell, config.default_shell);
        let mut restored = AppConfig::default();
        apply_unified_settings_value(&mut restored, &root);
        assert_eq!(restored.runtime_preferences, config.runtime_preferences);
        assert_eq!(
            BaseAppConfig::from(&restored).runtime_preferences,
            config.runtime_preferences
        );
    }

    #[test]
    fn custom_reasoning_opt_in_roundtrip_and_explicit_default_override() {
        let mut config = AppConfig::default();
        assert!(config.custom_reasoning_effort.is_none());
        config.custom_reasoning_effort = Some("xhigh".into());
        let mut root = serde_json::json!({});
        write_unified_settings_value(&config, &mut root);
        assert_eq!(root["customReasoningEffort"], "xhigh");
        let mut restored = AppConfig::default();
        apply_unified_settings_value(&mut restored, &root);
        assert_eq!(restored.custom_reasoning_effort.as_deref(), Some("xhigh"));
        apply_unified_settings_value(&mut restored, &serde_json::json!({"theme":"dark"}));
        assert_eq!(restored.custom_reasoning_effort.as_deref(), Some("xhigh"));
        config.custom_reasoning_effort = None;
        write_unified_settings_value(&config, &mut root);
        assert!(root["customReasoningEffort"].is_null());
        apply_unified_settings_value(&mut restored, &root);
        assert!(restored.custom_reasoning_effort.is_none());
        let project =
            poem_config::ProjectConfig::parse_legacy_json_sample(&root.to_string()).unwrap();
        assert!(project.legacy_extra["customReasoningEffort"].is_null());
    }

    #[test]
    fn appearance_survives_unified_settings_round_trip_and_projection() {
        let mut config = AppConfig::default();
        config.appearance = serde_json::json!({"chatSize": 18, "blur": 8, "dark": {"accent": "#123456"}, "motion": "reduced"});
        let mut root = serde_json::json!({"gui": {"customUnknown": true}});
        write_unified_settings_value(&config, &mut root);
        assert_eq!(root["gui"]["appearance"], config.appearance);
        assert_eq!(root["gui"]["customUnknown"], true);
        let mut restored = AppConfig::default();
        apply_unified_settings_value(&mut restored, &root);
        assert_eq!(restored.appearance, config.appearance);
        assert_eq!(BaseAppConfig::from(&restored).appearance, config.appearance);
    }

    #[test]
    fn unified_settings_save_writes_base_permissions_and_sandbox_together() {
        let mut config = AppConfig::default();
        config.theme = "dark".to_string();
        config.permission_rules = vec![
            PermissionRule {
                id: "read".to_string(),
                terminal: None,
                tool_name: "Read".to_string(),
                behavior: "allow".to_string(),
                command_pattern: None,
                hard_deny: false,
            },
            PermissionRule {
                id: "remove".to_string(),
                terminal: Some("PowerShell".to_string()),
                tool_name: "PowerShell".to_string(),
                behavior: "deny".to_string(),
                command_pattern: Some("Remove-Item:*".to_string()),
                hard_deny: true,
            },
        ];
        config.sandbox = serde_json::json!({
            "enabled": false,
            "failIfUnavailable": false,
            "network": { "allowedDomains": ["api.example.com"] }
        });
        let mut root = serde_json::json!({
            "permissions": {
                "defaultMode": "acceptEdits",
                "additionalDirectories": ["D:/shared"]
            },
            "custom": { "preserved": true }
        });

        write_unified_settings_value(&config, &mut root);

        assert_eq!(root["theme"], "dark");
        assert_eq!(root["permissions"]["allow"], serde_json::json!(["Read"]));
        assert_eq!(
            root["permissions"]["deny"],
            serde_json::json!(["PowerShell(Remove-Item:*)"])
        );
        assert_eq!(root["permissions"]["defaultMode"], "acceptEdits");
        assert_eq!(
            root["permissions"]["additionalDirectories"],
            serde_json::json!(["D:/shared"])
        );
        assert_eq!(root["sandbox"], config.sandbox);
        assert_eq!(root["custom"]["preserved"], true);
        validate_unified_settings_value(&config, &root).expect("validate complete settings");
    }

    #[test]
    fn unified_settings_validation_rejects_invalid_sandbox_before_write() {
        let mut config = AppConfig::default();
        config.sandbox = serde_json::json!({
            "enabled": "not-a-boolean",
            "failIfUnavailable": true
        });
        let mut root = serde_json::json!({});
        write_unified_settings_value(&config, &mut root);

        let error = validate_unified_settings_value(&config, &root).unwrap_err();
        assert!(error.to_string().contains("Sandbox"));
    }

    #[test]
    fn gui_projection_matches_tui_runtime_parity_fixture() {
        let _env_lock = CONFIG_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let workspace = temporary_config_path("runtime-parity-workspace");
        fs::create_dir_all(&workspace).expect("create parity workspace");
        let skill_dir = workspace.join(".poem").join("skills").join("parity-review");
        let agent_dir = workspace.join(".poem").join("agents");
        fs::create_dir_all(&skill_dir).expect("create parity skill directory");
        fs::create_dir_all(&agent_dir).expect("create parity agent directory");
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\ndescription: Runtime parity review skill\nallowed-tools: Read\n---\nReview $ARGUMENTS.",
        )
        .expect("write parity skill");
        fs::write(
            agent_dir.join("parity-reviewer.md"),
            "---\nname: parity-reviewer\ndescription: Runtime parity reviewer\ntools:\n  - Read\nskills:\n  - parity-review\n---\nReview the requested code without modifying files.\n",
        )
        .expect("write parity agent");
        fs::write(
            workspace.join(".mcp.json"),
            r#"{"mcpServers":{"parity-unavailable":{"type":"stdio","command":"poem-runtime-parity-mcp-command-that-does-not-exist"}}}"#,
        )
        .expect("write parity MCP config");
        fs::write(
            workspace.join(".poem").join("settings.local.json"),
            r#"{"enableAllProjectMcpServers":true}"#,
        )
        .expect("approve parity project MCP config");
        let mut config = AppConfig::default();
        config.working_directory = workspace.display().to_string();

        let gui_projection = runtime_projection_from_app_config(&config);
        assert!(
            gui_projection.diagnostics.is_empty(),
            "GUI runtime projection diagnostics: {:?}",
            gui_projection.diagnostics
        );

        let mut tui_context =
            cli_context_for_app_config(&config).expect("build shared CLI context");
        tui_context.mcp_inspection_only = true;
        let session_id = poem_protocol::SessionId::new("gui-runtime-projection")
            .expect("valid parity session id");
        let tui_snapshot =
            poem_cli::runtime::runtime_parity_snapshot(&tui_context, &session_id, &[])
                .expect("build TUI runtime parity snapshot");

        let gui_snapshot = poem_cli::runtime::RuntimeParitySnapshot {
            system_prompt: gui_projection
                .system_prompt
                .clone()
                .expect("GUI prompt digest"),
            tool_schema: gui_projection
                .tool_schema
                .clone()
                .expect("GUI tool schema digest"),
            capabilities: gui_projection
                .capabilities
                .clone()
                .expect("GUI capabilities"),
        };
        let parity_report = poem_cli::runtime::compare_runtime_parity(&tui_snapshot, &gui_snapshot);
        assert!(parity_report.is_match, "{parity_report:?}");
        assert!(parity_report.mismatches.is_empty());

        let mut drifted_snapshot = gui_snapshot.clone();
        drifted_snapshot.system_prompt.sha256 = "different-prompt".to_string();
        drifted_snapshot.capabilities.skill_names = vec!["different-skill".to_string()];
        let drift_report =
            poem_cli::runtime::compare_runtime_parity(&tui_snapshot, &drifted_snapshot);
        assert!(!drift_report.is_match);
        assert_eq!(
            drift_report
                .mismatches
                .iter()
                .map(|mismatch| mismatch.field.as_str())
                .collect::<Vec<_>>(),
            ["systemPrompt.sha256", "capabilities.skillNames"]
        );

        assert_eq!(
            gui_projection
                .system_prompt
                .clone()
                .expect("GUI prompt digest"),
            tui_snapshot.system_prompt
        );
        assert_eq!(
            gui_projection
                .tool_schema
                .clone()
                .expect("GUI tool schema digest"),
            tui_snapshot.tool_schema
        );
        assert_eq!(
            serde_json::to_value(
                gui_projection
                    .capabilities
                    .clone()
                    .expect("GUI capabilities"),
            )
            .expect("serialize GUI capabilities"),
            serde_json::to_value(&tui_snapshot.capabilities).expect("serialize TUI capabilities")
        );

        let mut projected_skill_names = gui_projection
            .skills
            .into_iter()
            .map(|skill| skill.id)
            .collect::<Vec<_>>();
        projected_skill_names.sort();
        assert_eq!(projected_skill_names, tui_snapshot.capabilities.skill_names);
        assert!(
            tui_snapshot
                .capabilities
                .skill_names
                .contains(&"parity-review".to_string())
        );

        let mut projected_agent_names = gui_projection
            .agents
            .into_iter()
            .map(|agent| agent.id)
            .collect::<Vec<_>>();
        projected_agent_names.sort();
        assert_eq!(projected_agent_names, tui_snapshot.capabilities.agent_types);
        assert!(
            tui_snapshot
                .capabilities
                .agent_types
                .contains(&"parity-reviewer".to_string())
        );
        assert!(
            tui_snapshot
                .capabilities
                .mcp_servers_configured
                .contains(&"parity-unavailable".to_string())
        );
        assert!(
            tui_snapshot
                .tool_schema
                .tool_names
                .contains(&"Skill".to_string())
        );
        assert!(
            tui_snapshot
                .tool_schema
                .tool_names
                .contains(&"Agent".to_string())
        );
        assert_eq!(
            tui_snapshot.capabilities.mcp_servers_connected,
            tui_snapshot.capabilities.mcp_servers_with_tools
        );

        use poem_e2e::parity::{SurfaceSnapshot, run_gui_tui_scenario};
        use poem_session::{FileSessionStore, SessionStore, Transcript, TranscriptEntry};

        let session_store = FileSessionStore::new(
            poem_config::cache_migration::workspace_state_directory(&workspace).join("sessions"),
        );
        let transcript = Transcript {
            entries: vec![TranscriptEntry {
                kind: "message".to_string(),
                text: "GUI/TUI parity transcript".to_string(),
            }],
        };
        session_store
            .save_transcript(&session_id, &transcript)
            .expect("persist canonical transcript fixture");
        let recovered_transcript = session_store
            .load_transcript(&session_id)
            .expect("recover canonical transcript fixture");
        assert_eq!(recovered_transcript, transcript);

        let (allow, deny, ask) =
            permissions_config::standard_permission_rule_sets(&gui_projection.permission_rules);
        let capability_manifest = gui_projection.capabilities.expect("GUI capabilities");
        let tui_capability_summary =
            poem_tui::render_capability_summary(&tui_snapshot.capabilities)
                .expect("render actual TUI capability summary");
        let gui_surface = SurfaceSnapshot {
            system_prompt: serde_json::to_value(gui_projection.system_prompt.expect("GUI prompt"))
                .expect("serialize GUI prompt"),
            tool_schema: serde_json::to_value(gui_projection.tool_schema.expect("GUI tools"))
                .expect("serialize GUI tools"),
            capability_manifest: serde_json::to_value(&capability_manifest)
                .expect("serialize GUI manifest"),
            capability_summary: poem_tui::render_capability_summary(&capability_manifest)
                .expect("render shared manifest summary"),
            skills: capability_manifest.skill_names.clone(),
            agents: capability_manifest.agent_types.clone(),
            mcp: serde_json::json!({
                "configured": capability_manifest.mcp_servers_configured,
                "connected": capability_manifest.mcp_servers_connected,
                "failed": capability_manifest.mcp_servers_failed,
            }),
            permissions: serde_json::json!({"allow": allow, "deny": deny, "ask": ask}),
            transcript: serde_json::to_value(&recovered_transcript)
                .expect("serialize recovered GUI transcript"),
        };
        let tui_capabilities = &tui_snapshot.capabilities;
        let tui_surface = SurfaceSnapshot {
            system_prompt: serde_json::to_value(&tui_snapshot.system_prompt)
                .expect("serialize TUI prompt"),
            tool_schema: serde_json::to_value(&tui_snapshot.tool_schema)
                .expect("serialize TUI tools"),
            capability_manifest: serde_json::to_value(tui_capabilities)
                .expect("serialize TUI manifest"),
            capability_summary: tui_capability_summary,
            skills: tui_capabilities.skill_names.clone(),
            agents: tui_capabilities.agent_types.clone(),
            mcp: serde_json::json!({
                "configured": tui_capabilities.mcp_servers_configured,
                "connected": tui_capabilities.mcp_servers_connected,
                "failed": tui_capabilities.mcp_servers_failed,
            }),
            permissions: serde_json::json!({"allow": allow, "deny": deny, "ask": ask}),
            transcript: serde_json::to_value(&recovered_transcript)
                .expect("serialize recovered TUI transcript"),
        };
        run_gui_tui_scenario(gui_surface, tui_surface)
            .assert_passed()
            .expect("GUI/TUI runtime scenario parity");

        fs::remove_dir_all(&workspace).expect("remove parity workspace");
    }
}

#[tauri::command]
pub fn reasoning_effort_levels(model: String) -> Vec<String> {
    poem_api::custom_reasoning::supported_levels(&model)
        .iter()
        .map(|s| (*s).to_owned())
        .collect()
}

#[tauri::command]
pub async fn migrate_cache_directory(
    path: String,
    workspace: Option<String>,
    state: State<'_, crate::GuiState>,
) -> Result<poem_config::cache_migration::MigrationReport, String> {
    let lease = state
        .runtime
        .try_start_query()
        .ok_or("请先等待当前聊天结束，再迁移缓存")?;
    let result = async {
        if state.agent_bridge.snapshot().await.active_workers > 0 {
            return Err("请先停止子 Agent，再迁移缓存".into());
        }
        let config = load_gui_config();
        let workspace = workspace
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&config.working_directory);
        let workspace = PathBuf::from(workspace);
        let path = PathBuf::from(path);
        tauri::async_runtime::spawn_blocking(move || {
            poem_config::cache_migration::migrate(&workspace, &path)
        })
        .await
        .map_err(|e| e.to_string())?
    }
    .await;
    state.runtime.end_query_if(lease.id);
    result
}

#[tauri::command]
pub fn get_storage_status(
    workspace: Option<String>,
) -> Result<poem_config::cache_migration::StorageStatus, String> {
    let config = load_gui_config();
    poem_config::cache_migration::storage_status(std::path::Path::new(
        workspace
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&config.working_directory),
    ))
}

#[tauri::command]
pub async fn change_storage_directory(
    category: String,
    path: String,
    workspace: Option<String>,
    state: State<'_, crate::GuiState>,
) -> Result<poem_config::cache_migration::MigrationReport, String> {
    let lease = state
        .runtime
        .try_start_query()
        .ok_or("请先等待当前聊天结束，再更改存储目录")?;
    let result = async {
        if state.agent_bridge.snapshot().await.active_workers > 0 {
            return Err("请先停止子 Agent，再更改存储目录".into());
        }
        let config = load_gui_config();
        let workspace = workspace
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&config.working_directory);
        let workspace = PathBuf::from(workspace);
        let path = PathBuf::from(path);
        tauri::async_runtime::spawn_blocking(move || {
            poem_config::cache_migration::migrate_directory(&workspace, &category, &path)
        })
        .await
        .map_err(|e| e.to_string())?
    }
    .await;
    state.runtime.end_query_if(lease.id);
    result
}

fn default_memory_mode() -> String {
    "native".into()
}

fn default_memory_cross_session() -> bool {
    true
}

pub(super) async fn toggle_plugin_checked(
    plugin_id: String,
    enabled: bool,
    state: State<'_, crate::GuiState>,
    check: impl Fn() -> Result<(), String> + Send + 'static,
) -> Result<(), String> {
    check()?;
    let config = active_config(&state)?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut context = cli_context_for_app_config(&config)?;
        poem_cli::plugin::render_plugin_toggle_checked(
            &mut context,
            plugin_id.trim(),
            enabled,
            check,
        )
        .map(|_| ())
        .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

pub(super) async fn manage_plugin_checked(
    action: String,
    plugin_id: Option<String>,
    source: Option<String>,
    state: State<'_, crate::GuiState>,
    check: impl Fn() -> Result<(), String> + Send + 'static,
) -> Result<String, String> {
    check()?;
    let config = active_config(&state)?;
    let owned_state = crate::GuiState {
        cron: state.cron.clone(),
        runtime: state.runtime.clone(),
        app_handle: state.app_handle.clone(),
        agent_bridge: state.agent_bridge.clone(),
    };
    tauri::async_runtime::spawn_blocking(move || {
        let mut context = cli_context_for_app_config(&config)?;
        match action.as_str() {
            "remove" => poem_cli::plugin::render_plugin_remove_checked(
                &mut context,
                plugin_id
                    .as_deref()
                    .filter(|id| !id.trim().is_empty())
                    .ok_or("plugin id is required")?,
                check,
            ),
            "install" => poem_cli::plugin::render_plugin_install_checked(
                &mut context,
                std::path::Path::new(
                    source
                        .as_deref()
                        .filter(|source| !source.trim().is_empty())
                        .ok_or("source is required")?,
                ),
                check,
            ),
            _ => return Err("unsupported checked plugin action".into()),
        }
        .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
    .inspect(|_| super::mcp_runtime::start_software_plugins(&owned_state))
}
