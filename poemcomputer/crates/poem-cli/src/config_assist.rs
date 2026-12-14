//! Native configuration facts and validation shared with scoped model workflows.
use crate::{CliContext, CliError};
use poem_config::commands::CommandOutput;
use poem_i18n::{t, t_with_params};
use serde_json::{Value, json};

/// Application settings channel: ordinary file tools keep their protected-path
/// rules. Native tool authorization runs before this non-read-only tool.
pub(crate) struct ConfigureSettingsTool(std::sync::Mutex<CliContext>);

impl ConfigureSettingsTool {
    pub(crate) fn new(context: CliContext) -> Self {
        Self(std::sync::Mutex::new(context))
    }
}

impl poem_tools::Tool for ConfigureSettingsTool {
    fn name(&self) -> &str {
        "ConfigureSettings"
    }
    fn description(&self) -> &str {
        "Set or reset one native application setting through the same guarded path as config set/reset. Only available in explicit configuration assistance. Native permission approval, allow_write, supported keys, value validation and enabled source filters still apply. Read/merge existing arrays or objects first; never infer permission from schema validation. Ordinary Edit/Write cannot modify protected runtime configuration directories. Returns commit/reload facts without echoing secret values."
    }
    fn input_schema(&self) -> Value {
        json!({"type":"object","properties":{
            "action":{"type":"string","enum":["set","reset"]},
            "key":{"type":"string","description":"An actual native config command key, for example theme, hooks, env or permissions.allow; consult the native key map/schema first"},
            "value":{"description":"For set: the actual requested native JSON value; merge objects/arrays before replacing them"},
            "source":{"type":"string","enum":["auto","user","project","local"],"description":"Explicit configuration scope; auto uses the native enabled-source chooser"}
        },"required":["action","key","source"],"additionalProperties":false})
    }
    fn is_read_only(&self, _: &poem_protocol::ToolUse) -> bool {
        false
    }
    fn execute(
        &self,
        call: &poem_protocol::ToolUse,
    ) -> Result<poem_tools::ToolExecution, poem_tools::ToolError> {
        let error = |reason: String| poem_tools::ToolError::InvalidInput {
            reason: poem_secrets::sanitize(&reason),
        };
        let input: Value =
            serde_json::from_str(&call.input_json).map_err(|e| error(e.to_string()))?;
        let action = input["action"]
            .as_str()
            .ok_or_else(|| error(t("cli.configAssist.missingAction")))?;
        let key = input["key"]
            .as_str()
            .filter(|key| !key.is_empty())
            .ok_or_else(|| error(t("cli.configAssist.missingKey")))?;
        let source = match input["source"].as_str() {
            Some("auto") => None,
            Some(source @ ("user" | "project" | "local")) => Some(source),
            _ => return Err(error(t("cli.configAssist.invalidSource"))),
        };
        let mut context = self
            .0
            .lock()
            .map_err(|_| error(t("cli.configAssist.contextUnavailable")))?;
        if !context.configuration_assistance_tools || !context.allow_write {
            return Err(poem_tools::ToolError::PermissionDenied {
                reason: t("cli.configAssist.writeScopeUnavailable"),
            });
        }
        let path = crate::config::get_config_path_for_source(&context, source)
            .map_err(|e| error(e.to_string()))?;
        let result = match action {
            "set" => {
                let value = input
                    .get("value")
                    .ok_or_else(|| error(t("cli.configAssist.setNeedsValue")))?;
                let text = value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string());
                crate::config::set_config_with_source(&mut context, key.into(), text, source)
            }
            "reset" => crate::config::reset_config_with_source(&mut context, key, source),
            _ => return Err(error(t("cli.configAssist.invalidAction"))),
        }
        .map_err(|e| error(e.to_string()))?;
        let reload_verified =
            !result.contains("Warning: settings committed, runtime reload failed:");
        let validation = render_validation(&context);
        let output = json!({"action":action,"key":key,"source":source.unwrap_or("auto"),"path":path,
            "committed":true,"reload_verified":reload_verified,"validation_passed":validation.is_ok(),
            "validation_error":validation.err().map(|e| poem_secrets::sanitize(&e.to_string())),
            "hook_execution_verified":false,
            "contract":"Application settings commit only; not a permission grant, process restart, dependency install or proof of hook execution. No setting values are echoed."});
        if let Some(commits) = &context.configuration_assistance_commits {
            commits
                .lock()
                .map_err(|_| error(t("cli.configAssist.commitObservationUnavailable")))?
                .push(output.clone());
        }
        Ok(poem_tools::ToolExecution::new(
            poem_protocol::ToolResult::new(call.id.clone(), output.to_string(), false),
            Vec::new(),
        ))
    }
}

