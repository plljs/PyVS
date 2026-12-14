//! 模型供应商同步(电脑 → 手机)的电脑端:读 `api-profiles.json` → 映射 → 加密推送,
//! 以及手机选择的供应商/模型在本轮查询里的应用。协议见 `MODEL_SYNC_PROTOCOL.md`。
//!
//! 安全:payload 含 API Key。这里的日志只写供应商数量与结果,绝不输出 Key 或 payload。

use crate::commands::config::{self, ApiProfile};
use poem_android::HappyError;
use poem_android::credentials::Credentials;
use poem_android::http::Http;
use poem_android::model_sync::{self, SyncPayload, SyncProfile};
use poem_android::session::ModelChoice;
use serde::Serialize;
use serde_json::{Map, Value};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const DEBOUNCE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    /// `idle | ok | error | needs_relogin | not_logged_in`
    pub state: String,
    /// 上次成功同步的时间(毫秒时间戳)。
    pub last_sync_at: Option<u64>,
    /// 上次成功同步的供应商数。
    pub profile_count: usize,
    /// 失败原因(不含密钥)。
    pub message: Option<String>,
}

static STATUS: Mutex<Option<SyncStatus>> = Mutex::new(None);
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn set_status(f: impl FnOnce(&mut SyncStatus)) -> SyncStatus {
    let mut g = STATUS.lock().unwrap_or_else(|e| e.into_inner());
    let st = g.get_or_insert_with(|| SyncStatus {
        state: "idle".into(),
        ..Default::default()
    });
    f(st);
    st.clone()
}

pub fn status() -> SyncStatus {
    set_status(|_| {})
}

/// 去抖 2 秒后推送一次;连续调用只会推最后一次。失败只记日志。
pub fn schedule_push() {
    let gen_id = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(DEBOUNCE).await;
        if GENERATION.load(Ordering::SeqCst) != gen_id {
            return;
        }
        let _ = push_now().await;
    });
}

/// 立即推送;返回最新状态。
pub async fn push_now() -> SyncStatus {
    let Some(creds) = Credentials::default_path().and_then(|p| Credentials::load(&p).ok()) else {
        return set_status(|s| {
            s.state = "not_logged_in".into();
            s.message = None;
        });
    };
    let Some(key) = creds.sync_key_bytes() else {
        eprintln!("[model-sync] 凭据没有 sync_key,需要重新登录以启用同步");
        poem_android::session::relay_log("模型同步: 凭据没有 sync_key,需要退出账号后重新登录");
        return set_status(|s| {
            s.state = "needs_relogin".into();
            s.message = Some("需要重新登录以启用同步".into());
        });
    };
    let profiles = match config::list_api_profiles() {
        Ok(p) => p,
        Err(_) => {
            // 错误文本含文件路径,不含 Key;但保险起见只给固定文案。
            eprintln!("[model-sync] 读取 API 配置失败");
            return set_status(|s| {
                s.state = "error".into();
                s.message = Some("读取 API 配置失败".into());
            });
        }
    };
    let active = active_profile_id(&profiles);
    let payload = build_payload(&host_name(), active, &profiles);
    let count = payload.profiles.len();
    let http = Http::new(&creds.server_url, Some(&creds.token)).with_renewal(std::sync::Arc::new(
        |old, new| {
            if let Some(path) = Credentials::default_path() {
                Credentials::renew_token_on_disk(&path, old, new);
            }
        },
    ));
    match model_sync::push(&http, &key, &payload).await {
        Ok(_) => {
            eprintln!("[model-sync] 已同步 {count} 个供应商");
            poem_android::session::relay_log(&format!("模型同步: 已推送 {count} 个供应商"));
            set_status(|s| {
                s.state = "ok".into();
                s.last_sync_at = Some(payload.updated_at);
                s.profile_count = count;
                s.message = None;
            })
        }
        Err(e) => {
            let expired = matches!(e, HappyError::TokenRejected);
            eprintln!(
                "[model-sync] 同步失败(供应商 {count} 个): {}",
                if expired {
                    "登录已失效".to_string()
                } else {
                    e.to_string()
                }
            );
            poem_android::session::relay_log(&format!(
                "模型同步失败: {}",
                if expired {
                    "登录已失效".to_string()
                } else {
                    e.to_string()
                }
            ));
            set_status(|s| {
                s.state = "error".into();
                s.message = Some(if expired {
                    "登录已失效,请重新登录".into()
                } else {
                    e.to_string()
                });
            })
        }
    }
}

