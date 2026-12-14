//! Compound AI 配置加载模块。
//!
//! 从配置文件加载Compound AI配置，支持多模型绑定和workflow阶段管理。

use crate::CliError;
use poem_agent::team_task_manager::platform_config_dir as config_dir;
use poem_i18n::{t, t_with_params};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Compound AI 配置。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CompoundAIConfig {
    /// 执行阶段模型
    pub execution_model: ModelConfigEntry,
    /// 思考阶段模型（可选）
    pub thinking_model: Option<ModelConfigEntry>,
    /// 批判阶段模型（可选）
    pub critique_model: Option<ModelConfigEntry>,
    /// 压缩阶段模型（可选）
    pub compaction_model: Option<ModelConfigEntry>,
    /// Optional task-aware code route.
    #[serde(default)]
    pub code_model: Option<ModelConfigEntry>,
    /// Optional task-aware conversation route.
    #[serde(default)]
    pub conversation_model: Option<ModelConfigEntry>,
    /// Optional task-aware mathematics route.
    #[serde(default)]
    pub math_model: Option<ModelConfigEntry>,
    /// Optional task-aware multimodal route.
    #[serde(default)]
    pub vision_model: Option<ModelConfigEntry>,
}

/// 模型配置条目。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelConfigEntry {
    /// 模型ID
    pub model_id: String,
    /// Provider名称
    pub provider: String,
    /// 温度参数
    pub temperature: Option<f32>,
    /// 最大token数
    pub max_tokens: Option<u32>,
    /// 推理effort
    pub reasoning_effort: Option<String>,
}

impl Default for ModelConfigEntry {
    fn default() -> Self {
        Self {
            model_id: "claude-sonnet-4".to_string(),
            provider: "anthropic".to_string(),
            temperature: None,
            max_tokens: None,
            reasoning_effort: None,
        }
    }
}

impl CompoundAIConfig {
    /// 获取配置目录路径
    fn get_config_dir() -> PathBuf {
        std::env::var_os("POEM_CONFIG_DIR")
            .or_else(|| std::env::var_os("CLAUDE_CONFIG_DIR"))
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                config_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join("poem")
            })
    }

    /// 从文件加载配置
    pub fn load() -> Result<Self, CliError> {
        let config_path = Self::get_config_dir().join("compound_ai.json");

        if config_path.exists() {
            let content = std::fs::read_to_string(&config_path).map_err(|e| CliError::Config {
                reason: t_with_params(
                    "cli.readCompoundAiConfigFailed",
                    &[("error", &e.to_string())],
                ),
            })?;

            serde_json::from_str(&content).map_err(|e| CliError::Config {
                reason: t_with_params(
                    "cli.parseCompoundAiConfigFailed",
                    &[("error", &e.to_string())],
                ),
            })
        } else {
            tracing::info!("{}", t("compoundAiConfig.missingConfigUseDefault"));
            Ok(Self::default())
        }
    }

    /// Load routing configuration only when the user actually created it.
    pub fn load_if_exists() -> Result<Option<Self>, CliError> {
        let config_path = Self::get_config_dir().join("compound_ai.json");
        if !config_path.exists() {
            return Ok(None);
        }
        Self::load().map(Some)
    }

    /// 保存配置到文件
    pub fn save(&self) -> Result<(), CliError> {
        let config_dir = Self::get_config_dir();
        let config_path = config_dir.join("compound_ai.json");

        std::fs::create_dir_all(&config_dir).map_err(|e| CliError::Config {
            reason: t_with_params("cli.createConfigDirFailed", &[("error", &e.to_string())]),
        })?;

        let content = serde_json::to_string_pretty(self).map_err(|e| CliError::Config {
            reason: t_with_params(
                "cli.serializeCompoundAiConfigFailed",
                &[("error", &e.to_string())],
            ),
        })?;

        std::fs::write(&config_path, content).map_err(|e| CliError::Config {
            reason: t_with_params(
                "cli.writeCompoundAiConfigFailed",
                &[("error", &e.to_string())],
            ),
        })?;

        tracing::info!(
            "{}",
            t_with_params(
                "compoundAiConfig.savedTo",
                &[("path", &config_path.display().to_string())]
            )
        );
        Ok(())
    }
}

/// Build the production Core routing policy without changing behavior when no
/// Compound AI configuration exists.
pub fn create_model_route_policy(
    provider: &str,
    default_model: &str,
) -> Result<Option<poem_core::ModelRoutePolicy>, CliError> {
    let Some(config) = CompoundAIConfig::load_if_exists()? else {
        return Ok(None);
    };
    create_model_route_policy_from_config(provider, default_model, config).map(Some)
}