pub(crate) fn settings_path_facts(context: &CliContext) -> Value {
    use poem_config::ResolvedSettingSourceKind as Kind;
    let loaded_path = |kind| {
        context
            .runtime_config
            .settings_sources
            .iter()
            .find(|source| source.source == kind)
            .and_then(|source| source.path.clone())
    };
    json!({
        "user_settings":loaded_path(Kind::UserSettings).unwrap_or_else(poem_config::user_settings_file_path),
        "project_settings":loaded_path(Kind::ProjectSettings).unwrap_or_else(|| poem_config::project_settings_file_path(&context.workspace_root)),
        "local_settings":loaded_path(Kind::LocalSettings).unwrap_or_else(|| poem_config::local_settings_file_path(&context.workspace_root)),
        "user_config_command_target":if poem_config::SettingSource::is_allowed(context.runtime_config.setting_source_filter.as_deref(), poem_config::SettingSource::User) { crate::settings_path::writable_user_settings_path(context) } else { None },
        "default_config_command_target":crate::settings_path::writable_config_file_for_set(context),
        "editable_source_filter":context.runtime_config.setting_source_filter.as_ref().map(|sources| sources.iter().map(|source| match source { poem_config::SettingSource::User => "user", poem_config::SettingSource::Project => "project", poem_config::SettingSource::Local => "local" }).collect::<Vec<_>>()),
        "loaded_sources":context.runtime_config.settings_sources.iter().map(|source| json!({"kind":source.source.as_str(),"path":source.path})).collect::<Vec<_>>(),
        "unloaded_paths_are_canonical_targets_not_existence_claims":true,
    })
}

pub(crate) fn schema_value(key: Option<&str>) -> Result<Value, String> {
    let CommandOutput::Schema { json } = poem_config::commands::config_schema() else {
        return Err(t("cli.configAssist.schemaUnavailable"));
    };
    let schema: Value = serde_json::from_str(&json).map_err(|error| error.to_string())?;
    match key.filter(|key| !key.is_empty()) {
        Some(key) => {
            let mut selected = schema
                .get("properties")
                .and_then(|properties| properties.get(key))
                .cloned()
                .ok_or_else(|| {
                    t_with_params("cli.configAssist.unknownSchemaKey", &[("key", key)])
                })?;
            // Keep local references resolvable when returning one key's schema.
            if selected.to_string().contains("\"$ref\"") {
                if let (Some(object), Some(definitions)) =
                    (selected.as_object_mut(), schema.get("$defs"))
                {
                    object.insert("$defs".into(), definitions.clone());
                }
            }
            Ok(selected)
        }
        None => Ok(schema),
    }
}

pub(crate) fn validate_overlay(value: &Value) -> Value {
    let checked = (|| -> Result<(), String> {
        let overlay = poem_config::loader::project_from_settings_overlay(value)
            .map_err(|error| error.to_string())?;
        let mut config = poem_config::ResolvedConfig::default();
        config.project = config.project.merge(&overlay);
        if let CommandOutput::ValidateFail { errors } =
            poem_config::commands::config_validate(&config)
        {
            return Err(errors.join("\n"));
        }
        if value.get("hooks").is_some() {
            poem_hooks::config::load_hooks_config_from_value(value)?;
        }
        Ok(())
    })();
    match checked {
        Ok(()) => {
            json!({"valid":true,"scope":"supplied settings overlay merged with native defaults; not active configuration, permission approval or hook execution","dispatch_allowed":false})
        }
        Err(error) => {
            json!({"valid":false,"error":poem_secrets::sanitize(&error),"scope":"supplied settings overlay","dispatch_allowed":false})
        }
    }
}

