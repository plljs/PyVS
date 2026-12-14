//! 模型管理模块。
//!
//! 覆盖模型查看、切换和列表。

use crate::settings_path::{map_config_error, writable_config_file_for_set};
use crate::{CliContext, CliError};
use poem_config::commands::{CommandOutput, config_reset, config_set};
use poem_i18n::{t, t_with_params};
use std::collections::BTreeMap;

const COMMON_HELP_ARGS: &[&str] = &["help", "-h", "--help"];
const COMMON_INFO_ARGS: &[&str] = &["current", "status", "info", "-i", "--info"];

/// 渲染 model 命令输出。
pub fn render_model(context: &mut CliContext, name: Option<&str>) -> Result<String, CliError> {
    let arg = name.map(str::trim).filter(|value| !value.is_empty());
    match arg {
        Some(value) if COMMON_HELP_ARGS.contains(&value) => Ok(t("cli.model.helpText")),
        Some(value) if COMMON_INFO_ARGS.contains(&value) => Ok(render_current_model(context)),
        Some("default") => reset_to_default_model(context),
        Some(model_name) => {
            validate_model(model_name)?;
            if !is_model_allowed_by_available_models(
                model_name,
                context.runtime_config.project.available_models.as_deref(),
                &context.runtime_config.project.model_overrides,
            ) {
                return Err(CliError::Config {
                    reason: t_with_params(
                        "cli.model.notAvailableRestricted",
                        &[("model", model_name)],
                    ),
                });
            }
            let config_path =
                writable_config_file_for_set(context).ok_or_else(|| CliError::Config {
                    reason: t("model.setNeedsWritablePath"),
                })?;
            let output =
                config_set(&config_path, "api.model", model_name).map_err(map_config_error)?;
            let CommandOutput::SetOk { key, value } = output else {
                return Err(CliError::Config {
                    reason: t("model.setUnexpectedResult"),
                });
            };
            context.runtime_config.project.api.model = Some(model_name.to_string());
            context
                .config
                .insert("model".to_string(), model_name.to_string());
            crate::context::apply_switched_model_limits(context, model_name);
            Ok(format!(
                "Set model to {model_name}\nconfig_persisted=true\nconfig_path={}\nkey={key}\nvalue={value}",
                config_path.display()
            ))
        }
        _ => {
            let current = render_current_model(context);
            Err(CliError::Config {
                reason: format!(
                    "model: interactive picker unavailable in non-TUI CLI\n{current}\nreason=pass `--info` or a model name to set; use Rust TUI for interactive model selection"
                ),
            })
        }
    }
}

fn reset_to_default_model(context: &mut CliContext) -> Result<String, CliError> {
    let config_path = writable_config_file_for_set(context).ok_or_else(|| CliError::Config {
        reason: t("model.defaultNeedsWritablePath"),
    })?;
    let output = config_reset(&config_path, "api.model").map_err(map_config_error)?;
    let CommandOutput::SetOk { key, value } = output else {
        return Err(CliError::Config {
            reason: t("model.defaultUnexpectedResult"),
        });
    };
    context.runtime_config.project.api.model = None;
    context.config.remove("model");
    let default_model = poem_utils::model_registry::default_model_id().to_string();
    crate::context::apply_switched_model_limits(context, &default_model);
    Ok(format!(
        "Set model to Default (recommended)\nconfig_persisted=true\nconfig_path={}\nkey={key}\nvalue={value}",
        config_path.display()
    ))
}

/// 验证模型名称。
pub fn validate_model(name: &str) -> Result<(), CliError> {
    if name.trim().is_empty() {
        return Err(CliError::Config {
            reason: t("cli.modelNameCannotBeEmpty").to_string(),
        });
    }
    Ok(())
}

fn is_model_allowed_by_available_models(
    model: &str,
    available_models: Option<&[String]>,
    model_overrides: &BTreeMap<String, String>,
) -> bool {
    let Some(available_models) = available_models else {
        return true;
    };
    if available_models.is_empty() {
        return false;
    }
    let normalized_model = resolve_overridden_model(model, model_overrides);
    let normalized_allowlist: Vec<String> = available_models
        .iter()
        .map(|entry| entry.trim().to_ascii_lowercase())
        .filter(|entry| !entry.is_empty())
        .collect();
    if normalized_allowlist.is_empty() {
        return false;
    }

    if normalized_allowlist
        .iter()
        .any(|entry| entry == &normalized_model)
        && (!is_model_family_alias(&normalized_model)
            || !family_has_specific_entries(&normalized_model, &normalized_allowlist))
    {
        return true;
    }

    for entry in &normalized_allowlist {
        if is_model_family_alias(entry)
            && !family_has_specific_entries(entry, &normalized_allowlist)
            && model_belongs_to_family(&normalized_model, entry)
        {
            return true;
        }
    }

    if let Some(resolved) = resolve_model_alias(&normalized_model)
        && normalized_allowlist.iter().any(|entry| entry == &resolved)
    {
        return true;
    }

    for entry in &normalized_allowlist {
        if !is_model_family_alias(entry)
            && let Some(resolved_entry) = resolve_model_alias(entry)
            && resolved_entry == normalized_model
        {
            return true;
        }
    }

    normalized_allowlist
        .iter()
        .filter(|entry| !is_model_family_alias(entry) && resolve_model_alias(entry).is_none())
        .any(|entry| model_matches_version_prefix(&normalized_model, entry))
}

