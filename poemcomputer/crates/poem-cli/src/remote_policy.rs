use crate::{CliContext, CliError};
use poem_config::{
    ProjectConfig, ResolvedConfig, ResolvedSettingSourceKind, ResolvedSettingsSource,
    validate_runtime_config,
};
use poem_i18n::{t, t_with_params};
use reqwest::StatusCode;
use reqwest::blocking::{Client, Response};
use reqwest::header::{ETAG, IF_NONE_MATCH};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use url::Url;

const DEFAULT_TIMEOUT_SECS: u64 = 10;
const DEFAULT_MAX_STALE_SECS: u64 = 86_400;
const MAX_POLICY_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone)]
struct RemotePolicyConfig {
    url: Url,
    token: Option<String>,
    required: bool,
    timeout: Duration,
    max_stale: Duration,
    cache_path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RemotePolicyCache {
    url: String,
    etag: Option<String>,
    fetched_at_epoch_secs: u64,
    settings: Value,
}

pub(crate) fn effective_context_for_query(context: &CliContext) -> Result<CliContext, CliError> {
    if context.config.contains_key("__remote_policy_applied") {
        return Ok(context.clone());
    }
    let Some(config) = RemotePolicyConfig::from_context(context)? else {
        return Ok(context.clone());
    };
    let overlay = load_remote_policy_overlay(&config)?;
    let project = context.runtime_config.project.merge(&overlay);
    validate_runtime_config(&project).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.remotePolicy.invalidPolicy",
            &[("error", &error.to_string())],
        ),
    })?;
    let mut sources = context.runtime_config.settings_sources.clone();
    sources.push(ResolvedSettingsSource::new(
        ResolvedSettingSourceKind::PolicySettings,
        overlay,
        Some(config.cache_path.clone()),
    ));
    let mut effective = context.clone();
    effective
        .config
        .insert("__remote_policy_applied".to_string(), "true".to_string());
    effective.runtime_config = ResolvedConfig::new_with_sources_and_filter(
        project,
        context.runtime_config.loaded_files.clone(),
        sources,
        context.runtime_config.setting_source_filter.clone(),
    );
    Ok(effective)
}

impl RemotePolicyConfig {
    fn from_context(context: &CliContext) -> Result<Option<Self>, CliError> {
        let Some(raw_url) = context_value(context, "POEM_CODE_REMOTE_MANAGED_SETTINGS_URL") else {
            return Ok(None);
        };
        let url = Url::parse(&raw_url).map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.remotePolicy.invalidUrl",
                &[("error", &error.to_string())],
            ),
        })?;
        if url.scheme() != "https" && !is_loopback_url(&url) {
            return Err(CliError::Config {
                reason: t("cli.remotePolicy.requireHttps"),
            });
        }
        let required = context_value(context, "POEM_CODE_REMOTE_MANAGED_SETTINGS_REQUIRED")
            .map(|value| parse_bool(&value))
            .transpose()?
            .unwrap_or(true);
        let timeout_secs = context_value(context, "POEM_CODE_REMOTE_MANAGED_SETTINGS_TIMEOUT_SECS")
            .map(|value| parse_u64("remote policy timeout", &value))
            .transpose()?
            .unwrap_or(DEFAULT_TIMEOUT_SECS);
        let max_stale_secs =
            context_value(context, "POEM_CODE_REMOTE_MANAGED_SETTINGS_MAX_STALE_SECS")
                .map(|value| parse_u64("remote policy max stale", &value))
                .transpose()?
                .unwrap_or(DEFAULT_MAX_STALE_SECS);
        let cache_path = context_value(context, "POEM_CODE_REMOTE_MANAGED_SETTINGS_CACHE")
            .map(PathBuf::from)
            .unwrap_or_else(default_cache_path);
        Ok(Some(Self {
            url,
            token: context_value(context, "POEM_CODE_REMOTE_MANAGED_SETTINGS_TOKEN"),
            required,
            timeout: Duration::from_secs(timeout_secs.max(1)),
            max_stale: Duration::from_secs(max_stale_secs),
            cache_path,
        }))
    }
}