fn host_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "unknown".into())
}

/// 电脑当前激活的配置:激活操作只是把档案字段写进 settings,没有单独记录 id,
/// 所以按 api_key + base_url + model 在档案里反查(与 `api_config_for_kind` 同一判据)。
pub(crate) fn active_profile_id(profiles: &[ApiProfile]) -> Option<String> {
    let cfg = config::try_load_config_internal().ok()?;
    pick_active(profiles, &cfg.api_key, &cfg.base_url, &cfg.model)
}

/// 手机消息要在某个电脑会话里执行:用 GUI 发送时同样的取法——该会话所在工作区的有效配置——来反查激活的供应商。
/// 全局配置和工作区配置的 Key/地址可能不一样(工作区里单独设置过),只看全局会反查不到,导致 Key 为空。
/// 依次尝试:会话有效配置 -> 全局配置 -> 只有一个供应商时就用它。返回 (供应商 id, 该供应商当前模型)。
pub(crate) fn active_for_session(
    profiles: &[ApiProfile],
    effective: Option<&config::AppConfig>,
) -> (Option<String>, Option<String>) {
    let global = config::try_load_config_internal().ok();
    for cfg in effective.into_iter().chain(global.as_ref()) {
        if let Some(id) = pick_active(profiles, &cfg.api_key, &cfg.base_url, &cfg.model) {
            let model = profiles
                .iter()
                .find(|p| p.id == id)
                .map(|_| cfg.model.clone())
                .filter(|m| !m.trim().is_empty());
            return (Some(id), model);
        }
    }
    // 配置里没有 Key(激活的是别处设置的),但档案只有一个:没有歧义,就用它自己的默认模型
    if let [only] = profiles {
        return (
            Some(only.id.clone()),
            Some(only.model.clone()).filter(|m| !m.trim().is_empty()),
        );
    }
    (None, None)
}

fn pick_active(
    profiles: &[ApiProfile],
    api_key: &str,
    base_url: &str,
    model: &str,
) -> Option<String> {
    let same = |p: &&ApiProfile| p.api_key == api_key && p.base_url == base_url;
    profiles
        .iter()
        .find(|p| same(p) && p.model == model)
        .or_else(|| profiles.iter().find(same))
        .map(|p| p.id.clone())
}

pub fn build_payload(device: &str, active: Option<String>, profiles: &[ApiProfile]) -> SyncPayload {
    SyncPayload::new(device, active, profiles.iter().map(map_profile).collect())
}

/// 接口类型归一:按 provider 名 / base_url,拿不准就 `openai-compat`。
pub fn normalize_kind(provider: &str, base_url: &str) -> &'static str {
    let p = provider.trim().to_ascii_lowercase();
    let u = base_url.to_ascii_lowercase();
    if p.contains("responses") || u.ends_with("/responses") {
        "openai-responses"
    } else if p.contains("anthropic") || p.contains("claude") || u.contains("api.anthropic.com") {
        "anthropic"
    } else if p.contains("gemini")
        || p.contains("google")
        || u.contains("generativelanguage.googleapis.com")
    {
        "gemini"
    } else {
        "openai-compat"
    }
}