fn resolve_overridden_model(model: &str, model_overrides: &BTreeMap<String, String>) -> String {
    let trimmed = model.trim();
    for (canonical_id, override_value) in model_overrides {
        if override_value == trimmed {
            return canonical_id.trim().to_ascii_lowercase();
        }
    }
    trimmed.to_ascii_lowercase()
}

fn is_model_alias(model: &str) -> bool {
    matches!(
        model,
        "sonnet" | "opus" | "haiku" | "best" | "sonnet[1m]" | "opus[1m]" | "opusplan"
    )
}

fn is_model_family_alias(model: &str) -> bool {
    matches!(model, "sonnet" | "opus" | "haiku")
}

pub(crate) fn resolve_model_alias(model: &str) -> Option<String> {
    let (base, suffix) = model
        .strip_suffix("[1m]")
        .map(|base| (base.trim(), "[1m]"))
        .unwrap_or((model, ""));
    let resolved = match base {
        "sonnet" => "poem-sonnet-4-6",
        "haiku" => "poem-haiku-4-5-20251001",
        "opus" | "best" => "poem-opus-4-6",
        "opusplan" => "poem-sonnet-4-6",
        _ => return None,
    };
    Some(format!("{resolved}{suffix}"))
}

fn model_belongs_to_family(model: &str, family: &str) -> bool {
    model.contains(family)
        || (is_model_alias(model)
            && resolve_model_alias(model)
                .map(|resolved| resolved.contains(family))
                .unwrap_or(false))
}

fn prefix_matches_model(model_name: &str, prefix: &str) -> bool {
    model_name.starts_with(prefix)
        && (model_name.len() == prefix.len()
            || model_name
                .as_bytes()
                .get(prefix.len())
                .is_some_and(|value| *value == b'-'))
}

fn model_matches_version_prefix(model: &str, entry: &str) -> bool {
    let resolved = resolve_model_alias(model).unwrap_or_else(|| model.to_string());
    prefix_matches_model(&resolved, entry)
        || (!entry.starts_with("poem-")
            && prefix_matches_model(&resolved, &format!("poem-{entry}")))
}

fn family_has_specific_entries(family: &str, allowlist: &[String]) -> bool {
    allowlist.iter().any(|entry| {
        if is_model_family_alias(entry) {
            return false;
        }
        entry.find(family).is_some_and(|idx| {
            let after_family = idx + family.len();
            after_family == entry.len() || entry.as_bytes().get(after_family) == Some(&b'-')
        })
    })
}

