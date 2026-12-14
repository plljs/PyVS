//! API 档案（API profiles）只读访问。
//!
//! GUI 把档案保存在 `cache_migration::api_profiles_directory()/api-profiles.json`，
//! 根节点可以是数组，也可以是单个对象。本模块只读取该文件，不写入。
//! 错误信息不会包含 `api_key`。

use std::path::Path;

use serde::{Deserialize, Serialize};

/// 与 GUI `ApiProfile` 对齐的最小字段集合；未知字段会被忽略。
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct ApiProfile {
    pub id: String,
    pub name: String,
    pub api_key: String,
    pub base_url: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub kind: String,
}

/// 手写 `Debug`：`api_key` 不输出明文。
impl std::fmt::Debug for ApiProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiProfile")
            .field("id", &self.id)
            .field("name", &self.name)
            .field(
                "api_key",
                &if self.api_key.is_empty() {
                    ""
                } else {
                    "<redacted>"
                },
            )
            .field("base_url", &self.base_url)
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("models", &self.models)
            .field("kind", &self.kind)
            .finish()
    }
}

/// 从默认位置读取 API 档案。文件不存在或空白时返回空列表。
pub fn load_api_profiles() -> Result<Vec<ApiProfile>, String> {
    let path = crate::cache_migration::api_profiles_directory().join("api-profiles.json");
    load_api_profiles_from(&path)
}

/// 从指定路径读取 API 档案（供测试与调用方注入路径使用）。
pub fn load_api_profiles_from(path: &Path) -> Result<Vec<ApiProfile>, String> {
    read_profile_values(path)?
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            serde_json::from_value::<ApiProfile>(item).map_err(|e| {
                format!(
                    "读取 API 配置失败（第 {} 项）：字段格式无效（{:?}）",
                    index + 1,
                    e.classify()
                )
            })
        })
        .collect()
}

fn read_profile_values(path: &Path) -> Result<Vec<serde_json::Value>, String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(format!(
                "读取 API 配置失败（{}）：{}",
                path.display(),
                e.kind()
            ));
        }
    };
    if bytes.iter().all(|byte| byte.is_ascii_whitespace()) {
        return Ok(Vec::new());
    }
    // 语法错误信息只含行列号和语法描述，不回显文件内容，因此不会泄露密钥。
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| {
        format!(
            "读取 API 配置失败（{}）：JSON 格式无效（{}）",
            path.display(),
            e
        )
    })?;
    let items = match value {
        serde_json::Value::Array(items) => items,
        object @ serde_json::Value::Object(_) => vec![object],
        _ => {
            return Err(format!(
                "读取 API 配置失败（{}）：根节点必须是数组或对象",
                path.display()
            ));
        }
    };
    Ok(items)
}

/// Complete request settings for a child Agent. Never serialize credentials into
/// task metadata, tool schemas or transcript snapshots; persist only the profile ID.
#[derive(Clone, Deserialize)]
pub struct AgentApiProfile {
    pub id: String,
    pub name: String,
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub model_settings: std::collections::BTreeMap<String, crate::ApiConfig>,
    #[serde(flatten)]
    pub api: crate::ApiConfig,
}

fn enabled_by_default() -> bool {
    true
}

impl AgentApiProfile {
    pub fn supports_agents(&self) -> bool {
        self.enabled && matches!(self.kind.trim(), "" | "text" | "both")
    }