fn load_remote_policy_overlay(config: &RemotePolicyConfig) -> Result<ProjectConfig, CliError> {
    let cached = read_cache(&config.cache_path).filter(|cache| cache.url == config.url.as_str());
    match fetch_policy(config, cached.as_ref()) {
        Ok(FetchOutcome::NotModified) => cache_overlay(config, cached.as_ref(), true),
        Ok(FetchOutcome::Updated { settings, etag }) => {
            let overlay = parse_overlay(&settings)?;
            let cache = RemotePolicyCache {
                url: config.url.to_string(),
                etag,
                fetched_at_epoch_secs: now_epoch_secs(),
                settings,
            };
            let json = serde_json::to_string_pretty(&cache).map_err(|error| CliError::Config {
                reason: t_with_params(
                    "cli.remotePolicy.serializeCacheFailed",
                    &[("error", &error.to_string())],
                ),
            })?;
            poem_session::atomic_write_text(&config.cache_path, &json).map_err(|error| {
                CliError::Config {
                    reason: t_with_params(
                        "cli.remotePolicy.persistCacheFailed",
                        &[("error", &error.to_string())],
                    ),
                }
            })?;
            Ok(overlay)
        }
        Err(error) => match cache_overlay(config, cached.as_ref(), false) {
            Ok(overlay) => Ok(overlay),
            Err(cache_error) if config.required => Err(CliError::Config {
                reason: t_with_params(
                    "cli.remotePolicy.requiredUnavailable",
                    &[
                        ("error", &error.to_string()),
                        ("cacheError", &cache_error.to_string()),
                    ],
                ),
            }),
            Err(_) => {
                tracing::warn!(error = %error, "{}", t("cli.log.remotePolicyUnavailable"));
                Ok(ProjectConfig::default())
            }
        },
    }
}

enum FetchOutcome {
    NotModified,
    Updated {
        settings: Value,
        etag: Option<String>,
    },
}

fn fetch_policy(
    config: &RemotePolicyConfig,
    cached: Option<&RemotePolicyCache>,
) -> Result<FetchOutcome, String> {
    let client = Client::builder()
        .timeout(config.timeout)
        .redirect(reqwest::redirect::Policy::limited(3))
        .build()
        .map_err(|error| {
            t_with_params(
                "cli.remotePolicy.buildClientFailed",
                &[("error", &error.to_string())],
            )
        })?;
    let mut request = client.get(config.url.clone());
    if let Some(token) = &config.token {
        request = request.bearer_auth(token);
    }
    if let Some(etag) = cached.and_then(|cache| cache.etag.as_deref()) {
        request = request.header(IF_NONE_MATCH, etag);
    }
    let response = request.send().map_err(|error| {
        t_with_params(
            "cli.remotePolicy.requestFailed",
            &[("error", &error.to_string())],
        )
    })?;
    parse_response(response)
}

fn parse_response(response: Response) -> Result<FetchOutcome, String> {
    if response.status() == StatusCode::NOT_MODIFIED {
        return Ok(FetchOutcome::NotModified);
    }
    if !response.status().is_success() {
        return Err(t_with_params(
            "cli.remotePolicy.serverStatus",
            &[("status", &response.status().to_string())],
        ));
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_POLICY_BYTES as u64)
    {
        return Err(t_with_params(
            "cli.remotePolicy.responseTooLarge",
            &[("limit", &MAX_POLICY_BYTES.to_string())],
        ));
    }
    let etag = response
        .headers()
        .get(ETAG)
        .and_then(|value| value.to_str().ok())
        .map(ToString::to_string);
    let bytes = response.bytes().map_err(|error| {
        t_with_params(
            "cli.remotePolicy.readResponseFailed",
            &[("error", &error.to_string())],
        )
    })?;
    if bytes.len() > MAX_POLICY_BYTES {
        return Err(t_with_params(
            "cli.remotePolicy.responseTooLarge",
            &[("limit", &MAX_POLICY_BYTES.to_string())],
        ));
    }
    let document: Value = serde_json::from_slice(&bytes).map_err(|error| {
        t_with_params(
            "cli.remotePolicy.invalidJson",
            &[("error", &error.to_string())],
        )
    })?;
    let settings = document
        .as_object()
        .and_then(|object| object.get("settings"))
        .cloned()
        .unwrap_or(document);
    Ok(FetchOutcome::Updated { settings, etag })
}