fn render_current_model(context: &CliContext) -> String {
    let current = context
        .runtime_config
        .project
        .api
        .model
        .clone()
        .or_else(|| context.config.get("model").cloned())
        .unwrap_or_else(|| "default".to_string());
    let session_model = context.config.get("model.session_override");
    let effort = context.config.get("effort");
    let mut lines = Vec::new();
    if let Some(session_model) = session_model {
        lines.push(t_with_params(
            "cli.model.currentSessionOverride",
            &[("model", session_model.as_str())],
        ));
        lines.push(t_with_params(
            "cli.model.baseModel",
            &[("model", current.as_str())],
        ));
    } else {
        lines.push(t_with_params(
            "cli.model.current",
            &[("model", current.as_str())],
        ));
    }
    if let Some(effort) = effort {
        lines.push(format!("effort: {effort}"));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CliContext;

    #[test]
    fn model_info_shows_current() {
        let mut context = CliContext::snapshot();
        let output = render_model(&mut context, Some("info")).unwrap();
        assert!(output.contains("Current model:"));
    }

    #[test]
    fn model_info_reads_structured_runtime_model_like_ts_app_state() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("model".to_string(), "stale-snapshot".to_string());
        context.runtime_config.project.api.model = Some("poem-runtime".to_string());

        let output = render_model(&mut context, Some("info")).unwrap();

        assert!(output.contains("Current model: poem-runtime"));
        assert!(!output.contains("stale-snapshot"));
    }

    #[test]
    fn model_set_without_path_fails() {
        let _env = crate::test_env::lock();
        unsafe {
            std::env::remove_var("POEM_CONFIG_DIR");
            std::env::remove_var("CLAUDE_CONFIG_DIR");
        }
        let directory = tempfile::tempdir().unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(directory.path());
        context.runtime_config.setting_source_filter = Some(vec![]);
        context.runtime_config_overrides.setting_sources = Some(vec![]);
        let error = render_model(&mut context, Some("claude-sonnet-4-20250514")).unwrap_err();
        assert!(matches!(error, CliError::Config { .. }));
    }

    #[test]
    fn model_set_switches_effective_limits_and_switching_back_restores_them() {
        let root = std::env::temp_dir().join(format!(
            "poem-cli-model-limits-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let config_path = root.join(".poemrc.json");
        std::fs::write(&config_path, r#"{"api":{"format":"auto"}}"#).unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context
            .runtime_config
            .loaded_files
            .push(config_path.clone());
        let original = "claude-opus-4-6";
        let small = "claude-sonnet-4-6";
        crate::context::apply_switched_model_limits(&mut context, original);
        let original_max = context.runtime_config.project.api.max_tokens;
        let original_window = context.runtime_config.project.api.context_window;

        render_model(&mut context, Some(small)).unwrap();
        let expected =
            poem_core::model_capabilities::resolve_switched_model_limits(small, None, None);
        assert_eq!(
            context.runtime_config.project.api.max_tokens,
            Some(expected.max_output_tokens)
        );
        assert_eq!(
            context.runtime_config.project.api.context_window,
            u32::try_from(expected.context_window).ok()
        );

        render_model(&mut context, Some(original)).unwrap();
        assert_eq!(context.runtime_config.project.api.max_tokens, original_max);
        assert_eq!(
            context.runtime_config.project.api.context_window,
            original_window
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn model_default_removes_persisted_model_like_ts_null_select() {
        let root = std::env::temp_dir().join(format!(
            "poem-cli-model-default-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let config_path = root.join(".poem/settings.json");
        std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        std::fs::write(&config_path, r#"{"api":{"model":"poem-custom"}}"#).unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context
            .runtime_config
            .loaded_files
            .push(config_path.clone());
        context.runtime_config.setting_source_filter =
            Some(vec![poem_config::SettingSource::Project]);
        context.runtime_config_overrides.setting_sources =
            Some(vec![poem_config::SettingSource::Project]);
        context.runtime_config.project.api.model = Some("poem-custom".to_string());
        context
            .config
            .insert("model".to_string(), "poem-custom".to_string());

        let output = render_model(&mut context, Some("default")).unwrap();

        assert!(output.contains("Set model to Default (recommended)"));
        assert_eq!(context.runtime_config.project.api.model, None);
        assert!(!context.config.contains_key("model"));
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert!(persisted["api"].get("model").is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn model_available_models_allowlist_matches_ts_local_rules() {
        let no_overrides = BTreeMap::new();
        assert!(is_model_allowed_by_available_models(
            "custom-model",
            None,
            &no_overrides
        ));
        assert!(is_model_allowed_by_available_models(
            "best",
            Some(&["opus".to_string()]),
            &no_overrides
        ));
        assert!(is_model_allowed_by_available_models(
            "poem-opus-4-6",
            Some(&["opus".to_string()]),
            &no_overrides
        ));
        assert!(is_model_allowed_by_available_models(
            "poem-opus-4-5-20251101",
            Some(&["opus-4-5".to_string()]),
            &no_overrides
        ));
        assert!(is_model_allowed_by_available_models(
            "opus[1m]",
            Some(&["poem-opus-4-6[1m]".to_string()]),
            &no_overrides
        ));

        let mut overrides = BTreeMap::new();
        overrides.insert("poem-opus-4-6".to_string(), "provider-opus-arn".to_string());
        assert!(is_model_allowed_by_available_models(
            "provider-opus-arn",
            Some(&["poem-opus-4-6".to_string()]),
            &overrides
        ));
        assert!(!is_model_allowed_by_available_models(
            "opus",
            Some(&["sonnet".to_string()]),
            &no_overrides
        ));
        assert!(!is_model_allowed_by_available_models(
            "opus",
            Some(&["opus".to_string(), "opus-4-5".to_string()]),
            &no_overrides
        ));
        assert!(!is_model_allowed_by_available_models(
            "poem-opus-4-50",
            Some(&["opus-4-5".to_string()]),
            &no_overrides
        ));
        assert!(is_model_allowed_by_available_models(
            "poem-haiku-4-5",
            None,
            &no_overrides
        ));
        assert!(!is_model_allowed_by_available_models(
            "poem-haiku-4-5",
            Some(&[]),
            &no_overrides
        ));
    }

    #[test]
    fn model_set_respects_available_models_allowlist_like_ts() {
        let root = std::env::temp_dir().join(format!(
            "poem-cli-model-allowlist-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let config_path = root.join(".poemrc.json");
        std::fs::write(&config_path, r#"{"api":{"format":"auto"}}"#).unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context
            .runtime_config
            .loaded_files
            .push(config_path.clone());
        context.runtime_config.project.available_models = Some(vec!["sonnet".to_string()]);

        let error = render_model(&mut context, Some("opus")).unwrap_err();

        assert!(
            error
                .to_string()
                .contains("Your organization restricts model selection")
        );
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert!(persisted["api"].get("model").is_none());
        let _ = std::fs::remove_dir_all(root);
    }
}