    pub fn api_for_model(&self, model: Option<&str>) -> crate::ApiConfig {
        let mut api = self.api.clone();
        let provider = api
            .provider
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "openai".into());
        // GUI profiles store the wire protocol in `provider`.
        if api.format == "auto" && matches!(provider.as_str(), "openai" | "responses" | "anthropic")
        {
            api.format = provider.clone();
        }
        api.provider = Some(provider);
        api.api_key = Some(api.api_key.unwrap_or_default());
        api.base_url = Some(api.base_url.unwrap_or_default());
        if api.max_tokens == Some(0) {
            api.max_tokens = Some(crate::schema::DEFAULT_MAX_TOKENS);
        }
        if let Some(model) = model {
            api.model = Some(model.to_string());
        }
        if let Some(settings) = api
            .model
            .as_deref()
            .and_then(|model| self.model_settings.get(model))
        {
            api.max_tokens = settings.max_tokens.or(api.max_tokens);
            api.context_window = settings.context_window.or(api.context_window);
            api.temperature = settings.temperature;
            api.top_p = settings.top_p;
            api.input_price_per_million = settings.input_price_per_million;
            api.output_price_per_million = settings.output_price_per_million;
        }
        api
    }
}

pub fn load_agent_api_profiles() -> Result<Vec<AgentApiProfile>, String> {
    load_agent_api_profiles_from(
        &crate::cache_migration::api_profiles_directory().join("api-profiles.json"),
    )
}

pub fn load_agent_api_profiles_from(path: &Path) -> Result<Vec<AgentApiProfile>, String> {
    read_profile_values(path)?
        .into_iter()
        .enumerate()
        .map(|(index, value)| {
            serde_json::from_value(value)
                .map_err(|_| format!("读取 API 配置失败（第 {} 项）：字段格式无效", index + 1))
        })
        .collect()
}

/// Prefer stable IDs, then exact configured names, then an unambiguous protocol.
/// Ambiguity is an error: two OpenAI-compatible gateways may have different keys.
pub fn resolve_agent_api_profile<'a>(
    profiles: &'a [AgentApiProfile],
    selector: &str,
) -> Result<&'a AgentApiProfile, String> {
    let selector = selector.trim();
    if let Some(profile) = profiles.iter().find(|profile| profile.id == selector) {
        return if profile.supports_agents() {
            Ok(profile)
        } else {
            Err("所选供应商已停用或不支持文本 Agent".into())
        };
    }
    let named: Vec<_> = profiles
        .iter()
        .filter(|profile| profile.supports_agents() && profile.name.eq_ignore_ascii_case(selector))
        .collect();
    let matches = if named.is_empty() {
        profiles
            .iter()
            .filter(|profile| {
                profile.supports_agents()
                    && profile
                        .api
                        .provider
                        .as_deref()
                        .is_some_and(|value| value.eq_ignore_ascii_case(selector))
            })
            .collect()
    } else {
        named
    };
    match matches.as_slice() {
        [profile] => Ok(*profile),
        [] => Err("未找到可用的子 Agent 供应商，请先在 API 设置中配置并启用供应商".into()),
        _ => Err("供应商名称匹配多个配置，请使用明确的 API 配置 ID 或名称".into()),
    }
}

/// 返回档案的模型列表：`model` 在前，其后为 `models`；去除首尾空白与空串，并保持顺序去重。
pub fn profile_models(profile: &ApiProfile) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    let candidates =
        std::iter::once(profile.model.as_str()).chain(profile.models.iter().map(String::as_str));
    for candidate in candidates {
        let trimmed = candidate.trim();
        if trimmed.is_empty() || result.iter().any(|existing| existing == trimmed) {
            continue;
        }
        result.push(trimmed.to_string());
    }
    result
}

fn normalize_base_url(url: &str) -> &str {
    url.trim().trim_end_matches('/')
}