pub(crate) fn load_model_route_plan(
    provider: &str,
    default_model: &str,
) -> Result<Option<(poem_core::ModelRoutePolicy, Vec<ModelConfigEntry>)>, CliError> {
    let Some(config) = CompoundAIConfig::load_if_exists()? else {
        return Ok(None);
    };
    let entries = configured_route_entries(&config);
    validate_unambiguous_model_routes(&entries)?;
    let policy = create_model_route_policy_from_config(provider, default_model, config)?;
    Ok(Some((policy, entries)))
}

fn configured_route_entries(config: &CompoundAIConfig) -> Vec<ModelConfigEntry> {
    let mut entries = vec![config.execution_model.clone()];
    entries.extend(
        [
            config.thinking_model.clone(),
            config.critique_model.clone(),
            config.compaction_model.clone(),
            config.code_model.clone(),
            config.conversation_model.clone(),
            config.math_model.clone(),
            config.vision_model.clone(),
        ]
        .into_iter()
        .flatten(),
    );
    entries
        .sort_by_cached_key(|entry| (entry.provider.to_ascii_lowercase(), entry.model_id.clone()));
    entries.dedup_by(|left, right| {
        left.provider.eq_ignore_ascii_case(&right.provider) && left.model_id == right.model_id
    });
    entries
}

fn validate_unambiguous_model_routes(entries: &[ModelConfigEntry]) -> Result<(), CliError> {
    let mut providers_by_model = std::collections::HashMap::<&str, &str>::new();
    for entry in entries {
        let provider = entry.provider.trim();
        let model = entry.model_id.trim();
        if provider.is_empty() || model.is_empty() {
            return Err(CliError::Config {
                reason: t("cli.compoundAiConfig.routeEmpty"),
            });
        }
        if let Some(existing) = providers_by_model.insert(model, provider)
            && !existing.eq_ignore_ascii_case(provider)
        {
            return Err(CliError::Config {
                reason: t_with_params(
                    "cli.compoundAiConfig.routeAmbiguous",
                    &[
                        ("model", model),
                        ("existing", existing),
                        ("provider", provider),
                    ],
                ),
            });
        }
    }
    Ok(())
}

fn create_model_route_policy_from_config(
    provider: &str,
    default_model: &str,
    config: CompoundAIConfig,
) -> Result<poem_core::ModelRoutePolicy, CliError> {
    let mut policy = poem_core::ModelRoutePolicy::new(provider, default_model)
        .map_err(|reason| CliError::Config { reason })?;

    let mut add = |class, entry: Option<ModelConfigEntry>| -> Result<(), CliError> {
        let Some(entry) = entry else {
            return Ok(());
        };
        let mut route = poem_core::ModelRoute::new(entry.provider, entry.model_id)
            .map_err(|reason| CliError::Config { reason })?;
        if let Some(max_tokens) = entry.max_tokens {
            route = route.with_max_tokens(max_tokens as usize);
        }
        if let Some(temperature) = entry.temperature {
            route = route
                .with_temperature(temperature)
                .map_err(|reason| CliError::Config { reason })?;
        }
        policy
            .insert(class, route)
            .map_err(|reason| CliError::Config { reason })
    };

    add(poem_core::TaskClass::Code, config.code_model)?;
    add(
        poem_core::TaskClass::Conversation,
        config.conversation_model.or(Some(config.execution_model)),
    )?;
    add(
        poem_core::TaskClass::Math,
        config.math_model.or(config.thinking_model),
    )?;
    add(poem_core::TaskClass::Vision, config.vision_model)?;
    add(poem_core::TaskClass::Critique, config.critique_model)?;
    add(poem_core::TaskClass::Compaction, config.compaction_model)?;
    Ok(policy)
}