/// 电脑 `ApiProfile` → 协议 profile。核心字段进顶层,其余全部原样进 `extra`
/// (`kind` 是用途,改名为 `purpose`;`provider` 原值保留在 `extra.provider`)。
pub fn map_profile(p: &ApiProfile) -> SyncProfile {
    let mut extra: Map<String, Value> = match serde_json::to_value(p) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    };
    for k in ["id", "name", "api_key", "base_url", "model", "models"] {
        extra.remove(k);
    }
    if let Some(purpose) = extra.remove("kind") {
        extra.insert("purpose".into(), purpose);
    }
    let mut model_ids = p.models.clone();
    if !p.model.trim().is_empty() && !model_ids.contains(&p.model) {
        model_ids.push(p.model.clone());
    }
    let reasoning_efforts_by_model: serde_json::Map<String, Value> = model_ids
        .iter()
        .map(|model| {
            let levels = poem_api::custom_reasoning::supported_levels(model)
                .iter()
                .map(|level| Value::String((*level).to_owned()))
                .collect();
            (model.clone(), Value::Array(levels))
        })
        .collect();
    extra.insert(
        "reasoning_efforts_by_model".into(),
        Value::Object(reasoning_efforts_by_model),
    );
    SyncProfile {
        id: p.id.clone(),
        name: p.name.clone(),
        kind: normalize_kind(&p.provider, &p.base_url).to_string(),
        base_url: p.base_url.clone(),
        api_key: p.api_key.clone(),
        model: p.model.clone(),
        models: p.models.clone(),
        extra: Some(extra),
    }
}

/// 项目(工作区)设置里的采样、超时、重试、价格覆盖,套在手机选的 profile 之上。
/// `user` 是只含用户级的基线,`project` 是合并了工作区文件的配置;两者不同的字段才算项目覆盖。
/// 凭据、地址、model 不走这里,手机选的模型始终压过项目的 `model`。
fn apply_workspace_sampling_layer(
    cfg: &mut config::AppConfig,
    user: &config::AppConfig,
    project: &config::AppConfig,
) {
    if project.max_tokens != user.max_tokens {
        cfg.max_tokens = project.max_tokens;
    }
    if project.temperature != user.temperature {
        cfg.temperature = project.temperature;
    }
    if project.top_p != user.top_p {
        cfg.top_p = project.top_p;
    }
    if project.timeout_ms != user.timeout_ms {
        cfg.timeout_ms = project.timeout_ms;
    }
    if project.retry_count != user.retry_count {
        cfg.retry_count = project.retry_count;
    }
    if project.retry_interval_ms != user.retry_interval_ms {
        cfg.retry_interval_ms = project.retry_interval_ms;
    }
    if project.input_price_per_million != user.input_price_per_million {
        cfg.input_price_per_million = project.input_price_per_million;
    }
    if project.output_price_per_million != user.output_price_per_million {
        cfg.output_price_per_million = project.output_price_per_million;
    }
}

/// 手机选的供应商/模型 → 本轮查询的 `ConfigOverrides`。只读 `api-profiles.json` 与当前配置,
/// 不写任何全局配置。`workspace` 为会话所在项目目录:有值时读取项目覆盖(仅 Layered 字段生效)。
/// profileId 不存在返回给手机看的文案(调用方回退默认)。
/// 手机带来的 Key 不合规则时返回给手机看的文案;合规或没带 Key 返回 None。文案不含 Key。
/// 调用方遇到 Some 必须拒绝本轮,不能回退默认模型继续执行。
pub fn invalid_phone_key_message(choice: &ModelChoice) -> Option<String> {
    let k = choice.api_key.as_ref()?;
    if poem_android::is_valid_api_key(k) {
        return None;
    }
    Some(
        "电脑端:Key 不符合规则(需非空、不超过 512 位,只能是英文数字等 ASCII 可见字符,不能含中文或空格)。\
         本轮已拒绝。若确认填写没有错误,请联系开发者。"
            .to_string(),
    )
}