/// 查找与当前运行配置对应的档案。
///
/// - `base_url` 与 `api_key` 必须都为 `Some`，且与档案的 `base_url`（忽略末尾 `/`）和 `api_key` 完全相等，否则返回 `None`。
/// - `kind` 为 `image` 的档案不参与匹配。
/// - 多个匹配时，优先返回 `model` 出现在 [`profile_models`] 中的档案；否则返回第一个匹配。
pub fn find_active_profile<'a>(
    profiles: &'a [ApiProfile],
    base_url: Option<&str>,
    api_key: Option<&str>,
    model: Option<&str>,
) -> Option<&'a ApiProfile> {
    let base_url = normalize_base_url(base_url?);
    let api_key = api_key?;
    let matches: Vec<&ApiProfile> = profiles
        .iter()
        .filter(|profile| !profile.kind.trim().eq_ignore_ascii_case("image"))
        .filter(|profile| normalize_base_url(&profile.base_url) == base_url)
        .filter(|profile| profile.api_key == api_key)
        .collect();
    if let Some(model) = model.map(str::trim).filter(|m| !m.is_empty()) {
        if let Some(found) = matches
            .iter()
            .copied()
            .find(|profile| profile_models(profile).iter().any(|m| m == model))
        {
            return Some(found);
        }
    }
    matches.into_iter().next()
}

/// GUI「API 格式」下拉的取值与文案，顺序与 `ApiSettings.tsx` 一致。
pub const API_FORMATS: [(&str, &str); 4] = [
    ("openai", "兼容供应商 · OpenAI 协议 (/chat/completions)"),
    ("responses", "OpenAI · Responses (/responses)"),
    ("anthropic", "兼容供应商 · Anthropic 协议 (/messages)"),
    ("auto", "自动探测 (auto)"),
];

const GROUP_CUSTOM: &str = "自定义供应商";
/// 分组显示顺序，与 `ApiSettings.tsx` 的 `BUILTIN_GROUPS` 一致，末尾为兜底分组。
const PROVIDER_GROUP_ORDER: [&str; 5] = ["智谱", "OpenAI", "Anthropic", "DeepSeek", GROUP_CUSTOM];

/// 与 JS 的 `/keyword/i` 测试等价：各字段按空格拼接后做 ASCII 大小写不敏感的子串匹配。
/// 关键字本身不含空格，因此拼接不会造成跨字段误命中。
fn any_field_contains_ci(fields: &[&str], needles: &[&str]) -> bool {
    let joined = fields
        .iter()
        .map(|field| field.to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    needles.iter().any(|needle| joined.contains(needle))
}

/// 与 `ApiSettings.tsx` 的 `BUILTIN_GROUPS` 按顺序逐条匹配，第一个命中的分组即为结果，未命中归入「自定义供应商」。
pub fn provider_group_of(profile: &ApiProfile) -> &'static str {
    let provider = profile.provider.as_str();
    let base_url = profile.base_url.as_str();
    let model = profile.model.as_str();
    // 智谱：provider / base_url / model 匹配 bigmodel|zhipu|glm
    if any_field_contains_ci(&[provider, base_url, model], &["bigmodel", "zhipu", "glm"]) {
        "智谱"
    // OpenAI：provider / base_url 匹配 openai|api.openai（后者已被前者覆盖）
    } else if any_field_contains_ci(&[provider, base_url], &["openai"]) {
        "OpenAI"
    // Anthropic：provider / base_url / model 匹配 anthropic|claude
    } else if any_field_contains_ci(&[provider, base_url, model], &["anthropic", "claude"]) {
        "Anthropic"
    // DeepSeek：provider / base_url / model 匹配 deepseek
    } else if any_field_contains_ci(&[provider, base_url, model], &["deepseek"]) {
        "DeepSeek"
    } else {
        GROUP_CUSTOM
    }
}