/// 创建Compound AI Manager（使用poem-agent中的类型）
pub fn create_compound_ai_manager() -> Result<Arc<Mutex<poem_agent::CompoundAIManager>>, CliError> {
    let config = CompoundAIConfig::load()?;
    let manager = Arc::new(Mutex::new(poem_agent::CompoundAIManager::new()));

    // 设置各阶段模型
    {
        let mut mgr = manager.lock().unwrap_or_else(|poisoned| {
            tracing::error!("{}", t("cli.log.compoundManagerPoisoned"));
            poisoned.into_inner()
        });
        mgr.set_phase_model(
            poem_agent::WorkflowPhase::Execution,
            poem_agent::ModelConfig {
                model_id: config.execution_model.model_id,
                max_tokens: config
                    .execution_model
                    .max_tokens
                    .map(|value| value.clamp(1, poem_api::MAX_PROVIDER_MAX_TOKENS as u32)),
                temperature: config.execution_model.temperature,
            },
        );

        if let Some(thinking) = config.thinking_model {
            mgr.set_phase_model(
                poem_agent::WorkflowPhase::Thinking,
                poem_agent::ModelConfig {
                    model_id: thinking.model_id,
                    max_tokens: thinking
                        .max_tokens
                        .map(|value| value.clamp(1, poem_api::MAX_PROVIDER_MAX_TOKENS as u32)),
                    temperature: thinking.temperature,
                },
            );
        }

        if let Some(critique) = config.critique_model {
            mgr.set_phase_model(
                poem_agent::WorkflowPhase::Critique,
                poem_agent::ModelConfig {
                    model_id: critique.model_id,
                    max_tokens: critique
                        .max_tokens
                        .map(|value| value.clamp(1, poem_api::MAX_PROVIDER_MAX_TOKENS as u32)),
                    temperature: critique.temperature,
                },
            );
        }

        if let Some(compaction) = config.compaction_model {
            mgr.set_phase_model(
                poem_agent::WorkflowPhase::Compaction,
                poem_agent::ModelConfig {
                    model_id: compaction.model_id,
                    max_tokens: compaction
                        .max_tokens
                        .map(|value| value.clamp(1, poem_api::MAX_PROVIDER_MAX_TOKENS as u32)),
                    temperature: compaction.temperature,
                },
            );
        }
    }

    tracing::info!("{}", t("compoundAiConfig.initialized"));
    Ok(manager)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn model(provider: &str, model_id: &str) -> ModelConfigEntry {
        ModelConfigEntry {
            model_id: model_id.to_string(),
            provider: provider.to_string(),
            temperature: None,
            max_tokens: None,
            reasoning_effort: None,
        }
    }

    #[test]
    fn test_default_config() {
        let config = CompoundAIConfig::default();
        assert_eq!(config.execution_model.model_id, "claude-sonnet-4");
    }

    #[test]
    fn test_save_and_load_config() {
        let _dir = tempdir().unwrap();
        let _original_config_dir = CompoundAIConfig::get_config_dir();

        // 使用临时目录进行测试
        let config = CompoundAIConfig {
            execution_model: ModelConfigEntry {
                model_id: "claude-opus-4".to_string(),
                provider: "anthropic".to_string(),
                temperature: Some(0.5),
                max_tokens: Some(8192),
                reasoning_effort: Some("high".to_string()),
            },
            thinking_model: None,
            critique_model: None,
            compaction_model: None,
            code_model: None,
            conversation_model: None,
            math_model: None,
            vision_model: None,
        };

        // 测试序列化
        let json = serde_json::to_string(&config).unwrap();
        assert!(json.contains("claude-opus-4"));
    }

    #[test]
    fn load_route_plan_reads_real_config_and_preserves_provider_parameters() {
        let dir = tempdir().unwrap();
        let _config_dir = crate::test_env::EnvVarGuard::set("POEM_CONFIG_DIR", dir.path());
        let config = CompoundAIConfig {
            execution_model: model("anthropic", "cloud-model"),
            code_model: Some(ModelConfigEntry {
                model_id: "local-code".to_string(),
                provider: "ollama".to_string(),
                temperature: Some(0.25),
                max_tokens: Some(4096),
                reasoning_effort: Some("high".to_string()),
            }),
            ..CompoundAIConfig::default()
        };
        std::fs::write(
            dir.path().join("compound_ai.json"),
            serde_json::to_vec_pretty(&config).unwrap(),
        )
        .unwrap();

        let (policy, entries) = load_model_route_plan("anthropic", "cloud-model")
            .unwrap()
            .expect("real config must produce a route plan");
        let decision = policy.resolve(poem_core::TaskClass::Code, None, "fix Rust", &[]);

        assert_eq!(decision.provider, "ollama");
        assert_eq!(decision.model, "local-code");
        assert_eq!(decision.max_tokens, Some(4096));
        assert_eq!(decision.temperature, Some(0.25));
        assert!(
            entries
                .iter()
                .any(|entry| { entry.provider == "ollama" && entry.model_id == "local-code" })
        );
    }

    #[test]
    fn configured_entries_deduplicate_provider_names_case_insensitively() {
        let config = CompoundAIConfig {
            execution_model: model("Anthropic", "shared"),
            code_model: Some(model("ollama", "code")),
            conversation_model: Some(model("anthropic", "shared")),
            ..CompoundAIConfig::default()
        };

        let entries = configured_route_entries(&config);

        assert_eq!(
            entries
                .iter()
                .filter(|entry| entry.model_id == "shared")
                .count(),
            1
        );
    }

    #[test]
    fn route_plan_rejects_same_model_id_across_different_providers() {
        let dir = tempdir().unwrap();
        let _config_dir = crate::test_env::EnvVarGuard::set("POEM_CONFIG_DIR", dir.path());
        let config = CompoundAIConfig {
            execution_model: model("anthropic", "shared-model"),
            code_model: Some(model("ollama", "shared-model")),
            ..CompoundAIConfig::default()
        };
        std::fs::write(
            dir.path().join("compound_ai.json"),
            serde_json::to_vec(&config).unwrap(),
        )
        .unwrap();

        let error = load_model_route_plan("anthropic", "cloud-model").unwrap_err();

        assert!(error.to_string().contains("ambiguous across providers"));
    }
}