pub fn overrides_for(
    choice: &ModelChoice,
    workspace: Option<&std::path::Path>,
) -> Result<poem_config::ConfigOverrides, String> {
    // 双保险:即使调用方漏了 invalid_phone_key_message,这里也不会用不合规的 Key。
    if let Some(msg) = invalid_phone_key_message(choice) {
        return Err(msg);
    }
    let mut profile = match config::api_profile_by_id(&choice.profile_id) {
        Ok(p) => p,
        // 手机上自己加的供应商:电脑没有,但消息带了完整地址和 Key,就按它临时构造
        Err(_) => match (&choice.base_url, &choice.api_key) {
            (Some(url), Some(key)) => serde_json::from_value::<ApiProfile>(serde_json::json!({
                "id": choice.profile_id, "name": choice.profile_id, "api_key": key,
                "base_url": url, "provider": choice.kind.clone().unwrap_or_default(),
                "model": choice.model, "models": [choice.model], "kind": "both"
            }))
            .map_err(|_| "电脑上找不到这个供应商,已改用电脑当前的默认模型".to_string())?,
            _ => return Err("电脑上找不到这个供应商,已改用电脑当前的默认模型".to_string()),
        },
    };
    // 手机改过的地址/Key 只对本轮生效,不写回电脑配置
    if let Some(u) = &choice.base_url {
        profile.base_url = u.clone();
    }
    if let Some(k) = &choice.api_key {
        profile.api_key = k.clone();
    }
    let user = config::try_load_config_internal()
        .map_err(|_| "读取电脑配置失败,已改用默认模型".to_string())?;
    let mut cfg = user.clone();
    config::apply_api_profile_for_request(&mut cfg, &profile);
    let model = choice.model.trim();
    if !model.is_empty() {
        cfg.model = model.to_string();
        config::apply_api_model_settings(&mut cfg, &profile, model);
    }
    if let Some(effort) = choice.reasoning_effort.as_deref() {
        // Treat the phone value as an untrusted per-request override; accept only levels
        // recognized by Poem's provider/model capability resolver.
        let supported = poem_api::custom_reasoning::supported_levels(&cfg.model);
        if supported.iter().any(|level| *level == effort) {
            cfg.custom_reasoning_effort = Some(effort.to_string());
        }
    }
    // 项目覆盖的采样类字段在 profile 之后套用,否则会被 profile 的默认值盖掉。
    if let Some(path) = workspace {
        let project = config::config_for_workspace(path)
            .map_err(|_| "读取会话项目配置失败,已改用默认模型".to_string())?;
        apply_workspace_sampling_layer(&mut cfg, &user, &project);
    }
    let window = config::context_window_for_request(&cfg, Some(&profile.id)).unwrap_or(None);
    crate::commands::core::query_config_overrides(&cfg, window)
        .map_err(|_| "应用所选供应商失败,已改用默认模型".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn choice_with_key(key: Option<&str>) -> ModelChoice {
        let mut c = ModelChoice::new("p", "m");
        c.api_key = key.map(str::to_string);
        c
    }

    #[test]
    fn bad_phone_key_gets_a_message_for_the_phone_and_never_echoes_the_key() {
        for bad in ["中文密钥", "sk with space", &"a".repeat(513), "   "] {
            let msg = invalid_phone_key_message(&choice_with_key(Some(bad)))
                .unwrap_or_else(|| panic!("{bad:?} should be rejected"));
            assert!(
                msg.contains("电脑端") && msg.contains("联系开发者"),
                "{msg}"
            );
            assert!(
                bad.trim().is_empty() || !msg.contains(bad),
                "message must not echo the key"
            );
            assert!(overrides_for(&choice_with_key(Some(bad)), None).is_err());
        }
    }

    #[test]
    fn good_or_absent_phone_key_is_not_rejected() {
        assert!(invalid_phone_key_message(&choice_with_key(Some("sk-abc123"))).is_none());
        assert!(invalid_phone_key_message(&choice_with_key(None)).is_none());
    }

    fn profile() -> ApiProfile {
        serde_json::from_value(json!({
            "id": "p1", "name": "测试", "api_key": "sk-test-0000", "base_url": "https://api.example.com/v1",
            "provider": "openai", "model": "m1", "models": ["m1", "m2"], "kind": "both",
            "max_tokens": 2048, "temperature": 0.3, "proxy_url": "http://127.0.0.1:7890",
            "input_price_per_million": 1.5, "timeout_ms": 1000,
            "model_settings": {"m1": {"max_tokens": 100, "image_input": true}}
        }))
        .unwrap()
    }

    #[test]
    fn maps_core_fields_and_keeps_everything_else_in_extra() {
        let s = map_profile(&profile());
        assert_eq!(
            (s.id.as_str(), s.name.as_str(), s.kind.as_str()),
            ("p1", "测试", "openai-compat")
        );
        assert_eq!(s.api_key, "sk-test-0000");
        assert_eq!(s.models, ["m1", "m2"]);
        let e = s.extra.unwrap();
        assert_eq!(e["purpose"], "both");
        assert!(!e.contains_key("kind") && !e.contains_key("api_key") && !e.contains_key("id"));
        assert_eq!(e["provider"], "openai");
        assert_eq!(e["max_tokens"], 2048);
        assert_eq!(e["temperature"], 0.3);
        assert_eq!(e["proxy_url"], "http://127.0.0.1:7890");
        assert_eq!(e["input_price_per_million"], 1.5);
        assert_eq!(e["timeout_ms"], 1000);
        assert_eq!(e["model_settings"]["m1"]["max_tokens"], 100);
        assert_eq!(e["model_settings"]["m1"]["image_input"], true);
    }

    #[test]
    fn normalizes_kind() {
        assert_eq!(normalize_kind("anthropic", "https://x"), "anthropic");
        assert_eq!(
            normalize_kind("custom", "https://api.anthropic.com/v1"),
            "anthropic"
        );
        assert_eq!(normalize_kind("Gemini", "https://x"), "gemini");
        assert_eq!(
            normalize_kind("x", "https://generativelanguage.googleapis.com/v1beta"),
            "gemini"
        );
        assert_eq!(
            normalize_kind("openai-responses", "https://x"),
            "openai-responses"
        );
        assert_eq!(
            normalize_kind("deepseek", "https://api.deepseek.com"),
            "openai-compat"
        );
        assert_eq!(normalize_kind("", ""), "openai-compat");
    }

    #[test]
    fn picks_active_by_key_url_and_model() {
        let a = profile();
        let mut b = profile();
        b.id = "p2".into();
        b.model = "m2".into();
        let list = [a, b];
        let id = |m: &str| pick_active(&list, "sk-test-0000", "https://api.example.com/v1", m);
        assert_eq!(id("m2").as_deref(), Some("p2"));
        assert_eq!(id("m1").as_deref(), Some("p1"));
        assert_eq!(id("other").as_deref(), Some("p1"));
        assert_eq!(
            pick_active(&list, "sk-other", "https://api.example.com/v1", "m1"),
            None
        );
    }

    #[test]
    fn phone_model_wins_while_project_sampling_override_applies() {
        // 复用配置测试的隔离目录与 CONFIG_ENV_LOCK,避免改写真实的 POEM_CONFIG_DIR。
        crate::commands::config::tests::with_isolated_config_home(|_config_home, workspace| {
            // 项目设置只覆盖采样类字段 max_tokens,并带一个会被手机选择压过的 model。
            let poem_dir = workspace.join(".poem");
            std::fs::create_dir_all(&poem_dir).unwrap();
            std::fs::write(
                poem_dir.join("settings.local.json"),
                r#"{"api":{"max_tokens":16000,"model":"project-model"}}"#,
            )
            .unwrap();
            // 手机带来完整地址和 Key 且 profileId 不存在,走临时构造路径,不写任何档案文件。
            let choice = ModelChoice {
                profile_id: "phone-only-profile-for-test".into(),
                model: "phone-model".into(),
                base_url: Some("https://phone.example.invalid/v1".into()),
                api_key: Some("sk-phone-test".into()),
                kind: None,
                reasoning_effort: None,
            };
            let overrides = overrides_for(&choice, Some(workspace)).unwrap();
            assert_eq!(overrides.model.as_deref(), Some("phone-model"));
            let max_tokens = overrides
                .flag_settings
                .as_ref()
                .and_then(|project| project.api.max_tokens);
            assert_eq!(max_tokens, Some(16000));
        });
    }

    #[test]
    fn payload_roundtrips_through_encryption() {
        let payload = build_payload("PC", Some("p1".into()), &[profile()]);
        let key = [5u8; 32];
        let enc = model_sync::encrypt_payload(&key, &payload).unwrap();
        assert_eq!(model_sync::decrypt_payload(&key, &enc).unwrap(), payload);
    }
}