fn cache_overlay(
    config: &RemotePolicyConfig,
    cached: Option<&RemotePolicyCache>,
    allow_any_age: bool,
) -> Result<ProjectConfig, CliError> {
    let cached = cached.ok_or_else(|| CliError::Config {
        reason: t("cli.remotePolicy.cacheUnavailable"),
    })?;
    let age = now_epoch_secs().saturating_sub(cached.fetched_at_epoch_secs);
    if !allow_any_age && age > config.max_stale.as_secs() {
        return Err(CliError::Config {
            reason: t_with_params(
                "cli.remotePolicy.cacheStale",
                &[
                    ("age", &age.to_string()),
                    ("maxAge", &config.max_stale.as_secs().to_string()),
                ],
            ),
        });
    }
    parse_overlay(&cached.settings)
}

fn parse_overlay(value: &Value) -> Result<ProjectConfig, CliError> {
    if !value.is_object() {
        return Err(CliError::Config {
            reason: t("cli.remotePolicy.settingsNotObject"),
        });
    }
    ProjectConfig::parse_legacy_json_sample(&value.to_string()).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.remotePolicy.settingsInvalid",
            &[("error", &error.to_string())],
        ),
    })
}

fn read_cache(path: &Path) -> Option<RemotePolicyCache> {
    let source = fs::read_to_string(path).ok()?;
    serde_json::from_str(&source).ok()
}

fn context_value(context: &CliContext, key: &str) -> Option<String> {
    context
        .config
        .get(key)
        .cloned()
        .or_else(|| std::env::var(key).ok())
        .filter(|value| !value.trim().is_empty())
}

fn default_cache_path() -> PathBuf {
    std::env::var_os("POEM_CONFIG_DIR")
        .or_else(|| std::env::var_os("CLAUDE_CONFIG_DIR"))
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .map(|home| PathBuf::from(home).join(".poem"))
        })
        .unwrap_or_else(|| PathBuf::from(".poem"))
        .join("remote-managed-policy-cache.json")
}

fn is_loopback_url(url: &Url) -> bool {
    match url.host_str() {
        Some(host) if host.eq_ignore_ascii_case("localhost") => true,
        Some(host) => host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback()),
        None => false,
    }
}

fn parse_bool(value: &str) -> Result<bool, CliError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => Err(CliError::Config {
            reason: t_with_params("cli.remotePolicy.invalidBoolean", &[("value", value)]),
        }),
    }
}

fn parse_u64(field: &str, value: &str) -> Result<u64, CliError> {
    value.parse::<u64>().map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.remotePolicy.invalidField",
            &[("field", field), ("error", &error.to_string())],
        ),
    })
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_policy_requires_https_except_loopback() {
        assert!(!is_loopback_url(
            &Url::parse("http://example.com/policy").unwrap()
        ));
        assert!(is_loopback_url(
            &Url::parse("http://127.0.0.1:8080/policy").unwrap()
        ));
        assert!(is_loopback_url(
            &Url::parse("http://[::1]:8080/policy").unwrap()
        ));
    }

    #[test]
    fn remote_policy_cache_rejects_stale_mandatory_data() {
        let config = RemotePolicyConfig {
            url: Url::parse("https://policy.example.test/settings").unwrap(),
            token: None,
            required: true,
            timeout: Duration::from_secs(1),
            max_stale: Duration::from_secs(10),
            cache_path: PathBuf::from("unused"),
        };
        let cache = RemotePolicyCache {
            url: config.url.to_string(),
            etag: Some("v1".to_string()),
            fetched_at_epoch_secs: now_epoch_secs().saturating_sub(11),
            settings: serde_json::json!({}),
        };
        assert!(cache_overlay(&config, Some(&cache), false).is_err());
        assert!(cache_overlay(&config, Some(&cache), true).is_ok());
    }

    #[test]
    fn remote_policy_envelope_extracts_settings() {
        let response = serde_json::json!({
            "version": 4,
            "settings": { "language": "en" }
        });
        let settings = response
            .as_object()
            .and_then(|object| object.get("settings"))
            .cloned()
            .unwrap();
        let overlay = parse_overlay(&settings).unwrap();
        assert_eq!(overlay.language, "en");
    }
}