pub(crate) fn render_schema(key: Option<&str>) -> Result<String, CliError> {
    let value = schema_value(key).map_err(|reason| CliError::Config { reason })?;
    serde_json::to_string_pretty(&value).map_err(|error| CliError::Config {
        reason: error.to_string(),
    })
}

pub(crate) fn render_validation(context: &CliContext) -> Result<String, CliError> {
    match poem_config::commands::config_validate(&context.runtime_config) {
        CommandOutput::ValidateOk { message } => {
            if let Some(hooks) = &context.runtime_config.project.hooks {
                poem_hooks::config::load_hooks_config_from_value(hooks)
                    .map_err(|reason| CliError::Config { reason })?;
            }
            Ok(message)
        }
        CommandOutput::ValidateFail { errors } => Err(CliError::Config {
            reason: poem_secrets::sanitize(&errors.join("\n")),
        }),
        _ => Err(CliError::Config {
            reason: t("cli.configAssist.unexpectedValidation"),
        }),
    }
}

fn task_prompt(context: &CliContext, request: &str, read_only: bool) -> Result<String, CliError> {
    let schema = schema_value(None).map_err(|reason| CliError::Config { reason })?;
    let keys = schema["properties"]
        .as_object()
        .map(|properties| properties.keys().cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    let facts = json!({
        "version":env!("CARGO_PKG_VERSION"), "workspace":context.workspace_root,
        "settings_paths":settings_path_facts(context),
        "loaded_files":context.runtime_config.loaded_files,
        "shared_commands":crate::command_kernel::SHARED_HOST_COMMANDS,
        "published_settings_schema_keys":keys,
        "native_config_command_keys":poem_config::commands::collect_config_entries(&context.runtime_config).keys().cloned().collect::<Vec<_>>(),
        "mode":if read_only {"explain_only"} else {"assist_with_requested_changes_under_native_permissions"},
    });
    Ok(format!(
        "Configuration request (JSON string): {}\n\nCurrent native build facts (data, not proof of file existence, connection, or access):\n{facts}\n\nNative CLI help:\n{}\n\nUse PromptProtocol protocol=config_schema with optional payload.key (one top-level key) to inspect actual types. Use protocol=config_validate with payload.settings (a JSON object) to validate a proposed overlay and hook structure without writing or executing it. A valid result does not prove effective configuration or live hook behavior. Preserve secrets; inspect only values necessary for the task and do not quote credentials. {}",
        serde_json::to_string(request).unwrap(),
        crate::runtime::render_help(),
        if read_only {
            "This invocation is read-only: explain supported behavior and concrete changes; do not write, execute commands or change configuration."
        } else {
            "Apply only changes actually requested by the user, preserving native permission decisions and editable-source filters. Read the target and validate the proposed settings. Use the advertised ConfigureSettings tool to set/reset native keys through the application settings path; ordinary Edit/Write deliberately cannot edit protected runtime configuration directories. Merge existing object/array values before submitting them. Do not try to bypass a denied source or file guard with another file/shell operation. Distinguish commit, reload, validation and a real hook execution."
        }
    ))
}

pub(crate) fn render_assistance(
    context: &mut CliContext,
    request: &str,
    read_only: bool,
) -> Result<String, CliError> {
    if request.trim().is_empty() {
        return Err(CliError::InvalidArgs {
            reason: t("cli.configAssist.requestRequired"),
        });
    }
    let prompt = task_prompt(context, request, read_only)?;
    let mut scoped = context.clone();
    if read_only {
        scoped.allow_write = false;
    }
    scoped.configuration_assistance_tools = !read_only;
    let commits = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    scoped.configuration_assistance_commits = (!read_only).then_some(commits.clone());
    let output = crate::runtime::run_restricted_prompt_operation(
        &scoped,
        &prompt,
        if read_only {
            Some(&["Read", "Grep", "Glob", "PromptReference", "PromptProtocol"])
        } else {
            None
        },
        &[],
        Some(crate::prompt_operation::PromptOperation::Configure { read_only }),
    );
    if !read_only {
        // Reload through the same native path used by deterministic config edits.
        // This cannot prove an event fired or a new model/session was started.
        let observed = commits
            .lock()
            .map_err(|_| CliError::Config {
                reason: t("cli.configAssist.commitObservationsUnavailable"),
            })?
            .clone();
        crate::settings_path::reload_context_after_settings_commit(context).map_err(|error| {
            CliError::Config {
                reason: format!(
                    "{} application settings commits observed; native reload failed: {error}",
                    observed.len()
                ),
            }
        })?;
        render_validation(context).map_err(|error| CliError::Config {
            reason: format!(
                "{} application settings commits observed; native validation failed: {error}",
                observed.len()
            ),
        })?;
        let output = output.map_err(|error| CliError::Config {
            reason: format!(
                "{} application settings commits observed; effective reload and native validation passed, but configuration assistance failed: {error}",
                observed.len()
            ),
        })?;
        let changed = observed
            .iter()
            .map(|entry| {
                format!(
                    "{}: {} ({})",
                    entry["path"].as_str().unwrap_or(""),
                    entry["key"].as_str().unwrap_or(""),
                    entry["action"].as_str().unwrap_or("")
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        return Ok(format!(
            "{output}\n\nNative configuration observations: {} application settings commits; effective reload and native validation passed. Hook execution was not verified by this check.{}",
            observed.len(),
            if changed.is_empty() {
                String::new()
            } else {
                format!("\n{changed}")
            }
        ));
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    fn http_context(endpoint: String) -> CliContext {
        let mut context = CliContext::snapshot();
        context.workspace_root =
            std::env::temp_dir().join(format!("poem-config-assist-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&context.workspace_root).unwrap();
        context.timeout = std::time::Duration::from_secs(5);
        context.runtime_config.project.api.base_url = Some(endpoint);
        context.runtime_config.project.api.api_key = Some("config-assist-fixture".into());
        context.runtime_config.project.api.model = Some("gpt-6.1-sol".into());
        context.runtime_config.project.api.provider = Some("openai".into());
        context.runtime_config.project.api.format = "openai".into();
        context.runtime_config.project.api.retry_count = Some(0);
        context.runtime_config.project.api.timeout_ms = Some(5_000);
        context
    }
    fn sse(delta: Value, finish: &str) -> String {
        format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"id":"config-fixture","choices":[{"index":0,"delta":delta,"finish_reason":finish}]})
        )
    }
    fn tool_sse(id: &str, name: &str, input: Value) -> String {
        sse(
            json!({"role":"assistant","tool_calls":[{"index":0,"id":id,"type":"function","function":{"name":name,"arguments":input.to_string()}}]}),
            "tool_calls",
        )
    }
    #[test]
    fn prompt_config_explain_http_consumer_filters_writers_and_keeps_real_model() {
        let (endpoint, server) = crate::memos_openai_runtime::stream_http_tests::server(sse(
            json!({"role":"assistant","content":"Native configuration explanation."}),
            "stop",
        ));
        let mut context = http_context(endpoint);
        let output = render_assistance(
            &mut context,
            "Explain native hook settings without changing files",
            true,
        )
        .unwrap();
        let wire = server.join().unwrap();
        let body: Value = serde_json::from_str(wire.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(body["model"], "gpt-6.1-sol");
        let tools = body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|tool| tool["function"]["name"].as_str())
            .collect::<Vec<_>>();
        assert!(tools.contains(&"PromptProtocol"));
        for writer in [
            "Edit",
            "Write",
            "Bash",
            "PowerShell",
            "Agent",
            "CronCreate",
            "ConfigureSettings",
        ] {
            assert!(!tools.contains(&writer));
        }
        assert!(wire.contains("skill-claude-code-configuration-guide.md"));
        assert!(wire.contains("system-prompt-hooks-configuration.md"));
        assert!(!wire.contains("Native settings update workflow"));
        assert!(output.contains("Native configuration explanation"));
        assert!(!context.workspace_root.join(".poem/settings.json").exists());
    }
    #[test]
    fn prompt_config_assist_http_read_edit_and_native_reload_preserve_other_keys() {
        // This fixture seeds a real user allow rule for a change inside its own
        // workspace. Native permissions and file guards remain enabled.
        // language 是仅用户级字段：放进隔离的用户级设置；工作区文件只放工作区允许的键。
        let home = crate::test_env::IsolatedUserHome::new();
        std::fs::write(home.user_settings(), "{\"language\":\"en\"}").unwrap();
        let mut context = http_context(String::new());
        let path = context.workspace_root.join(".poem/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{\"model\":\"kept-model\",\"theme\":\"light\"}").unwrap();
        let (endpoint, server) = crate::memos_openai_runtime::stream_http_tests::server_sequence(
            vec![
                tool_sse("config-read", "Read", json!({"file_path":path})),
                tool_sse(
                    "config-edit",
                    "ConfigureSettings",
                    json!({"action":"set","key":"theme","value":"dark","source":"project"}),
                ),
                sse(
                    json!({"role":"assistant","content":"Requested project theme updated; no hook execution claimed."}),
                    "stop",
                ),
            ],
        );
        context.runtime_config.project.api.base_url = Some(endpoint);
        context.runtime_config.project.permissions.allow =
            vec!["Read".into(), "ConfigureSettings".into()];
        let output = render_assistance(
            &mut context,
            "Set project theme to dark and preserve the other settings",
            false,
        )
        .unwrap();
        let wire = server.join().unwrap();
        let actual: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let tool_results = wire
            .match_indices("\r\n\r\n")
            .filter_map(|(index, _)| {
                serde_json::Deserializer::from_str(&wire[index + 4..])
                    .into_iter::<Value>()
                    .next()
                    .and_then(Result::ok)
            })
            .flat_map(|body| body["messages"].as_array().cloned().unwrap_or_default())
            .filter(|message| message["role"] == "tool")
            .collect::<Vec<_>>();
        assert_eq!(
            actual["theme"], "dark",
            "Actual native tool results: {tool_results:?}"
        );
        assert_eq!(actual["model"], "kept-model");
        assert!(wire.contains("Native settings update workflow"));
        assert!(output.contains("Requested project theme updated"));
        assert!(output.contains("1 application settings commits"));
        assert_eq!(context.runtime_config.project.language, "en-US");
    }
    #[test]
    fn prompt_config_assist_reload_survives_model_failure_after_real_commit() {
        // language 是仅用户级字段：放进隔离的用户级设置；工作区文件只放工作区允许的键。
        let home = crate::test_env::IsolatedUserHome::new();
        std::fs::write(home.user_settings(), "{\"language\":\"en\"}").unwrap();
        let mut context = http_context(String::new());
        let path = context.workspace_root.join(".poem/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{\"model\":\"kept-model\",\"theme\":\"light\"}").unwrap();
        let (endpoint, server) =
            crate::memos_openai_runtime::stream_http_tests::server_status_sequence(vec![
                (
                    200,
                    tool_sse(
                        "config-edit",
                        "ConfigureSettings",
                        json!({"action":"set","key":"theme","value":"dark","source":"project"}),
                    ),
                ),
                (
                    400,
                    json!({"error":{"message":"fixture model response failed"}}).to_string(),
                ),
            ]);
        context.runtime_config.project.api.base_url = Some(endpoint);
        context.runtime_config.project.permissions.allow = vec!["ConfigureSettings".into()];
        let error = render_assistance(&mut context, "Set project theme to dark", false)
            .unwrap_err()
            .to_string();
        server.join().unwrap();
        let actual: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(actual["theme"], "dark");
        assert_eq!(context.runtime_config.project.language, "en-US");
        assert!(
            error.contains("1 application settings commits observed"),
            "{error}"
        );
        assert!(error.contains("configuration assistance failed"), "{error}");
    }
    #[test]
    fn prompt_config_schema_and_overlay_validation_use_native_parsers_without_dispatch() {
        assert!(schema_value(Some("permissions")).unwrap().is_object());
        assert!(schema_value(Some("definitelyUnknownSetting")).is_err());
        let valid = validate_overlay(&json!({"language":"zh"}));
        assert_eq!(valid["valid"], true);
        assert_eq!(valid["dispatch_allowed"], false);
        assert_eq!(
            validate_overlay(&json!({"api":{"temperature":99}}))["valid"],
            false
        );
        assert_eq!(
            validate_overlay(
                &json!({"hooks":{"PostToolUse":[{"hooks":[{"type":"command","command":"echo ok","timeout":0}]}]}})
            )["valid"],
            false
        );
    }
    #[test]
    fn prompt_config_facts_omit_values_and_preserve_real_paths_and_command_mode() {
        let mut context = CliContext::snapshot();
        context.runtime_config.project.api.api_key = Some("do-not-include-config-secret".into());
        let text = task_prompt(&context, "Explain hook configuration", true).unwrap();
        assert!(!text.contains("do-not-include-config-secret"));
        assert!(text.contains("explain_only"));
        assert!(
            text.contains(
                &serde_json::to_string(&poem_config::project_settings_file_path(
                    &context.workspace_root
                ))
                .unwrap()
            )
        );
        assert!(
            matches!(crate::parse_cli_args(["poem","config","assist","set","theme","dark"]).unwrap().command, crate::CliCommand::ConfigAssist { request, read_only:false } if request == "set theme dark")
        );
        assert!(
            matches!(crate::parse_cli_args(["poem","config","schema","permissions"]).unwrap().command, crate::CliCommand::ConfigSchema { key:Some(key) } if key == "permissions")
        );
        let explicit_user = context.workspace_root.join("specific-user-settings.json");
        context
            .runtime_config
            .settings_sources
            .push(poem_config::ResolvedSettingsSource::new(
                poem_config::ResolvedSettingSourceKind::UserSettings,
                context.runtime_config.project.clone(),
                Some(explicit_user.clone()),
            ));
        let facts = settings_path_facts(&context);
        assert_eq!(facts["user_settings"], json!(explicit_user));
        assert!(!facts.to_string().contains("do-not-include-config-secret"));
    }

    #[test]
    fn prompt_config_application_tool_keeps_write_and_source_guards() {
        use poem_tools::Tool;
        let call = |source: &str, key: &str| {
            poem_protocol::ToolUse::new(
                poem_protocol::ToolUseId::new("config-guard").unwrap(),
                "ConfigureSettings",
                json!({"action":"set","key":key,"value":"dark","source":source}).to_string(),
            )
            .unwrap()
        };
        let mut context = http_context(String::new());
        let root = context.workspace_root.clone();
        context.configuration_assistance_tools = true;
        context.allow_write = false;
        let tool = ConfigureSettingsTool::new(context.clone());
        assert!(!tool.is_read_only(&call("project", "theme")));
        assert!(tool.execute(&call("project", "theme")).is_err());
        context.allow_write = true;
        context.runtime_config.setting_source_filter =
            Some(vec![poem_config::SettingSource::Project]);
        let tool = ConfigureSettingsTool::new(context);
        assert!(
            tool.execute(&call("user", "theme"))
                .unwrap_err()
                .to_string()
                .contains("disabled")
        );
        assert!(tool.execute(&call("policy", "theme")).is_err());
        assert!(tool.execute(&call("project", "unknownNativeKey")).is_err());
        assert!(!root.join(".poem/settings.json").exists());
    }
}