/// 按分组返回档案下标。分组顺序与 GUI 一致，空分组省略；`kind` 为 `image` 的档案不参与。
pub fn group_profiles(profiles: &[ApiProfile]) -> Vec<(&'static str, Vec<usize>)> {
    let mut groups: Vec<(&'static str, Vec<usize>)> = PROVIDER_GROUP_ORDER
        .iter()
        .map(|name| (*name, Vec::new()))
        .collect();
    for (index, profile) in profiles.iter().enumerate() {
        if profile.kind.trim().eq_ignore_ascii_case("image") {
            continue;
        }
        let group = provider_group_of(profile);
        if let Some((_, indices)) = groups.iter_mut().find(|(name, _)| *name == group) {
            indices.push(index);
        }
    }
    groups.retain(|(_, indices)| !indices.is_empty());
    groups
}

fn profile_has_id(value: &serde_json::Value, id: &str) -> bool {
    value.get("id").and_then(serde_json::Value::as_str) == Some(id)
}

fn set_provider_key(value: &mut serde_json::Value, provider: &str) -> Result<(), String> {
    value
        .as_object_mut()
        .ok_or_else(|| "API 配置项不是对象".to_string())?
        .insert(
            "provider".to_string(),
            serde_json::Value::String(provider.to_string()),
        );
    Ok(())
}

/// 生产路径：修改 `api_profiles_directory()/api-profiles.json` 中指定档案的 `provider`。
///
/// 使用 `resolve_directory` 解析路径而非 `api_profiles_directory()`，避免存储配置不可用时 panic。
pub fn set_profile_provider(id: &str, provider: &str) -> Result<(), String> {
    let directory = crate::cache_migration::resolve_directory(Path::new(""), "api-profiles")?;
    set_profile_provider_at(&directory.join("api-profiles.json"), id, provider)
}

/// 在指定文件中只修改目标档案的 `provider` 键，其余所有字段（含未知字段）原样保留。
///
/// - 根节点可以是数组或单个对象，写回时保持原形态；
/// - `provider` 必须属于 [`API_FORMATS`]，`id` 必须存在，否则返回 `Err` 且不修改文件；
/// - 写入通过 `private_file::write_atomic`（临时文件 + 替换）完成；
/// - 错误信息不包含 `api_key` 或文件内容。
pub fn set_profile_provider_at(path: &Path, id: &str, provider: &str) -> Result<(), String> {
    if !API_FORMATS.iter().any(|(value, _)| *value == provider) {
        return Err("不支持的 API 格式".to_string());
    }
    let bytes = std::fs::read(path)
        .map_err(|e| format!("读取 API 配置失败（{}）：{}", path.display(), e.kind()))?;
    let mut root: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| {
        format!(
            "读取 API 配置失败（{}）：JSON 格式无效（{}）",
            path.display(),
            e
        )
    })?;
    let not_found = || format!("未找到 API 档案（{}）", path.display());
    let is_array = match &root {
        serde_json::Value::Array(_) => true,
        serde_json::Value::Object(_) => false,
        _ => {
            return Err(format!(
                "读取 API 配置失败（{}）：根节点必须是数组或对象",
                path.display()
            ));
        }
    };
    if is_array {
        let items = root
            .as_array_mut()
            .ok_or_else(|| "根节点必须是数组".to_string())?;
        let item = items
            .iter_mut()
            .find(|item| profile_has_id(item, id))
            .ok_or_else(not_found)?;
        set_provider_key(item, provider)?;
    } else {
        if !profile_has_id(&root, id) {
            return Err(not_found());
        }
        set_provider_key(&mut root, provider)?;
    }
    let json =
        serde_json::to_string_pretty(&root).map_err(|_| "序列化 API 配置失败".to_string())?;
    crate::private_file::write_atomic(path, format!("{json}\n").as_bytes())
        .map_err(|e| format!("写入 API 配置失败（{}）：{}", path.display(), e.kind()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn child_profiles_resolve_only_enabled_text_configurations_without_ambiguity() {
        let root = TempDir::new();
        let path = root.file(r#"[
            {"id":"first","name":"Supplier A","provider":"openai","model":"a","api_key":"first-secret","base_url":"https://a.test/v1"},
            {"id":"second","name":"Supplier B","provider":"openai","model":"b","api_key":"second-secret","base_url":"https://b.test/v1"},
            {"id":"disabled","name":"Disabled","provider":"anthropic","enabled":false},
            {"id":"image","name":"Image","provider":"openai","kind":"image"}
        ]"#);
        let profiles = load_agent_api_profiles_from(&path).unwrap();
        assert_eq!(
            resolve_agent_api_profile(&profiles, "first").unwrap().name,
            "Supplier A"
        );
        assert_eq!(
            resolve_agent_api_profile(&profiles, "supplier b")
                .unwrap()
                .id,
            "second"
        );
        for invalid in ["openai", "disabled", "image", "unknown", ""] {
            assert!(
                resolve_agent_api_profile(&profiles, invalid).is_err(),
                "{invalid}"
            );
        }
        let api = profiles[1].api_for_model(Some("custom/model"));
        assert_eq!(api.model.as_deref(), Some("custom/model"));
        assert_eq!(api.api_key.as_deref(), Some("second-secret"));
        assert_eq!(api.base_url.as_deref(), Some("https://b.test/v1"));
        assert_eq!(api.format, "openai");
    }

    #[test]
    fn child_profile_uses_model_settings_and_redacts_parse_errors() {
        let root = TempDir::new();
        let path = root.file(r#"{"id":"p","name":"P","provider":"responses","model":"custom","max_tokens":8192,"temperature":0.8,
            "model_settings":{"custom":{"context_window":64000,"max_tokens":2048,"temperature":0.2}}}"#);
        let profiles = load_agent_api_profiles_from(&path).unwrap();
        let api = profiles[0].api_for_model(None);
        assert_eq!(api.format, "responses");
        assert_eq!(api.context_window, Some(64000));
        assert_eq!(api.max_tokens, Some(2048));
        assert_eq!(api.temperature, Some(0.2));
        assert_eq!(api.api_key.as_deref(), Some(""));
        let path = root.file(r#"{"id":[],"name":"P","api_key":"DO_NOT_ECHO"}"#);
        let error = load_agent_api_profiles_from(&path).err().unwrap();
        assert!(!error.contains("DO_NOT_ECHO"));
    }

    #[test]
    fn api_profile_debug_redacts_api_key() {
        let profile = ApiProfile {
            id: "p1".into(),
            name: "main".into(),
            api_key: "sk-ant-api03-SECRETVALUE123".into(),
            base_url: "https://api.example.com".into(),
            ..Default::default()
        };
        let debug = format!("{profile:?}");
        assert!(!debug.contains("SECRETVALUE123"), "{debug}");
        assert!(debug.contains("api_key: \"<redacted>\""), "{debug}");
        assert!(
            debug.contains("base_url: \"https://api.example.com\""),
            "{debug}"
        );
    }

    /// 在系统临时目录下创建唯一子目录，测试结束后删除。
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let dir = std::env::temp_dir()
                .join(format!("poem-api-profiles-test-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn file(&self, content: &str) -> PathBuf {
            let path = self.0.join("api-profiles.json");
            std::fs::write(&path, content).expect("write profile file");
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn profile(
        id: &str,
        base_url: &str,
        api_key: &str,
        model: &str,
        models: &[&str],
        kind: &str,
    ) -> ApiProfile {
        ApiProfile {
            id: id.into(),
            name: id.into(),
            api_key: api_key.into(),
            base_url: base_url.into(),
            provider: String::new(),
            model: model.into(),
            models: models.iter().map(|s| s.to_string()).collect(),
            kind: kind.into(),
        }
    }

    #[test]
    fn api_profiles_load_array_root() {
        let dir = TempDir::new();
        let path = dir.file(
            r#"[{"id":"a","name":"A","api_key":"k1","base_url":"https://x/","model":"m1","unknown":42},
                {"id":"b","name":"B","api_key":"k2","base_url":"https://y"}]"#,
        );
        let profiles = load_api_profiles_from(&path).expect("array root loads");
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles[0].id, "a");
        assert_eq!(profiles[0].model, "m1");
        assert!(profiles[0].models.is_empty());
        assert_eq!(profiles[0].kind, "");
        assert_eq!(profiles[1].provider, "");
    }

    #[test]
    fn api_profiles_load_single_object_root() {
        let dir = TempDir::new();
        let path = dir.file(
            r#"{"id":"solo","name":"Solo","api_key":"k","base_url":"https://s","models":["a","b"],"kind":"text"}"#,
        );
        let profiles = load_api_profiles_from(&path).expect("object root loads");
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].id, "solo");
        assert_eq!(profiles[0].models, vec!["a", "b"]);
        assert_eq!(profiles[0].kind, "text");
    }

    #[test]
    fn api_profiles_missing_file_is_empty() {
        let dir = TempDir::new();
        let path = dir.0.join("does-not-exist.json");
        assert!(
            load_api_profiles_from(&path)
                .expect("missing file is ok")
                .is_empty()
        );
    }

    #[test]
    fn api_profiles_blank_file_is_empty() {
        let dir = TempDir::new();
        let path = dir.file("  \n\t \r\n");
        assert!(
            load_api_profiles_from(&path)
                .expect("blank file is ok")
                .is_empty()
        );
    }

    #[test]
    fn api_profiles_invalid_json_error_hides_key() {
        let dir = TempDir::new();
        let secret = "sk-SECRET-TOKEN-12345";
        let path = dir.file(&format!(r#"[{{"id":"a","api_key":"{secret}",,}}]"#));
        let err = load_api_profiles_from(&path).expect_err("invalid json must fail");
        assert!(!err.contains(secret), "error leaked api key: {err}");
        assert!(!err.contains("SECRET"), "error leaked key fragment: {err}");
    }

    #[test]
    fn api_profiles_bad_item_error_hides_key() {
        let dir = TempDir::new();
        let secret = "sk-SECRET-TYPED-999";
        // api_key 为数字、base_url 含密钥样式字符串：类型错误不得回显这些值。
        let path = dir.file(&format!(
            r#"[{{"id":"a","name":"n","api_key":12345678,"base_url":"{secret}"}}]"#
        ));
        let err = load_api_profiles_from(&path).expect_err("type mismatch must fail");
        assert!(!err.contains("12345678"), "error leaked value: {err}");
        assert!(!err.contains(secret), "error leaked url/key: {err}");
    }

    #[test]
    fn api_profiles_wrong_root_is_error() {
        let dir = TempDir::new();
        let path = dir.file("\"just a string\"");
        assert!(load_api_profiles_from(&path).is_err());
    }

    #[test]
    fn profile_models_dedupes_and_keeps_order() {
        let p = profile(
            "p",
            "u",
            "k",
            " m1 ",
            &["m2", "", "m1", "m3", "m2", "  "],
            "",
        );
        assert_eq!(profile_models(&p), vec!["m1", "m2", "m3"]);
    }

    #[test]
    fn profile_models_empty_model_uses_models_only() {
        let p = profile("p", "u", "k", "", &["x", "y"], "");
        assert_eq!(profile_models(&p), vec!["x", "y"]);
        let empty = profile("p", "u", "k", "", &[], "");
        assert!(profile_models(&empty).is_empty());
    }

    #[test]
    fn find_active_matches_base_url_ignoring_trailing_slash() {
        let profiles = vec![profile(
            "a",
            "https://api.example.com/",
            "k1",
            "m1",
            &[],
            "text",
        )];
        let found =
            find_active_profile(&profiles, Some("https://api.example.com"), Some("k1"), None);
        assert_eq!(found.map(|p| p.id.as_str()), Some("a"));
        let found = find_active_profile(
            &profiles,
            Some("https://api.example.com/"),
            Some("k1"),
            None,
        );
        assert_eq!(found.map(|p| p.id.as_str()), Some("a"));
    }

    #[test]
    fn find_active_requires_exact_key_and_url() {
        let profiles = vec![profile("a", "https://x", "k1", "m1", &[], "")];
        assert!(find_active_profile(&profiles, Some("https://x"), Some("k2"), None).is_none());
        assert!(find_active_profile(&profiles, Some("https://other"), Some("k1"), None).is_none());
        assert!(find_active_profile(&profiles, None, Some("k1"), None).is_none());
        assert!(find_active_profile(&profiles, Some("https://x"), None, None).is_none());
    }

    #[test]
    fn find_active_prefers_profile_containing_model() {
        let profiles = vec![
            profile("first", "https://x", "k", "m-a", &[], ""),
            profile("second", "https://x/", "k", "m-b", &["m-target"], ""),
        ];
        let found = find_active_profile(&profiles, Some("https://x"), Some("k"), Some("m-target"));
        assert_eq!(found.map(|p| p.id.as_str()), Some("second"));
        // 没有模型命中时回退到第一个匹配。
        let found = find_active_profile(&profiles, Some("https://x"), Some("k"), Some("unknown"));
        assert_eq!(found.map(|p| p.id.as_str()), Some("first"));
    }

    #[test]
    fn find_active_skips_image_profiles() {
        let profiles = vec![
            profile("img", "https://x", "k", "m", &[], "image"),
            profile("txt", "https://x", "k", "m", &[], "both"),
        ];
        let found = find_active_profile(&profiles, Some("https://x"), Some("k"), Some("m"));
        assert_eq!(found.map(|p| p.id.as_str()), Some("txt"));
        let only_image = vec![profile("img", "https://x", "k", "m", &[], "image")];
        assert!(
            find_active_profile(&only_image, Some("https://x"), Some("k"), Some("m")).is_none()
        );
    }

    fn with_provider(mut p: ApiProfile, provider: &str) -> ApiProfile {
        p.provider = provider.into();
        p
    }

    #[test]
    fn provider_group_covers_four_categories() {
        let zhipu = with_provider(
            profile(
                "z",
                "https://open.bigmodel.cn/api/paas/v4",
                "k",
                "glm-4",
                &[],
                "",
            ),
            "openai",
        );
        let openai = profile("o", "https://api.openai.com/v1", "k", "gpt-4o", &[], "");
        let anthropic = profile(
            "a",
            "https://api.anthropic.com/v1",
            "k",
            "claude-3",
            &[],
            "",
        );
        let deepseek = profile(
            "d",
            "https://api.deepseek.com",
            "k",
            "deepseek-chat",
            &[],
            "",
        );
        let custom = profile(
            "c",
            "https://relay.example.com/v1",
            "k",
            "my-model",
            &[],
            "",
        );
        assert_eq!(provider_group_of(&zhipu), "智谱");
        assert_eq!(provider_group_of(&openai), "OpenAI");
        assert_eq!(provider_group_of(&anthropic), "Anthropic");
        assert_eq!(provider_group_of(&deepseek), "DeepSeek");
        assert_eq!(provider_group_of(&custom), "自定义供应商");
    }

    #[test]
    fn provider_group_matches_provider_field_and_priority() {
        // provider 字段命中关键字；智谱优先于 OpenAI/Anthropic 等后续分组。
        let p = with_provider(profile("p", "https://x", "k", "", &[], ""), "DeepSeek");
        assert_eq!(provider_group_of(&p), "DeepSeek");
        let p = profile("p", "https://api.openai.com", "k", "glm-4-claude", &[], "");
        assert_eq!(provider_group_of(&p), "智谱");
        // 关键字 "openai" 拆成 provider="open" 与 base_url="ai.com" 时不应命中。
        let split = with_provider(profile("p", "ai.com", "k", "", &[], ""), "open");
        assert_eq!(provider_group_of(&split), "自定义供应商");
    }

    #[test]
    fn group_profiles_orders_skips_empty_and_excludes_image() {
        let profiles = vec![
            profile("custom", "https://relay", "k", "m", &[], "text"),
            profile("ds", "https://api.deepseek.com", "k", "m", &[], "text"),
            profile(
                "img-openai",
                "https://api.openai.com",
                "k",
                "dall-e",
                &[],
                "image",
            ),
            profile("oa", "https://api.openai.com", "k", "m", &[], "text"),
            profile("zp", "https://open.bigmodel.cn", "k", "m", &[], "text"),
        ];
        let groups = group_profiles(&profiles);
        let names: Vec<&str> = groups.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, vec!["智谱", "OpenAI", "DeepSeek", "自定义供应商"]);
        assert_eq!(groups[0].1, vec![4]);
        assert_eq!(groups[1].1, vec![3]);
        assert_eq!(groups[2].1, vec![1]);
        assert_eq!(groups[3].1, vec![0]);
        // image 档案不出现在任何分组中（下标 2）。
        assert!(groups.iter().all(|(_, idx)| !idx.contains(&2)));
    }

    #[test]
    fn api_formats_match_gui_order() {
        let values: Vec<&str> = API_FORMATS.iter().map(|(v, _)| *v).collect();
        assert_eq!(values, vec!["openai", "responses", "anthropic", "auto"]);
        assert_eq!(API_FORMATS[3].1, "自动探测 (auto)");
    }

    fn temp_profile_file(dir: &TempDir, content: &str) -> PathBuf {
        dir.file(content)
    }

    #[test]
    fn set_provider_preserves_unknown_fields_in_array_root() {
        let dir = TempDir::new();
        let original = r#"[
  {"id":"a","name":"A","api_key":"sk-keep-1","base_url":"https://x","model":"m1",
   "max_tokens":8192,"temperature":0.7,"model_settings":{"reasoning":{"effort":"high"},"stop":["\n"]},"extra":null,"nested":[1,2.5,"s",true]},
  {"id":"b","name":"B","api_key":"sk-keep-2","base_url":"https://y","provider":"openai","unknown_b":{"x":1}}
]"#;
        let path = temp_profile_file(&dir, original);
        set_profile_provider_at(&path, "a", "anthropic").expect("update array item");
        let before: serde_json::Value = serde_json::from_str(original).unwrap();
        let after: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let before = before.as_array().unwrap();
        let after = after.as_array().unwrap();
        assert_eq!(after.len(), before.len());
        assert_eq!(after[0]["provider"], "anthropic");
        assert_eq!(after[1], before[1], "other profile must be untouched");
        let mut expected = before[0].clone();
        expected["provider"] = "anthropic".into();
        assert_eq!(after[0], expected, "every other field must be preserved");
        assert_eq!(after[0]["model_settings"]["reasoning"]["effort"], "high");
        assert_eq!(after[0]["max_tokens"], 8192);
    }

    #[test]
    fn set_provider_preserves_unknown_fields_in_object_root() {
        let dir = TempDir::new();
        let original = r#"{"id":"solo","name":"Solo","api_key":"sk-solo","base_url":"https://s","model_settings":{"a":[1,{"b":null}]},"temperature":0.1,"max_tokens":4096}"#;
        let path = temp_profile_file(&dir, original);
        set_profile_provider_at(&path, "solo", "responses").expect("update object root");
        let before: serde_json::Value = serde_json::from_str(original).unwrap();
        let after: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        // 单对象形态保持不变：仍是对象而非数组。
        assert!(after.is_object());
        let mut expected = before;
        expected["provider"] = "responses".into();
        assert_eq!(after, expected);
    }

    #[test]
    fn set_provider_rejects_invalid_provider_and_unknown_id_without_writing() {
        let dir = TempDir::new();
        let original =
            r#"[{"id":"a","name":"A","api_key":"sk-secret-xyz","base_url":"https://x"}]"#;
        let path = temp_profile_file(&dir, original);

        let err = set_profile_provider_at(&path, "a", "gemini").expect_err("invalid provider");
        assert!(!err.contains("sk-secret"), "error leaked key: {err}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);

        let err = set_profile_provider_at(&path, "missing", "openai").expect_err("unknown id");
        assert!(!err.contains("sk-secret"), "error leaked key: {err}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);

        let err = set_profile_provider_at(&dir.0.join("nope.json"), "a", "openai");
        assert!(err.is_err());
    }
}
