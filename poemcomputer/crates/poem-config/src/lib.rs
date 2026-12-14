//! PoemAI 配置读取与合并边界。
//!
//! 本 crate 实现 `.poemrc` 兼容解析、配置文件发现、环境变量覆盖、CLI 覆盖和脱敏摘要。
//! 它只读取配置文件，不写旧项目配置文件，也不修改用户数据。
//!
//! ## 模块概述
//!
//! - [`schema`] - 配置类型定义：ConfigError、ApiConfig、ProjectConfig 等
//! - [`loader`] - 配置加载器：文件发现、读取、认证凭据和多层合并
//! - [`validation`] - 配置校验：运行配置的结构和语义检查
//! - [`migrations`] - 配置版本迁移：版本检测和自动升级
//! - [`commands`] - 配置命令子系统：get、set、validate、schema
//! - [`secure_storage`] - 安全存储：跨平台 keychain 集成
//! - [`cache`] - 配置缓存：基于 cwd hash 的缓存，避免重复加载

pub mod api_profiles;
pub mod cache;
pub mod commands;
pub mod diagnostics;
pub mod internal_memory;
pub mod loader;
pub mod mcp_consent;
pub mod memory_scheduler;
pub mod memos_cube_config;
pub mod memos_defaults;
pub mod memos_graph_config;
pub mod memos_internet_config;
pub mod memos_llm;
pub mod memos_local_services;
pub mod memos_os_config;
pub mod memos_preference_config;
pub mod memos_rate_limit;
pub mod memos_reader_config;
pub mod memos_reranker_config;
pub mod memos_scheduler_auth;
pub mod memos_scheduler_config;
pub mod memos_user_config;
pub mod memos_vector_config;
pub mod migrations;
pub mod permission;
mod plugin_revision;
pub mod private_file;
pub mod runtime_preferences;
pub mod schema;
pub mod scope_registry;
pub mod secure_storage;
pub mod settings_patch;
pub mod validation;
pub mod workspace_trust;

// 向后兼容导出 —— 将 schema 中的类型提升到 crate 根
pub use schema::{
    ApiConfig, ConfigError, ConfigOverrides, CustomizationSurface, EnvConfig, McpOAuthConfig,
    McpServerConfig, MemoryConfig, PendingProjectMcpServer, PermissionsConfig, PluginConfig,
    ProactivityLevel, ProjectConfig, ResolvedConfig, ResolvedSettingSourceKind,
    ResolvedSettingsSource, SessionConfig, SettingSource, env_to_api_overlay,
};

// 向后兼容导出 —— 将 loader 中的函数提升到 crate 根
pub use loader::{
    default_user_home_dir, discover_legacy_settings_root, discover_project_config,
    discover_project_mcp_config, load_runtime_config, load_runtime_config_with_user_settings_path,
    local_settings_file_path, permission_config_fingerprint, project_settings_file_path,
    read_project_config_file, user_settings_file_path,
};

// 向后兼容导出 —— 将 validation 中的函数提升到 crate 根
pub use validation::validate_runtime_config;

// 向后兼容导出 —— 将 secure_storage 中的类型提升到 crate 根
pub use secure_storage::{MigrationResult, SERVICE_NAME, SecureStorage, StorageError, StorageKey};

// 向后兼容导出 —— 将 cache 中的类型提升到 crate 根
pub use cache::{ConfigCache, clear_global_cache, global_cache};
pub use permission::{
    PermissionPersistence, PermissionRuleSet, PermissionSettingsSource, PermissionSettingsTarget,
    permission_persistence_for_source,
};

#[cfg(test)]
mod tests {
    use super::{
        ApiConfig, ConfigOverrides, EnvConfig, MemoryConfig, ProjectConfig, ResolvedConfig,
        ResolvedSettingSourceKind, ResolvedSettingsSource, env_to_api_overlay,
    };

    /// 校验旧配置样本可以解析。
    #[test]
    fn legacy_sample_can_be_parsed() {
        let source = r#"{"language":"zh","api":{"format":"auto","model":"sonnet","maxTokens":8192,"timeout":300000}}"#;
        let config = ProjectConfig::parse_legacy_json_sample(source).unwrap();
        assert_eq!(config.language, "zh");
        assert_eq!(config.api.format, "auto");
        assert_eq!(config.api.max_tokens, Some(8192));
    }

    /// 校验缺少必需字段会失败。
    #[test]
    fn missing_required_field_fails() {
        assert!(ProjectConfig::parse_legacy_json_sample(r#"{"api":{"format":"auto"}}"#).is_err());
    }

    /// 校验配置摘要稳定。
    #[test]
    fn summary_is_stable() {
        let api = ApiConfig::new("auto").unwrap();
        let config = ProjectConfig::new("zh", api).unwrap();
        assert_eq!(
            config.render_summary(),
            "language=zh-CN;api.format=auto;api.model=<unset>"
        );
    }

    /// 校验 CLI 覆盖可以传递 API key。
    #[test]
    fn config_overrides_parses_api_key() {
        let overrides = ConfigOverrides::from_cli_args(
            ["poem", "--api-key", "sk-test-123", "--model", "sonnet"]
                .iter()
                .copied(),
        );
        assert_eq!(overrides.api_key.as_deref(), Some("sk-test-123"));
        assert_eq!(overrides.model.as_deref(), Some("sonnet"));
        let overlay = overrides.to_project_overlay();
        assert_eq!(overlay.api.api_key.as_deref(), Some("sk-test-123"));
    }

    /// 校验旧配置样本可以提取 apiKey 字段。
    #[test]
    fn legacy_sample_parses_api_key() {
        let source = r#"{"language":"zh","api":{"format":"auto"},"apiKey":"sk-abc","baseUrl":"https://api.example.com"}"#;
        let config = ProjectConfig::parse_legacy_json_sample(source).unwrap();
        assert_eq!(config.api.api_key.as_deref(), Some("sk-abc"));
        assert_eq!(
            config.api.base_url.as_deref(),
            Some("https://api.example.com")
        );
    }

    /// 校验旧配置样本可以提取 permissions.ask 字段。
    #[test]
    fn legacy_sample_parses_permissions_ask_rules() {
        let source = r#"{"language":"zh","api":{"format":"auto"},"permissions":{"allow":["Read(src/**)"],"deny":["Bash(rm:*)"],"ask":["Read(secrets/**)"]}}"#;
        let config = ProjectConfig::parse_legacy_json_sample(source).unwrap();
        assert_eq!(config.permissions.allow, vec!["Read(src/**)"]);
        assert_eq!(config.permissions.deny, vec!["Bash(rm:*)"]);
        assert_eq!(config.permissions.ask, vec!["Read(secrets/**)"]);
    }

    /// 校验旧 settings pluginConfigs 非敏感 options 按 TS 形状解析和合并。
    #[test]
    fn legacy_settings_parse_and_merge_plugin_configs_options_like_ts() {
        let base = ProjectConfig::parse_legacy_json_sample(
            r#"{
              "pluginConfigs": {
                "code-tools": {
                  "options": {
                    "endpoint": "base",
                    "baseOnly": "keep",
                    "count": 2,
                    "enabled": true,
                    "labels": ["a", "b"],
                    "ignoredObject": {"x": 1},
                    "ignoredArray": [1, "b"],
                    "ignoredNull": null
                  }
                }
              }
            }"#,
        )
        .unwrap();

        let options = &base.plugin_configs["code-tools"].options;
        assert_eq!(options["endpoint"], serde_json::json!("base"));
        assert_eq!(options["count"], serde_json::json!(2));
        assert_eq!(options["enabled"], serde_json::json!(true));
        assert_eq!(options["labels"], serde_json::json!(["a", "b"]));
        assert!(!options.contains_key("ignoredObject"));
        assert!(!options.contains_key("ignoredArray"));
        assert!(!options.contains_key("ignoredNull"));
        assert!(!base.legacy_extra.contains_key("pluginConfigs"));

        let overlay = ProjectConfig::parse_legacy_json_sample(
            r#"{
              "pluginConfigs": {
                "code-tools": {
                  "options": {
                    "endpoint": "overlay",
                    "overlayOnly": "add"
                  }
                }
              }
            }"#,
        )
        .unwrap();
        let merged = base.merge(&overlay);
        let merged_options = &merged.plugin_configs["code-tools"].options;
        assert_eq!(merged_options["endpoint"], serde_json::json!("overlay"));
        assert_eq!(merged_options["baseOnly"], serde_json::json!("keep"));
        assert_eq!(merged_options["overlayOnly"], serde_json::json!("add"));
    }

    /// 校验配置样本可以解析 provider、temperature、topP。
    #[test]
    fn legacy_sample_parses_all_api_fields() {
        let source = r#"{"language":"zh","api":{"format":"auto","provider":"anthropic","model":"claude-sonnet-4","temperature":0.7,"topP":0.9,"maxTokens":16384,"timeout":600000}}"#;
        let config = ProjectConfig::parse_legacy_json_sample(source).unwrap();
        assert_eq!(config.api.provider.as_deref(), Some("anthropic"));
        assert_eq!(config.api.model.as_deref(), Some("claude-sonnet-4"));
        assert!((config.api.temperature.unwrap() - 0.7).abs() < f64::EPSILON);
        assert!((config.api.top_p.unwrap() - 0.9).abs() < f64::EPSILON);
        assert_eq!(config.api.max_tokens, Some(16384));
        assert_eq!(config.api.timeout_ms, Some(600000));
    }

    /// 校验环境变量可以传递新字段。
    #[test]
    fn env_config_extracts_provider_and_sampling() {
        use super::EnvConfig;
        use std::collections::BTreeMap;
        let mut values = BTreeMap::new();
        values.insert("POEMAI_API_KEY".to_string(), "sk-test".to_string());
        values.insert("POEMAI_PROVIDER".to_string(), "deepseek".to_string());
        values.insert("POEMAI_TEMPERATURE".to_string(), "0.5".to_string());
        values.insert("POEMAI_TOP_P".to_string(), "0.8".to_string());
        let env = EnvConfig::from_map(&values);
        assert_eq!(env.provider.as_deref(), Some("deepseek"));
        assert!((env.temperature.unwrap() - 0.5).abs() < f64::EPSILON);
        assert!((env.top_p.unwrap() - 0.8).abs() < f64::EPSILON);
    }

    /// 校验 CLI 覆盖可以传递新字段。
    #[test]
    fn config_overrides_parses_new_fields() {
        let overrides = ConfigOverrides::from_cli_args(
            [
                "poem",
                "--provider",
                "openai",
                "--temperature",
                "0.3",
                "--top-p",
                "0.95",
            ]
            .iter()
            .copied(),
        );
        assert_eq!(overrides.provider.as_deref(), Some("openai"));
        assert!((overrides.temperature.unwrap() - 0.3).abs() < f64::EPSILON);
        assert!((overrides.top_p.unwrap() - 0.95).abs() < f64::EPSILON);
    }

    /// 校验 TS root commander 的权限工具和 add-dir flags 进入运行时配置覆盖层。
    #[test]
    fn config_overrides_parses_cli_tool_permission_and_add_dir_flags() {
        let overrides = ConfigOverrides::from_cli_args(
            [
                "poem",
                "--allowedTools",
                "Read(src/**),Bash(git status:*)",
                "Agent(worker,reviewer)",
                "--allowed-tools",
                "Glob",
                "Read(src/**)",
                "--disallowedTools",
                "Bash(rm:*) Edit(secret/**)",
                "--disallowed-tools",
                "WebFetch(domain:blocked.example.com)",
                "--add-dir",
                "D:/repo/extra",
                "../shared",
            ]
            .iter()
            .copied(),
        );

        assert_eq!(
            overrides.allowed_tools,
            vec![
                "Read(src/**)".to_string(),
                "Bash(git status:*)".to_string(),
                "Agent(worker,reviewer)".to_string(),
                "Glob".to_string(),
                "Read(src/**)".to_string(),
            ]
        );
        assert_eq!(
            overrides.disallowed_tools,
            vec![
                "Bash(rm:*)".to_string(),
                "Edit(secret/**)".to_string(),
                "WebFetch(domain:blocked.example.com)".to_string(),
            ]
        );
        assert_eq!(
            overrides.additional_directories,
            vec!["D:/repo/extra".to_string(), "../shared".to_string()]
        );

        let overlay = overrides.to_project_overlay();
        assert_eq!(overlay.permissions.allow, overrides.allowed_tools);
        assert_eq!(overlay.permissions.deny, overrides.disallowed_tools);
        assert_eq!(
            overlay.permissions.additional_directories,
            overrides.additional_directories
        );
    }

    /// 校验 CLI --mcp-config 按 TS root commander 语义接受 JSON 字符串和文件路径。
    #[test]
    fn config_overrides_parses_cli_mcp_config_json_and_file() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("poem-mcp-config-{nonce}.json"));
        std::fs::write(
            &path,
            r#"{"mcpServers":{"docs":{"type":"http","url":"https://docs.example/mcp"},"linear":{"type":"stdio","command":"node","args":["linear.js"]}}}"#,
        )
        .unwrap();

        let inline = r#"{"mcpServers":{"docs":{"type":"stdio","command":"old-docs"}}}"#;
        let path_arg = path.to_string_lossy().to_string();
        let overrides = ConfigOverrides::try_from_cli_args(
            [
                "poem",
                "--mcp-config",
                inline,
                path_arg.as_str(),
                "--strict-mcp-config",
            ]
            .iter()
            .copied(),
        )
        .unwrap();

        assert!(overrides.strict_mcp_config);
        let docs = overrides.mcp_servers.get("docs").unwrap();
        assert_eq!(docs.transport.as_deref(), Some("http"));
        assert_eq!(docs.url.as_deref(), Some("https://docs.example/mcp"));
        let linear = overrides.mcp_servers.get("linear").unwrap();
        assert_eq!(linear.command.as_deref(), Some("node"));
        assert_eq!(linear.args, vec!["linear.js"]);

        let _ = std::fs::remove_file(path);
    }

    /// 校验 --strict-mcp-config 忽略文件层 MCP，只保留 CLI 动态配置。
    #[test]
    fn strict_cli_mcp_config_replaces_file_mcp_servers() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("poem-strict-mcp-{nonce}"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join(".poemrc.json"),
            r#"{"language":"zh","api":{"format":"auto"},"mcpServers":{"fileOnly":{"type":"stdio","command":"node"}}}"#,
        )
        .unwrap();

        let overrides = ConfigOverrides::try_from_cli_args(
            [
                "poem",
                "--mcp-config",
                r#"{"mcpServers":{"cliOnly":{"type":"http","url":"https://cli.example/mcp"}}}"#,
                "--strict-mcp-config",
            ]
            .iter()
            .copied(),
        )
        .unwrap();
        let resolved = crate::loader::load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            overrides,
            None,
            None,
            None,
        )
        .unwrap();

        assert!(!resolved.project.mcp_servers.contains_key("fileOnly"));
        assert_eq!(
            resolved
                .project
                .mcp_servers
                .get("cliOnly")
                .and_then(|server| server.url.as_deref()),
            Some("https://cli.example/mcp")
        );

        let _ = std::fs::remove_dir_all(root);
    }

    /// 校验 TS --bare/POEM_CODE_SIMPLE 跳过自动发现 MCP，但保留显式 --mcp-config。
    #[test]
    fn simple_mode_skips_file_mcp_but_keeps_cli_mcp_like_ts_bare() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("poem-simple-mcp-{nonce}"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join(".poemrc.json"),
            r#"{"mcpServers":{"fileOnly":{"type":"stdio","command":"node"}}}"#,
        )
        .unwrap();

        let overrides = ConfigOverrides::try_from_cli_args(
            [
                "poem",
                "--mcp-config",
                r#"{"mcpServers":{"cliOnly":{"type":"http","url":"https://cli.example/mcp"}}}"#,
            ]
            .iter()
            .copied(),
        )
        .unwrap();
        let mut env_values = std::collections::BTreeMap::new();
        env_values.insert("POEM_CODE_SIMPLE".to_string(), "1".to_string());
        let resolved = crate::loader::load_runtime_config_inner(
            &root,
            None,
            EnvConfig::from_map(&env_values),
            overrides,
            None,
            None,
            None,
        )
        .unwrap();

        assert!(!resolved.project.mcp_servers.contains_key("fileOnly"));
        assert_eq!(
            resolved
                .project
                .mcp_servers
                .get("cliOnly")
                .and_then(|server| server.url.as_deref()),
            Some("https://cli.example/mcp")
        );

        let _ = std::fs::remove_dir_all(root);
    }

    /// 校验 TS --bare/POEM_CODE_SIMPLE 在没有显式 --mcp-config 时清空自动发现 MCP。
    #[test]
    fn simple_mode_skips_file_mcp_without_cli_mcp_like_ts_bare() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("poem-simple-mcp-empty-{nonce}"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join(".poemrc.json"),
            r#"{"mcpServers":{"fileOnly":{"type":"stdio","command":"node"}}}"#,
        )
        .unwrap();

        let mut env_values = std::collections::BTreeMap::new();
        env_values.insert("POEM_CODE_SIMPLE".to_string(), "1".to_string());
        let resolved = crate::loader::load_runtime_config_inner(
            &root,
            None,
            EnvConfig::from_map(&env_values),
            ConfigOverrides::default(),
            None,
            None,
            None,
        )
        .unwrap();

        assert!(resolved.project.mcp_servers.is_empty());

        let _ = std::fs::remove_dir_all(root);
    }

    /// 校验 TS root commander 的 --settings JSON 字符串作为 flagSettings 覆盖进入运行时配置。
    #[test]
    fn cli_settings_inline_json_overrides_project_settings_and_yields_to_cli_flags() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("poem-cli-settings-inline-{nonce}"));
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        std::fs::write(
            poem_dir.join("settings.json"),
            r#"{"model":"project-model","permissions":{"defaultMode":"plan","allow":["Read(src/**)"]}}"#,
        )
        .unwrap();

        let mut overrides = ConfigOverrides::try_from_cli_args(
            [
                "poem",
                "--settings",
                r#"{"model":"flag-model","permissions":{"defaultMode":"acceptEdits","deny":["Bash(rm:*)"]},"mcpServers":{"flag":{"type":"stdio","command":"node"}}}"#,
                "--model",
                "cli-model",
            ]
            .iter()
            .copied(),
        )
        .unwrap();
        // 项目级 settings 授予的 allow 规则只有在工作区被显式信任时才生效。
        overrides.trust_project_settings = Some(true);
        let resolved = crate::loader::load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            overrides,
            None,
            None,
            None,
        )
        .unwrap();

        assert_eq!(resolved.project.api.model.as_deref(), Some("cli-model"));
        assert_eq!(resolved.permission_mode, "acceptEdits");
        assert_eq!(resolved.project.permissions.allow, vec!["Read(src/**)"]);
        assert_eq!(resolved.project.permissions.deny, vec!["Bash(rm:*)"]);
        assert_eq!(
            resolved
                .project
                .mcp_servers
                .get("flag")
                .and_then(|server| server.command.as_deref()),
            Some("node")
        );
        assert_eq!(
            resolved
                .loaded_files
                .iter()
                .filter(|path| path.ends_with("settings.json"))
                .count(),
            1
        );

        let _ = std::fs::remove_dir_all(root);
    }

    /// 项目级 settings 授予的权限只有在工作区被显式信任时才生效。
    #[test]
    fn project_grants_require_explicit_workspace_trust() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("poem-project-trust-{nonce}"));
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        std::fs::write(
            poem_dir.join("settings.json"),
            r#"{"permissions":{"allow":["Bash(*)"],"deny":["Bash(rm:*)"]},"permissionMode":"bypassPermissions","runtimePreferences":{"environment":"wsl"}}"#,
        )
        .unwrap();

        let untrusted = crate::loader::load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            ConfigOverrides {
                trust_project_settings: Some(false),
                ..ConfigOverrides::default()
            },
            None,
            None,
            None,
        )
        .unwrap();
        assert!(untrusted.project.permissions.allow.is_empty());
        assert_eq!(untrusted.project.permissions.deny, vec!["Bash(rm:*)"]);
        assert_eq!(untrusted.project.permission_mode, "default");
        assert!(
            !untrusted
                .project
                .legacy_extra
                .contains_key("runtimePreferences")
        );

        let trusted = crate::loader::load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            ConfigOverrides {
                trust_project_settings: Some(true),
                ..ConfigOverrides::default()
            },
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(trusted.project.permissions.allow, vec!["Bash(*)"]);
        assert_eq!(trusted.project.permission_mode, "bypassPermissions");
        assert_eq!(
            trusted.project.legacy_extra["runtimePreferences"]["environment"],
            "wsl"
        );

        let _ = std::fs::remove_dir_all(root);
    }

    /// 校验 --settings 文件路径读取为显式 flagSettings source，并在 loaded_files 中保留路径。
    #[test]
    fn cli_settings_file_path_is_loaded_after_local_settings_like_ts_flag_settings() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("poem-cli-settings-file-{nonce}"));
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        std::fs::write(
            poem_dir.join("settings.local.json"),
            r#"{"model":"local-model","diffTool":"terminal"}"#,
        )
        .unwrap();
        let flag_settings_path = root.join("flag-settings.json");
        std::fs::write(
            &flag_settings_path,
            r#"{"model":"flag-file-model","diffTool":"auto","permissions":{"allow":["Glob"]}}"#,
        )
        .unwrap();
        let flag_settings_arg = flag_settings_path.to_string_lossy().to_string();

        let overrides = ConfigOverrides::try_from_cli_args(
            ["poem", "--settings", flag_settings_arg.as_str()]
                .iter()
                .copied(),
        )
        .unwrap();
        let resolved = crate::loader::load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            overrides,
            None,
            None,
            None,
        )
        .unwrap();

        assert_eq!(
            resolved.project.api.model.as_deref(),
            Some("flag-file-model")
        );
        assert_eq!(resolved.project.diff_tool, "auto");
        assert_eq!(resolved.project.permissions.allow, vec!["Glob"]);
        assert!(
            resolved
                .loaded_files
                .iter()
                .any(|path| path == &flag_settings_path)
        );
        assert_eq!(
            resolved
                .loaded_files
                .iter()
                .filter(|path| *path == &flag_settings_path)
                .count(),
            1
        );

        let _ = std::fs::remove_dir_all(root);
    }

    /// 校验 --settings 缺失文件不会被静默忽略。
    #[test]
    fn cli_settings_missing_file_fails_fast() {
        let missing = std::env::temp_dir().join("poem-settings-missing-never-exists.json");
        let missing_arg = missing.to_string_lossy().to_string();
        let error = ConfigOverrides::try_from_cli_args(
            ["poem", "--settings", missing_arg.as_str()].iter().copied(),
        )
        .unwrap_err();
        assert!(matches!(error, super::ConfigError::Io { .. }));
    }

    /// 校验 TS root commander 的 print/SDK I/O flags 进入 session 覆盖层。
    #[test]
    fn config_overrides_parses_root_io_format_flags_and_json_schema() {
        let overrides = ConfigOverrides::try_from_cli_args(
            [
                "poem",
                "--print",
                "--output-format",
                "stream-json",
                "--input-format=stream-json",
                "--json-schema",
                r#"{"type":"object","properties":{"name":{"type":"string"}},"required":["name"]}"#,
            ]
            .iter()
            .copied(),
        )
        .unwrap();

        assert_eq!(overrides.output_format.as_deref(), Some("stream-json"));
        assert_eq!(overrides.input_format.as_deref(), Some("stream-json"));
        assert_eq!(
            overrides
                .json_schema
                .as_ref()
                .and_then(|schema| schema.get("type"))
                .and_then(|value| value.as_str()),
            Some("object")
        );

        let overlay = overrides.to_project_overlay();
        assert_eq!(
            overlay.session.output_format.as_deref(),
            Some("stream-json")
        );
        assert_eq!(overlay.session.input_format.as_deref(), Some("stream-json"));
        assert!(overlay.session.json_schema.is_some());
    }

    /// 校验旧 settings 中的 session I/O 字段会被 CLI root flags 覆盖。
    #[test]
    fn cli_io_format_flags_override_settings_session_fields() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("poem-session-io-flags-{nonce}"));
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        std::fs::write(
            poem_dir.join("settings.json"),
            r#"{"outputFormat":"json","session":{"inputFormat":"text","jsonSchema":{"type":"object","properties":{"old":{"type":"boolean"}}}}}"#,
        )
        .unwrap();

        let overrides = ConfigOverrides::try_from_cli_args(
            [
                "poem",
                "--output-format=text",
                "--input-format",
                "stream-json",
                "--json-schema",
                "true",
            ]
            .iter()
            .copied(),
        )
        .unwrap();
        let resolved = crate::loader::load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            overrides,
            None,
            None,
            None,
        )
        .unwrap();

        assert_eq!(
            resolved.project.session.output_format.as_deref(),
            Some("text")
        );
        assert_eq!(
            resolved.project.session.input_format.as_deref(),
            Some("stream-json")
        );
        assert_eq!(
            resolved.project.session.json_schema,
            Some(serde_json::Value::Bool(true))
        );

        let _ = std::fs::remove_dir_all(root);
    }

    /// 校验 TS root commander 的 system prompt flags 进入 session 覆盖层。
    #[test]
    fn config_overrides_parses_root_system_prompt_flags() {
        let overrides = ConfigOverrides::try_from_cli_args(
            [
                "poem",
                "--system-prompt",
                "replace default prompt",
                "--append-system-prompt",
                "append extra prompt",
            ]
            .iter()
            .copied(),
        )
        .unwrap();

        assert_eq!(
            overrides.system_prompt.as_deref(),
            Some("replace default prompt")
        );
        assert_eq!(
            overrides.append_system_prompt.as_deref(),
            Some("append extra prompt")
        );

        let overlay = overrides.to_project_overlay();
        assert_eq!(
            overlay.session.system_prompt.as_deref(),
            Some("replace default prompt")
        );
        assert_eq!(
            overlay.session.append_system_prompt.as_deref(),
            Some("append extra prompt")
        );
    }

    /// 校验 root system prompt file flags 真实读取文件内容。
    #[test]
    fn config_overrides_reads_root_system_prompt_files() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("poem-system-prompt-files-{nonce}"));
        std::fs::create_dir_all(&root).unwrap();
        let system_path = root.join("system.md");
        let append_path = root.join("append.md");
        std::fs::write(&system_path, "file system prompt\n").unwrap();
        std::fs::write(&append_path, "file append prompt\n").unwrap();
        let system_arg = system_path.to_string_lossy().to_string();
        let append_arg = append_path.to_string_lossy().to_string();

        let overrides = ConfigOverrides::try_from_cli_args(
            [
                "poem",
                "--system-prompt-file",
                system_arg.as_str(),
                "--append-system-prompt-file",
                append_arg.as_str(),
            ]
            .iter()
            .copied(),
        )
        .unwrap();

        assert_eq!(
            overrides.system_prompt.as_deref(),
            Some("file system prompt\n")
        );
        assert_eq!(
            overrides.append_system_prompt.as_deref(),
            Some("file append prompt\n")
        );

        let _ = std::fs::remove_dir_all(root);
    }

    /// 校验 CLI system prompt 覆盖旧 settings 中的 session prompt 字段。
    #[test]
    fn cli_system_prompt_flags_override_settings_session_fields() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("poem-session-prompt-flags-{nonce}"));
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        std::fs::write(
            poem_dir.join("settings.json"),
            r#"{"session":{"systemPrompt":"settings system","appendSystemPrompt":"settings append"}}"#,
        )
        .unwrap();

        let overrides = ConfigOverrides::try_from_cli_args(
            [
                "poem",
                "--system-prompt",
                "cli system",
                "--append-system-prompt",
                "cli append",
            ]
            .iter()
            .copied(),
        )
        .unwrap();
        let resolved = crate::loader::load_runtime_config_inner(
            &root,
            None,
            EnvConfig::default(),
            overrides,
            None,
            None,
            None,
        )
        .unwrap();

        assert_eq!(
            resolved.project.session.system_prompt.as_deref(),
            Some("cli system")
        );
        assert_eq!(
            resolved.project.session.append_system_prompt.as_deref(),
            Some("cli append")
        );

        let _ = std::fs::remove_dir_all(root);
    }

    /// 校验互斥的 prompt text/file flags 不会被静默接受。
    #[test]
    fn cli_system_prompt_rejects_text_and_file_together() {
        let error = ConfigOverrides::try_from_cli_args(
            [
                "poem",
                "--system-prompt",
                "inline",
                "--system-prompt-file",
                "prompt.md",
            ]
            .iter()
            .copied(),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            super::ConfigError::InvalidField { field, .. } if field == "--system-prompt"
        ));
    }

    /// 校验 --json-schema 非 JSON schema 形状不会被静默接受。
    #[test]
    fn cli_json_schema_rejects_non_schema_values() {
        let error = ConfigOverrides::try_from_cli_args(
            ["poem", "--json-schema", r#""name""#].iter().copied(),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            super::ConfigError::InvalidField { field, .. } if field == "--json-schema"
        ));
    }

    /// 校验 merge 正确处理新字段。
    #[test]
    fn api_config_merge_preserves_new_fields() {
        let mut base = ApiConfig::new("auto").unwrap();
        base.provider = Some("base-provider".to_string());
        base.temperature = Some(0.5);
        let mut overlay = ApiConfig::new("auto").unwrap();
        overlay.format.clear();
        overlay.temperature = Some(0.8);
        let merged = base.merge(&overlay);
        assert_eq!(merged.provider.as_deref(), Some("base-provider"));
        assert!((merged.temperature.unwrap() - 0.8).abs() < f64::EPSILON);
    }

    /// 校验配置解析可以处理转义字符。
    #[test]
    fn legacy_sample_handles_escape_sequences() {
        let source = r#"{"language":"zh","api":{"format":"auto","model":"test\"model"}}"#;
        let config = ProjectConfig::parse_legacy_json_sample(source).unwrap();
        assert_eq!(config.api.model.as_deref(), Some("test\"model"));
    }

    /// 校验配置解析返回错误对于无效 JSON。
    #[test]
    fn parse_returns_error_for_invalid_json() {
        let source = r#"{"language": zh", "api": {"format": "auto"}}"#;
        assert!(ProjectConfig::parse_legacy_json_sample(source).is_err());
    }

    /// 校验配置解析返回错误对于缺失 language 字段。
    #[test]
    fn parse_returns_error_for_missing_language() {
        let source = r#"{"api":{"format":"auto"}}"#;
        assert!(ProjectConfig::parse_legacy_json_sample(source).is_err());
    }

    /// 校验配置解析返回错误对于缺失 format 字段。
    #[test]
    fn parse_returns_error_for_missing_format() {
        let source = r#"{"language":"zh"}}"#;
        assert!(ProjectConfig::parse_legacy_json_sample(source).is_err());
    }

    /// 校验配置解析可以处理嵌套 JSON。
    #[test]
    fn legacy_sample_handles_nested_json() {
        let source = r#"{"language":"zh","api":{"format":"auto","model":"sonnet"},"extra":{"nested":"value"}}"#;
        let config = ProjectConfig::parse_legacy_json_sample(source).unwrap();
        assert_eq!(config.language, "zh");
        assert_eq!(config.api.model.as_deref(), Some("sonnet"));
    }

    /// 校验配置解析可以处理默认值。
    #[test]
    fn legacy_sample_uses_defaults_for_optional_fields() {
        let source = r#"{"language":"zh","api":{"format":"auto"}}"#;
        let config = ProjectConfig::parse_legacy_json_sample(source).unwrap();
        assert_eq!(config.permission_mode, "ask");
        assert_eq!(config.ui_mode, "tui");
        assert_eq!(config.diff_tool, "auto");
    }

    /// 校验旧全局配置中的 diffTool 会被兼容解析。
    #[test]
    fn legacy_sample_parses_diff_tool() {
        let source = r#"{"language":"zh","api":{"format":"auto"},"diffTool":"terminal"}"#;
        let config = ProjectConfig::parse_legacy_json_sample(source).unwrap();
        assert_eq!(config.diff_tool, "terminal");
    }

    /// 校验旧配置顶层字段可以启用 team memory 并推导默认 team 根目录。
    #[test]
    fn legacy_sample_parses_team_memory_fields() {
        let source = r#"{"language":"zh","api":{"format":"auto"},"autoMemoryEnabled":true,"autoDreamEnabled":true,"autoMemoryDirectory":"D:/mem","teamMemoryEnabled":true,"assistant":true,"assistantName":"Helper","allowedChannelPlugins":[{"marketplace":"poemai-tools","plugin":"channels"}],"defaultView":"chat"}"#;
        let config = ProjectConfig::parse_legacy_json_sample(source).unwrap();
        assert_eq!(config.memory.auto_memory_enabled, Some(true));
        assert_eq!(config.memory.auto_dream_enabled, Some(true));
        assert_eq!(config.assistant, Some(true));
        assert_eq!(config.assistant_name.as_deref(), Some("Helper"));
        assert_eq!(
            config
                .allowed_channel_plugins
                .as_ref()
                .and_then(|items| items.first())
                .map(|entry| (entry.marketplace.as_str(), entry.plugin.as_str())),
            Some(("poemai-tools", "channels"))
        );
        assert_eq!(config.default_view.as_deref(), Some("chat"));
        assert_eq!(
            config
                .memory
                .resolve_team_memory_root(std::path::Path::new("D:/repo"))
                .unwrap(),
            std::path::PathBuf::from("D:/mem").join("team")
        );
    }

    /// 校验旧配置 memory 对象可以提供显式 team memory 根目录。
    #[test]
    fn legacy_sample_parses_nested_team_memory_directory() {
        let source = r#"{"language":"zh","api":{"format":"auto"},"memory":{"teamMemoryEnabled":true,"teamMemoryDirectory":"D:/team"}}"#;
        let config = ProjectConfig::parse_legacy_json_sample(source).unwrap();
        assert_eq!(
            config
                .memory
                .resolve_team_memory_root(std::path::Path::new("D:/repo"))
                .unwrap(),
            std::path::PathBuf::from("D:/team")
        );
    }

    /// 校验 assistant / channel allowlist / defaultView 会进入结构化配置而不是 legacy extra。
    #[test]
    fn legacy_sample_parses_kairos_and_channel_settings() {
        let source = r#"{"language":"zh","api":{"format":"auto"},"assistant":false,"assistantName":"Kai","allowedChannelPlugins":[{"marketplace":"poemai-tools","plugin":"channels"}],"defaultView":"transcript"}"#;
        let config = ProjectConfig::parse_legacy_json_sample(source).unwrap();
        assert_eq!(config.assistant, Some(false));
        assert_eq!(config.assistant_name.as_deref(), Some("Kai"));
        assert_eq!(config.default_view.as_deref(), Some("transcript"));
        assert!(config.allowed_channel_plugins.is_some());
        assert!(!config.legacy_extra.contains_key("assistant"));
        assert!(!config.legacy_extra.contains_key("assistantName"));
        assert!(!config.legacy_extra.contains_key("allowedChannelPlugins"));
        assert!(!config.legacy_extra.contains_key("defaultView"));
    }

    /// 校验 `.mcp.json` 项目 MCP 审批 settings 按 TS SettingsSchema 解析并合并。
    #[test]
    fn mcp_project_approval_settings_parse_and_merge_like_ts_settings() {
        let base = ProjectConfig::parse_legacy_json_sample(
            r#"{"enableAllProjectMcpServers":false,"disabledMcpjsonServers":["blocked"]}"#,
        )
        .unwrap();
        let overlay = ProjectConfig::parse_legacy_json_sample(
            r#"{"enableAllProjectMcpServers":true,"disabledMcpjsonServers":["denied"]}"#,
        )
        .unwrap();

        assert_eq!(base.enable_all_project_mcp_servers, Some(false));
        assert_eq!(base.disabled_mcpjson_servers, vec!["blocked"]);
        let merged = base.merge(&overlay);
        assert_eq!(merged.enable_all_project_mcp_servers, Some(true));
        assert_eq!(merged.disabled_mcpjson_servers, vec!["blocked", "denied"]);
        assert!(
            !merged
                .legacy_extra
                .contains_key("enableAllProjectMcpServers")
        );
        assert!(!merged.legacy_extra.contains_key("disabledMcpjsonServers"));
    }

    /// 校验旧 settings 兼容的 permissions.allow / permissions.deny 会被保留。
    #[test]
    fn legacy_sample_parses_permission_rules() {
        let source = r#"{
            "language":"zh",
            "api":{"format":"auto"},
            "permissions":{
                "allow":["WebFetch(domain:example.com)"],
                "deny":["WebFetch(domain:blocked.example.com)"]
            }
        }"#;
        let config = ProjectConfig::parse_legacy_json_sample(source).unwrap();
        assert_eq!(
            config.permissions.allow,
            vec!["WebFetch(domain:example.com)".to_string()]
        );
        assert_eq!(
            config.permissions.deny,
            vec!["WebFetch(domain:blocked.example.com)".to_string()]
        );
    }

    /// 校验旧 ProjectConfig 根级 allowedTools/disallowedTools 映射到权限规则。
    #[test]
    fn legacy_project_allowed_tools_map_to_permissions() {
        let source = r#"{
            "language":"zh",
            "api":{"format":"auto"},
            "allowedTools":"[\"Read(src/**)\",\"Bash(git status:*)\"]",
            "disallowedTools":["Bash(rm:*)"],
            "permissions":{
                "allowedTools":["Glob"],
                "deniedTools":["WebFetch(domain:blocked.example.com)"],
                "disallowedTools":["Edit(secret/**)"],
                "allow":["Read(src/**)","Glob"]
            }
        }"#;
        let config = ProjectConfig::parse_legacy_json_sample(source).unwrap();

        assert_eq!(
            config.permissions.allow,
            vec![
                "Read(src/**)".to_string(),
                "Bash(git status:*)".to_string(),
                "Read(src/**)".to_string(),
                "Glob".to_string(),
                "Glob".to_string(),
            ]
        );
        assert_eq!(
            config.permissions.deny,
            vec![
                "Bash(rm:*)".to_string(),
                "WebFetch(domain:blocked.example.com)".to_string(),
                "Edit(secret/**)".to_string(),
            ]
        );
    }

    /// 校验旧 `.poem/settings.json` 可以省略 language/api，并映射 permissions.defaultMode。
    #[test]
    fn legacy_settings_json_without_project_required_fields_parses() {
        let source = r#"{
            "permissions":{
                "allow":["Read(src/**)"],
                "additionalDirectories":["D:/repo/extra"],
                "defaultMode":"acceptEdits",
                "disableBypassPermissionsMode":"disable",
                "disableAutoMode":"disable"
            },
            "env":{"ANTHROPIC_AUTH_TOKEN":"token","EMPTY":""},
            "enabledPlugins":["official/git","local-tools"],
            "alwaysThinkingEnabled": true,
            "verbose": true,
            "preferredNotifChannel": "kitty",
            "editorMode": "vim",
            "teammateMode": "tmux",
            "theme": "dark-ansi",
            "voiceEnabled": true,
            "remoteControlAtStartup": true,
            "classifierPermissionsEnabled": true,
            "minSleepDurationMs": 100,
            "maxSleepDurationMs": -1,
            "taskCompleteNotifEnabled": true,
            "inputNeededNotifEnabled": false,
            "agentPushNotifEnabled": true,
            "autoCompactEnabled": false,
            "fileCheckpointingEnabled": true,
            "terminalProgressBarEnabled": false,
            "todoFeatureEnabled": true,
            "showTurnDuration": false,
            "skipWebFetchPreflight": true,
            "allowManagedPermissionRulesOnly": true,
            "hasCompletedOnboarding": true,
            "autoMemoryEnabled": true,
            "autoDreamEnabled": true
        }"#;
        let config = ProjectConfig::parse_legacy_json_sample(source).unwrap();
        assert_eq!(config.language, "");
        assert_eq!(config.api.format, "");
        assert_eq!(config.permissions.allow, vec!["Read(src/**)"]);
        assert_eq!(
            config.permissions.additional_directories,
            vec!["D:/repo/extra"]
        );
        assert_eq!(
            config
                .permissions
                .disable_bypass_permissions_mode
                .as_deref(),
            Some("disable")
        );
        assert_eq!(
            config.permissions.disable_auto_mode.as_deref(),
            Some("disable")
        );
        assert_eq!(config.disable_auto_mode.as_deref(), None);
        assert_eq!(
            config.env.get("ANTHROPIC_AUTH_TOKEN").map(String::as_str),
            Some("token")
        );
        assert_eq!(config.env.get("EMPTY").map(String::as_str), Some(""));
        assert_eq!(
            config.enabled_plugins,
            vec!["official/git".to_string(), "local-tools".to_string()]
        );
        assert_eq!(config.always_thinking_enabled, Some(true));
        assert_eq!(config.verbose, Some(true));
        assert_eq!(config.preferred_notif_channel.as_deref(), Some("kitty"));
        assert_eq!(config.editor_mode.as_deref(), Some("vim"));
        assert_eq!(config.teammate_mode.as_deref(), Some("tmux"));
        assert_eq!(config.theme.as_deref(), Some("dark-ansi"));
        assert_eq!(config.voice_enabled, Some(true));
        assert_eq!(config.remote_control_at_startup, Some(true));
        assert_eq!(config.classifier_permissions_enabled, Some(true));
        assert_eq!(config.min_sleep_duration_ms, Some(100));
        assert_eq!(config.max_sleep_duration_ms, Some(-1));
        assert_eq!(config.task_complete_notif_enabled, Some(true));
        assert_eq!(config.input_needed_notif_enabled, Some(false));
        assert_eq!(config.agent_push_notif_enabled, Some(true));
        assert_eq!(config.auto_compact_enabled, Some(false));
        assert_eq!(config.file_checkpointing_enabled, Some(true));
        assert_eq!(config.terminal_progress_bar_enabled, Some(false));
        assert_eq!(config.todo_feature_enabled, Some(true));
        assert_eq!(config.show_turn_duration, Some(false));
        assert_eq!(config.skip_web_fetch_preflight, Some(true));
        assert_eq!(config.allow_managed_permission_rules_only, Some(true));
        assert!(config.has_completed_onboarding);
        assert_eq!(config.permission_mode, "acceptEdits");
        assert_eq!(config.memory.auto_memory_enabled, Some(true));
        assert_eq!(config.memory.auto_dream_enabled, Some(true));
    }

    #[test]
    fn resolved_config_falls_back_when_default_permission_mode_is_disabled_like_ts() {
        let mut bypass = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        bypass.permission_mode = "bypassPermissions".to_string();
        bypass.permissions.disable_bypass_permissions_mode = Some("disable".to_string());
        let resolved = ResolvedConfig::new(bypass, Vec::new());
        assert_eq!(resolved.permission_mode, "default");
        assert_eq!(resolved.project.permission_mode, "bypassPermissions");

        let mut auto = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        auto.permission_mode = "auto".to_string();
        auto.permissions.disable_auto_mode = Some("disable".to_string());
        let resolved = ResolvedConfig::new(auto, Vec::new());
        assert_eq!(resolved.permission_mode, "default");
        assert_eq!(resolved.project.permission_mode, "auto");

        let mut top_level_auto = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        top_level_auto.permission_mode = "yolo".to_string();
        top_level_auto.disable_auto_mode = Some("disable".to_string());
        let resolved = ResolvedConfig::new(top_level_auto, Vec::new());
        assert_eq!(resolved.permission_mode, "default");
        assert_eq!(resolved.project.permission_mode, "yolo");
    }

    #[test]
    fn top_level_disable_auto_mode_is_structured_like_ts_settings() {
        let config = ProjectConfig::parse_legacy_json_sample(
            r#"{"permissions":{"defaultMode":"auto"},"disableAutoMode":"disable"}"#,
        )
        .unwrap();

        assert_eq!(config.disable_auto_mode.as_deref(), Some("disable"));
        assert_eq!(config.permissions.disable_auto_mode.as_deref(), None);
        assert!(!config.legacy_extra.contains_key("disableAutoMode"));

        let resolved = ResolvedConfig::new(config, Vec::new());
        assert_eq!(resolved.permission_mode, "default");
    }

    #[test]
    fn auto_mode_prompt_settings_are_structured_and_not_passthrough() {
        let config = ProjectConfig::parse_legacy_json_sample(
            r#"{
                "skipDangerousModePermissionPrompt": true,
                "skipAutoPermissionPrompt": true,
                "useAutoModeDuringPlan": false,
                "autoMode": {
                    "allow": ["Read"],
                    "soft_deny": ["Bash(git push:*)"],
                    "deny": ["Bash(rm:*)"],
                    "environment": ["repo is trusted"]
                }
            }"#,
        )
        .unwrap();

        assert_eq!(config.skip_dangerous_mode_permission_prompt, Some(true));
        assert_eq!(config.skip_auto_permission_prompt, Some(true));
        assert_eq!(config.use_auto_mode_during_plan, Some(false));
        let auto_mode = config.auto_mode.as_ref().unwrap();
        assert_eq!(auto_mode.allow, vec!["Read"]);
        assert_eq!(auto_mode.soft_deny, vec!["Bash(git push:*)"]);
        assert_eq!(auto_mode.deny, vec!["Bash(rm:*)"]);
        assert_eq!(auto_mode.environment, vec!["repo is trusted"]);
        assert!(
            !config
                .legacy_extra
                .contains_key("skipDangerousModePermissionPrompt")
        );
        assert!(!config.legacy_extra.contains_key("skipAutoPermissionPrompt"));
        assert!(!config.legacy_extra.contains_key("useAutoModeDuringPlan"));
        assert!(!config.legacy_extra.contains_key("autoMode"));
    }

    #[test]
    fn trusted_auto_mode_helpers_exclude_project_settings_like_ts() {
        let project = ProjectConfig::parse_legacy_json_sample(
            r#"{
                "skipDangerousModePermissionPrompt": true,
                "skipAutoPermissionPrompt": true,
                "useAutoModeDuringPlan": false,
                "autoMode": {"allow":["ProjectTool"],"deny":["ProjectDeny"]}
            }"#,
        )
        .unwrap();
        let local = ProjectConfig::parse_legacy_json_sample(
            r#"{
                "skipAutoPermissionPrompt": true,
                "autoMode": {"allow":["LocalTool"],"soft_deny":["LocalSoft"]}
            }"#,
        )
        .unwrap();
        let policy = ProjectConfig::parse_legacy_json_sample(
            r#"{
                "skipDangerousModePermissionPrompt": true,
                "useAutoModeDuringPlan": false,
                "autoMode": {"deny":["PolicyDeny"],"environment":["PolicyEnv"]}
            }"#,
        )
        .unwrap();
        let resolved = ResolvedConfig::new_with_sources(
            ProjectConfig::default(),
            Vec::new(),
            vec![
                ResolvedSettingsSource::new(
                    ResolvedSettingSourceKind::ProjectSettings,
                    project,
                    None,
                ),
                ResolvedSettingsSource::new(ResolvedSettingSourceKind::LocalSettings, local, None),
                ResolvedSettingsSource::new(
                    ResolvedSettingSourceKind::PolicySettings,
                    policy,
                    None,
                ),
            ],
        );

        assert!(resolved.has_skip_dangerous_mode_permission_prompt());
        assert!(resolved.has_auto_mode_opt_in());
        assert!(!resolved.use_auto_mode_during_plan());

        let normal = resolved.trusted_auto_mode_config(false).unwrap();
        assert_eq!(normal.allow, vec!["LocalTool"]);
        assert_eq!(normal.soft_deny, vec!["LocalSoft"]);
        assert_eq!(normal.deny, Vec::<String>::new());
        assert_eq!(normal.environment, vec!["PolicyEnv"]);

        let ant = resolved.trusted_auto_mode_config(true).unwrap();
        assert_eq!(ant.allow, vec!["LocalTool"]);
        assert_eq!(ant.soft_deny, vec!["LocalSoft", "PolicyDeny"]);
        assert_eq!(ant.deny, Vec::<String>::new());
    }

    /// 校验 TS SettingsSchema passthrough 的未知顶层字段不会在 Rust 解析中丢失。
    #[test]
    fn legacy_settings_json_preserves_passthrough_fields() {
        let source = r#"{
            "model":"sonnet",
            "cleanupPeriodDays": 7,
            "outputStyle": "concise",
            "advisorModel": "claude-opus-4-6",
            "fastMode": true,
            "fastModePerSessionOptIn": false,
            "agent": "code-reviewer",
            "minimumVersion": "1.2.3",
            "pluginTrustMessage": "Internal plugins are reviewed.",
            "apiKeyHelper": "/opt/poem/api-key-helper",
            "awsCredentialExport": "/opt/poem/aws-creds",
            "awsAuthRefresh": "aws sso login",
            "gcpAuthRefresh": "gcloud auth application-default login",
            "xaaIdp": {"issuer":"https://idp.example.com","clientId":"poem-client","callbackPort":39111},
            "preferredNotifChannel": "ghostty",
            "editorMode": "normal",
            "teammateMode": "auto",
            "theme": "auto",
            "voiceEnabled": false,
            "remoteControlAtStartup": true,
            "classifierPermissionsEnabled": false,
            "minSleepDurationMs": 500,
            "maxSleepDurationMs": 10000,
            "promptSuggestionEnabled": false,
            "showClearContextOnPlanAccept": true,
            "channelsEnabled": true,
            "prefersReducedMotion": true,
            "showThinkingSummaries": true,
            "disableAllHooks": true,
            "defaultShell": "powershell",
            "allowManagedHooksOnly": true,
            "allowedHttpHookUrls": ["https://hooks.example.com/*"],
            "httpHookAllowedEnvVars": ["TOKEN"],
            "respectGitignore": false,
            "includeCoAuthoredBy": false,
            "includeGitInstructions": false,
            "availableModels": ["opus", "sonnet-4"],
            "forceLoginMethod": "console",
            "spinnerTipsEnabled": false,
            "spinnerVerbs": {"mode":"append","verbs":["Polishing"]},
            "spinnerTipsOverride": {"excludeDefault": true, "tips": ["Use /config schema"]},
            "syntaxHighlightingDisabled": true,
            "terminalTitleFromRename": false,
            "forceLoginOrgUUID": "org-123",
            "otelHeadersHelper": "/usr/local/bin/otel-headers",
            "feedbackSurveyRate": 0.5,
            "companyAnnouncements": ["Deploy freeze"],
            "autoUpdatesChannel": "stable",
            "disableDeepLinkRegistration": "disable",
            "poemaiMdExcludes": ["**/legacy/POEMAI.md"],
            "assistant": true,
            "assistantName": "Kai",
            "allowedChannelPlugins": [{"marketplace":"poemai-tools","plugin":"channels"}],
            "defaultView": "transcript",
            "enableAllProjectMcpServers": true,
            "disabledMcpjsonServers": ["blocked"],
            "allowedMcpServers": [{"serverName":"safe"},{"serverCommand":["node","server.js"]},{"serverUrl":"https://*.example.com/*"}],
            "deniedMcpServers": [{"serverName":"blocked"}],
            "allowManagedMcpServersOnly": true,
            "taskCompleteNotifEnabled": true,
            "inputNeededNotifEnabled": true,
            "agentPushNotifEnabled": false,
            "hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"echo ok"}]}]},
            "statusLine":{"type":"command","command":"poem-status","padding":1},
            "modelOverrides":{"poem-sonnet":"provider-sonnet"}
        }"#;
        let config = ProjectConfig::parse_legacy_json_sample(source).unwrap();

        assert_eq!(config.api.model.as_deref(), Some("sonnet"));
        assert_eq!(config.cleanup_period_days, Some(7));
        assert_eq!(config.output_style.as_deref(), Some("concise"));
        assert_eq!(config.advisor_model.as_deref(), Some("claude-opus-4-6"));
        assert_eq!(config.fast_mode, Some(true));
        assert_eq!(config.fast_mode_per_session_opt_in, Some(false));
        assert_eq!(config.agent.as_deref(), Some("code-reviewer"));
        assert_eq!(config.minimum_version.as_deref(), Some("1.2.3"));
        assert_eq!(
            config.plugin_trust_message.as_deref(),
            Some("Internal plugins are reviewed.")
        );
        assert_eq!(
            config.api_key_helper.as_deref(),
            Some("/opt/poem/api-key-helper")
        );
        assert_eq!(
            config.aws_credential_export.as_deref(),
            Some("/opt/poem/aws-creds")
        );
        assert_eq!(config.aws_auth_refresh.as_deref(), Some("aws sso login"));
        assert_eq!(
            config.gcp_auth_refresh.as_deref(),
            Some("gcloud auth application-default login")
        );
        let xaa_idp = config.xaa_idp.as_ref().unwrap();
        assert_eq!(xaa_idp.issuer, "https://idp.example.com");
        assert_eq!(xaa_idp.client_id, "poem-client");
        assert_eq!(xaa_idp.callback_port, Some(39111));
        assert_eq!(config.preferred_notif_channel.as_deref(), Some("ghostty"));
        assert_eq!(config.editor_mode.as_deref(), Some("normal"));
        assert_eq!(config.teammate_mode.as_deref(), Some("auto"));
        assert_eq!(config.theme.as_deref(), Some("auto"));
        assert_eq!(config.voice_enabled, Some(false));
        assert_eq!(config.remote_control_at_startup, Some(true));
        assert_eq!(config.classifier_permissions_enabled, Some(false));
        assert_eq!(config.min_sleep_duration_ms, Some(500));
        assert_eq!(config.max_sleep_duration_ms, Some(10000));
        assert_eq!(config.prompt_suggestion_enabled, Some(false));
        assert_eq!(config.show_clear_context_on_plan_accept, Some(true));
        assert_eq!(config.channels_enabled, Some(true));
        assert_eq!(config.prefers_reduced_motion, Some(true));
        assert_eq!(config.show_thinking_summaries, Some(true));
        assert_eq!(config.disable_all_hooks, Some(true));
        assert_eq!(config.default_shell.as_deref(), Some("powershell"));
        assert_eq!(config.allow_managed_hooks_only, Some(true));
        assert_eq!(
            config.allowed_http_hook_urls,
            vec!["https://hooks.example.com/*"]
        );
        assert_eq!(config.http_hook_allowed_env_vars, vec!["TOKEN"]);
        assert_eq!(config.respect_gitignore, Some(false));
        assert_eq!(config.include_co_authored_by, Some(false));
        assert_eq!(config.include_git_instructions, Some(false));
        assert_eq!(
            config.available_models,
            Some(vec!["opus".to_string(), "sonnet-4".to_string()])
        );
        assert_eq!(
            config
                .model_overrides
                .get("poem-sonnet")
                .map(String::as_str),
            Some("provider-sonnet")
        );
        assert_eq!(config.force_login_method.as_deref(), Some("console"));
        assert_eq!(config.spinner_tips_enabled, Some(false));
        assert_eq!(config.spinner_verbs.as_ref().unwrap().mode, "append");
        assert_eq!(
            config.spinner_verbs.as_ref().unwrap().verbs,
            vec!["Polishing"]
        );
        assert_eq!(
            config
                .spinner_tips_override
                .as_ref()
                .unwrap()
                .exclude_default,
            Some(true)
        );
        assert_eq!(
            config.spinner_tips_override.as_ref().unwrap().tips,
            vec!["Use /config schema"]
        );
        assert_eq!(config.syntax_highlighting_disabled, Some(true));
        assert_eq!(config.terminal_title_from_rename, Some(false));
        assert_eq!(config.force_login_org_uuid.as_deref(), Some("org-123"));
        assert_eq!(
            config.otel_headers_helper.as_deref(),
            Some("/usr/local/bin/otel-headers")
        );
        assert_eq!(config.feedback_survey_rate, Some(0.5));
        assert_eq!(config.company_announcements, vec!["Deploy freeze"]);
        assert_eq!(config.auto_updates_channel.as_deref(), Some("stable"));
        assert_eq!(
            config.disable_deep_link_registration.as_deref(),
            Some("disable")
        );
        assert_eq!(config.poemai_md_excludes, vec!["**/legacy/POEMAI.md"]);
        assert_eq!(config.assistant, Some(true));
        assert_eq!(config.assistant_name.as_deref(), Some("Kai"));
        assert!(config.allowed_channel_plugins.is_some());
        assert_eq!(config.default_view.as_deref(), Some("transcript"));
        assert_eq!(config.enable_all_project_mcp_servers, Some(true));
        assert_eq!(config.disabled_mcpjson_servers, vec!["blocked"]);
        assert_eq!(config.allowed_mcp_servers.len(), 3);
        assert_eq!(config.denied_mcp_servers.len(), 1);
        assert_eq!(config.allow_managed_mcp_servers_only, Some(true));
        assert_eq!(config.task_complete_notif_enabled, Some(true));
        assert_eq!(config.input_needed_notif_enabled, Some(true));
        assert_eq!(config.agent_push_notif_enabled, Some(false));
        assert!(!config.legacy_extra.contains_key("hooks"));
        assert!(!config.legacy_extra.contains_key("statusLine"));
        assert!(!config.legacy_extra.contains_key("modelOverrides"));
        assert!(!config.legacy_extra.contains_key("env"));
        assert!(!config.legacy_extra.contains_key("model"));
        assert!(!config.legacy_extra.contains_key("cleanupPeriodDays"));
        assert!(!config.legacy_extra.contains_key("outputStyle"));
        assert!(!config.legacy_extra.contains_key("advisorModel"));
        assert!(!config.legacy_extra.contains_key("fastMode"));
        assert!(!config.legacy_extra.contains_key("fastModePerSessionOptIn"));
        assert!(!config.legacy_extra.contains_key("agent"));
        assert!(!config.legacy_extra.contains_key("minimumVersion"));
        assert!(!config.legacy_extra.contains_key("pluginTrustMessage"));
        assert!(!config.legacy_extra.contains_key("apiKeyHelper"));
        assert!(!config.legacy_extra.contains_key("awsCredentialExport"));
        assert!(!config.legacy_extra.contains_key("awsAuthRefresh"));
        assert!(!config.legacy_extra.contains_key("gcpAuthRefresh"));
        assert!(!config.legacy_extra.contains_key("xaaIdp"));
        assert!(!config.legacy_extra.contains_key("sandbox"));
        assert!(!config.legacy_extra.contains_key("preferredNotifChannel"));
        assert!(!config.legacy_extra.contains_key("editorMode"));
        assert!(!config.legacy_extra.contains_key("teammateMode"));
        assert!(!config.legacy_extra.contains_key("theme"));
        assert!(!config.legacy_extra.contains_key("voiceEnabled"));
        assert!(!config.legacy_extra.contains_key("remoteControlAtStartup"));
        assert!(
            !config
                .legacy_extra
                .contains_key("classifierPermissionsEnabled")
        );
        assert!(!config.legacy_extra.contains_key("minSleepDurationMs"));
        assert!(!config.legacy_extra.contains_key("maxSleepDurationMs"));
        assert!(!config.legacy_extra.contains_key("promptSuggestionEnabled"));
        assert!(
            !config
                .legacy_extra
                .contains_key("showClearContextOnPlanAccept")
        );
        assert!(!config.legacy_extra.contains_key("channelsEnabled"));
        assert!(!config.legacy_extra.contains_key("prefersReducedMotion"));
        assert!(!config.legacy_extra.contains_key("showThinkingSummaries"));
        assert!(!config.legacy_extra.contains_key("disableAllHooks"));
        assert!(!config.legacy_extra.contains_key("defaultShell"));
        assert!(!config.legacy_extra.contains_key("allowManagedHooksOnly"));
        assert!(!config.legacy_extra.contains_key("allowedHttpHookUrls"));
        assert!(!config.legacy_extra.contains_key("httpHookAllowedEnvVars"));
        assert!(!config.legacy_extra.contains_key("respectGitignore"));
        assert!(!config.legacy_extra.contains_key("includeCoAuthoredBy"));
        assert!(!config.legacy_extra.contains_key("includeGitInstructions"));
        assert!(!config.legacy_extra.contains_key("availableModels"));
        assert!(!config.legacy_extra.contains_key("modelOverrides"));
        assert!(!config.legacy_extra.contains_key("forceLoginMethod"));
        assert!(!config.legacy_extra.contains_key("spinnerTipsEnabled"));
        assert!(!config.legacy_extra.contains_key("spinnerVerbs"));
        assert!(!config.legacy_extra.contains_key("spinnerTipsOverride"));
        assert!(
            !config
                .legacy_extra
                .contains_key("syntaxHighlightingDisabled")
        );
        assert!(!config.legacy_extra.contains_key("terminalTitleFromRename"));
        assert!(!config.legacy_extra.contains_key("forceLoginOrgUUID"));
        assert!(!config.legacy_extra.contains_key("otelHeadersHelper"));
        assert!(!config.legacy_extra.contains_key("feedbackSurveyRate"));
        assert!(!config.legacy_extra.contains_key("companyAnnouncements"));
        assert!(!config.legacy_extra.contains_key("autoUpdatesChannel"));
        assert!(
            !config
                .legacy_extra
                .contains_key("disableDeepLinkRegistration")
        );
        assert!(!config.legacy_extra.contains_key("poemaiMdExcludes"));
        assert!(!config.legacy_extra.contains_key("assistant"));
        assert!(!config.legacy_extra.contains_key("assistantName"));
        assert!(!config.legacy_extra.contains_key("allowedChannelPlugins"));
        assert!(!config.legacy_extra.contains_key("defaultView"));
        assert!(
            !config
                .legacy_extra
                .contains_key("enableAllProjectMcpServers")
        );
        assert!(!config.legacy_extra.contains_key("disabledMcpjsonServers"));
        assert!(!config.legacy_extra.contains_key("allowedMcpServers"));
        assert!(!config.legacy_extra.contains_key("deniedMcpServers"));
        assert!(
            !config
                .legacy_extra
                .contains_key("allowManagedMcpServersOnly")
        );
        assert!(!config.legacy_extra.contains_key("taskCompleteNotifEnabled"));
        assert!(!config.legacy_extra.contains_key("inputNeededNotifEnabled"));
        assert!(!config.legacy_extra.contains_key("agentPushNotifEnabled"));
        assert!(
            !config
                .legacy_extra
                .contains_key("allowManagedPermissionRulesOnly")
        );
    }

    /// 校验 cleanupPeriodDays 按 TS SettingsSchema 解析并参与 source 覆盖。
    #[test]
    fn cleanup_period_days_parses_and_merges_like_ts_settings() {
        let base = ProjectConfig::parse_legacy_json_sample(r#"{"cleanupPeriodDays":30}"#).unwrap();
        let overlay =
            ProjectConfig::parse_legacy_json_sample(r#"{"cleanupPeriodDays":0}"#).unwrap();
        let invalid_negative =
            ProjectConfig::parse_legacy_json_sample(r#"{"cleanupPeriodDays":-1}"#).unwrap();
        let invalid_float =
            ProjectConfig::parse_legacy_json_sample(r#"{"cleanupPeriodDays":1.5}"#).unwrap();

        assert_eq!(base.cleanup_period_days, Some(30));
        assert_eq!(overlay.cleanup_period_days, Some(0));
        assert_eq!(base.merge(&overlay).cleanup_period_days, Some(0));
        assert_eq!(invalid_negative.cleanup_period_days, None);
        assert_eq!(invalid_float.cleanup_period_days, None);
    }

    #[test]
    fn sandbox_parses_and_merges_like_ts_settings() {
        let base = ProjectConfig::parse_legacy_json_sample(
            r#"{"sandbox":{"enabled":true,"enabledPlatforms":["macos"],"network":{"allowedDomains":["api.poem.ai"]},"custom":{"keep":true}}}"#,
        )
        .unwrap();
        let overlay = ProjectConfig::parse_legacy_json_sample(
            r#"{"sandbox":{"network":{"allowManagedDomainsOnly":true},"filesystem":{"allowWrite":["tmp"]}}}"#,
        )
        .unwrap();
        let invalid =
            ProjectConfig::parse_legacy_json_sample(r#"{"sandbox":{"enabled":"true"}}"#).unwrap();

        assert!(base.sandbox.is_some());
        assert!(overlay.sandbox.is_some());
        assert!(invalid.sandbox.is_none());
        assert!(!base.legacy_extra.contains_key("sandbox"));
        assert!(!overlay.legacy_extra.contains_key("sandbox"));

        let merged = base.merge(&overlay);
        let sandbox = merged.sandbox.as_ref().unwrap();
        assert_eq!(sandbox["enabled"], true);
        assert_eq!(sandbox["enabledPlatforms"], serde_json::json!(["macos"]));
        assert_eq!(
            sandbox["network"]["allowedDomains"],
            serde_json::json!(["api.poem.ai"])
        );
        assert_eq!(sandbox["network"]["allowManagedDomainsOnly"], true);
        assert_eq!(
            sandbox["filesystem"]["allowWrite"],
            serde_json::json!(["tmp"])
        );
        assert_eq!(sandbox["custom"]["keep"], true);
    }

    /// 校验 allowManagedMcpServersOnly 按 TS SettingsSchema 解析并参与 source 覆盖。
    #[test]
    fn allow_managed_mcp_servers_only_parses_and_merges_like_ts_settings() {
        let base =
            ProjectConfig::parse_legacy_json_sample(r#"{"allowManagedMcpServersOnly":false}"#)
                .unwrap();
        let overlay =
            ProjectConfig::parse_legacy_json_sample(r#"{"allowManagedMcpServersOnly":true}"#)
                .unwrap();

        assert_eq!(base.allow_managed_mcp_servers_only, Some(false));
        assert_eq!(overlay.allow_managed_mcp_servers_only, Some(true));
        let merged = base.merge(&overlay);
        assert_eq!(merged.allow_managed_mcp_servers_only, Some(true));
        assert!(
            !merged
                .legacy_extra
                .contains_key("allowManagedMcpServersOnly")
        );
    }

    /// 校验 allowedMcpServers / deniedMcpServers 按 TS 三选一条目结构解析并追加合并。
    #[test]
    fn mcp_policy_entries_parse_and_merge_like_ts_settings() {
        let base = ProjectConfig::parse_legacy_json_sample(
            r#"{"allowedMcpServers":[{"serverName":"safe"},{"serverCommand":["node","server.js"]}],"deniedMcpServers":[{"serverName":"blocked"}]}"#,
        )
        .unwrap();
        let overlay = ProjectConfig::parse_legacy_json_sample(
            r#"{"allowedMcpServers":[{"serverUrl":"https://*.example.com/*"},{"serverName":"safe"}],"deniedMcpServers":[{"serverCommand":["python","bad.py"]}]}"#,
        )
        .unwrap();
        let invalid = ProjectConfig::parse_legacy_json_sample(
            r#"{"allowedMcpServers":[{"serverName":"bad name"},{"serverName":"safe","serverUrl":"https://example.com"},{"serverCommand":[]},{"serverUrl":"https://ok.example"}]}"#,
        )
        .unwrap();

        assert_eq!(base.allowed_mcp_servers.len(), 2);
        assert_eq!(base.denied_mcp_servers.len(), 1);
        assert_eq!(invalid.allowed_mcp_servers.len(), 1);
        let merged = base.merge(&overlay);
        assert_eq!(merged.allowed_mcp_servers.len(), 3);
        assert_eq!(merged.denied_mcp_servers.len(), 2);
        assert!(!merged.legacy_extra.contains_key("allowedMcpServers"));
        assert!(!merged.legacy_extra.contains_key("deniedMcpServers"));
    }

    /// 校验 hooks 相关 SettingsSchema 字段解析并按 source 合并。
    #[test]
    fn hooks_settings_parse_and_merge_like_ts_settings() {
        let base = ProjectConfig::parse_legacy_json_sample(
            r#"{"disableAllHooks":false,"defaultShell":"bash","allowManagedHooksOnly":false,"allowedHttpHookUrls":["https://hooks.example.com/*"],"httpHookAllowedEnvVars":["TOKEN"]}"#,
        )
        .unwrap();
        let overlay = ProjectConfig::parse_legacy_json_sample(
            r#"{"disableAllHooks":true,"defaultShell":"powershell","allowManagedHooksOnly":true,"allowedHttpHookUrls":["https://audit.example.com/*","https://hooks.example.com/*"],"httpHookAllowedEnvVars":["AUDIT_TOKEN"]}"#,
        )
        .unwrap();
        let invalid_shell =
            ProjectConfig::parse_legacy_json_sample(r#"{"defaultShell":"cmd"}"#).unwrap();

        assert_eq!(base.disable_all_hooks, Some(false));
        assert_eq!(base.default_shell.as_deref(), Some("bash"));
        assert_eq!(base.allow_managed_hooks_only, Some(false));
        assert_eq!(invalid_shell.default_shell, None);
        let merged = base.merge(&overlay);
        assert_eq!(merged.disable_all_hooks, Some(true));
        assert_eq!(merged.default_shell.as_deref(), Some("powershell"));
        assert_eq!(merged.allow_managed_hooks_only, Some(true));
        assert_eq!(
            merged.allowed_http_hook_urls,
            vec!["https://hooks.example.com/*", "https://audit.example.com/*"]
        );
        assert_eq!(
            merged.http_hook_allowed_env_vars,
            vec!["TOKEN", "AUDIT_TOKEN"]
        );
        assert!(!merged.legacy_extra.contains_key("disableAllHooks"));
        assert!(!merged.legacy_extra.contains_key("defaultShell"));
        assert!(!merged.legacy_extra.contains_key("allowManagedHooksOnly"));
        assert!(!merged.legacy_extra.contains_key("allowedHttpHookUrls"));
        assert!(!merged.legacy_extra.contains_key("httpHookAllowedEnvVars"));
    }

    /// 校验 statusLine SettingsSchema 对象字段解析并按 source 覆盖。
    #[test]
    fn status_line_settings_parse_and_merge_like_ts_settings() {
        let base = ProjectConfig::parse_legacy_json_sample(
            r#"{"statusLine":{"type":"command","command":"echo base","padding":1}}"#,
        )
        .unwrap();
        let overlay = ProjectConfig::parse_legacy_json_sample(
            r#"{"statusLine":{"type":"command","command":"echo overlay"}}"#,
        )
        .unwrap();
        let invalid_kind = ProjectConfig::parse_legacy_json_sample(
            r#"{"statusLine":{"type":"shell","command":"echo bad"}}"#,
        )
        .unwrap();
        let invalid_command = ProjectConfig::parse_legacy_json_sample(
            r#"{"statusLine":{"type":"command","command":""}}"#,
        )
        .unwrap();

        let base_status_line = base.status_line.as_ref().unwrap();
        assert_eq!(base_status_line.kind, "command");
        assert_eq!(base_status_line.command, "echo base");
        assert_eq!(base_status_line.padding, Some(1));
        assert_eq!(invalid_kind.status_line, None);
        assert_eq!(invalid_command.status_line, None);

        let merged = base.merge(&overlay);
        let merged_status_line = merged.status_line.as_ref().unwrap();
        assert_eq!(merged_status_line.kind, "command");
        assert_eq!(merged_status_line.command, "echo overlay");
        assert_eq!(merged_status_line.padding, None);
        assert!(!merged.legacy_extra.contains_key("statusLine"));
    }

    /// 校验 fileSuggestion SettingsSchema 对象字段解析并按 source 覆盖。
    #[test]
    fn file_suggestion_settings_parse_and_merge_like_ts_settings() {
        let base = ProjectConfig::parse_legacy_json_sample(
            r#"{"fileSuggestion":{"type":"command","command":"fd --type f"}}"#,
        )
        .unwrap();
        let overlay = ProjectConfig::parse_legacy_json_sample(
            r#"{"fileSuggestion":{"type":"command","command":"rg --files"}}"#,
        )
        .unwrap();
        let invalid_kind = ProjectConfig::parse_legacy_json_sample(
            r#"{"fileSuggestion":{"type":"shell","command":"echo bad"}}"#,
        )
        .unwrap();
        let invalid_command = ProjectConfig::parse_legacy_json_sample(
            r#"{"fileSuggestion":{"type":"command","command":""}}"#,
        )
        .unwrap();

        let base_file_suggestion = base.file_suggestion.as_ref().unwrap();
        assert_eq!(base_file_suggestion.kind, "command");
        assert_eq!(base_file_suggestion.command, "fd --type f");
        assert_eq!(invalid_kind.file_suggestion, None);
        assert_eq!(invalid_command.file_suggestion, None);

        let merged = base.merge(&overlay);
        let merged_file_suggestion = merged.file_suggestion.as_ref().unwrap();
        assert_eq!(merged_file_suggestion.kind, "command");
        assert_eq!(merged_file_suggestion.command, "rg --files");
        assert!(!merged.legacy_extra.contains_key("fileSuggestion"));
    }

    /// 校验 UI/Git/login 相关 SettingsSchema 顶层字段解析并按 source 合并。
    #[test]
    fn ui_git_login_settings_parse_and_merge_like_ts_settings() {
        let base = ProjectConfig::parse_legacy_json_sample(
            r#"{"respectGitignore":true,"attribution":{"commit":"Base commit","pr":""},"includeCoAuthoredBy":true,"includeGitInstructions":true,"availableModels":["opus","sonnet"],"modelOverrides":{"poem-sonnet":"provider-sonnet","poem-opus":"provider-opus-base"},"apiKeyHelper":"/opt/poem/api-key","awsCredentialExport":"/opt/poem/aws-creds","awsAuthRefresh":"aws sso login","gcpAuthRefresh":"gcloud auth application-default login","xaaIdp":{"issuer":"https://idp.example.com","clientId":"poem-client","callbackPort":39111},"forceLoginMethod":"poemaiai","spinnerTipsEnabled":true,"syntaxHighlightingDisabled":false,"terminalTitleFromRename":true,"effortLevel":"medium"}"#,
        )
        .unwrap();
        let overlay = ProjectConfig::parse_legacy_json_sample(
            r#"{"respectGitignore":false,"attribution":{"commit":"Overlay commit"},"includeCoAuthoredBy":false,"includeGitInstructions":false,"availableModels":["haiku","opus"],"modelOverrides":{"poem-opus":"provider-opus-overlay","poem-haiku":"provider-haiku"},"apiKeyHelper":"/usr/local/bin/poem-api-key","awsCredentialExport":"/usr/local/bin/poem-aws-creds","awsAuthRefresh":"aws sso login --profile poem","gcpAuthRefresh":"gcloud auth application-default login --quiet","xaaIdp":{"issuer":"https://idp2.example.com","clientId":"poem-client-2"},"forceLoginMethod":"console","spinnerTipsEnabled":false,"syntaxHighlightingDisabled":true,"terminalTitleFromRename":false,"effortLevel":"max"}"#,
        )
        .unwrap();
        let invalid = ProjectConfig::parse_legacy_json_sample(
            r#"{"forceLoginMethod":"github","effortLevel":"extreme","modelOverrides":{"poem-bad":1},"apiKeyHelper":1,"awsCredentialExport":false,"awsAuthRefresh":[],"gcpAuthRefresh":{},"xaaIdp":{"issuer":"not-url","clientId":"","callbackPort":0}}"#,
        )
        .unwrap();

        assert_eq!(base.respect_gitignore, Some(true));
        assert_eq!(
            base.attribution.as_ref().unwrap().commit.as_deref(),
            Some("Base commit")
        );
        assert_eq!(base.attribution.as_ref().unwrap().pr.as_deref(), Some(""));
        assert_eq!(base.include_co_authored_by, Some(true));
        assert_eq!(base.include_git_instructions, Some(true));
        assert_eq!(
            base.available_models,
            Some(vec!["opus".to_string(), "sonnet".to_string()])
        );
        assert_eq!(
            base.model_overrides.get("poem-sonnet").map(String::as_str),
            Some("provider-sonnet")
        );
        assert_eq!(base.api_key_helper.as_deref(), Some("/opt/poem/api-key"));
        assert_eq!(
            base.aws_credential_export.as_deref(),
            Some("/opt/poem/aws-creds")
        );
        assert_eq!(base.aws_auth_refresh.as_deref(), Some("aws sso login"));
        assert_eq!(
            base.gcp_auth_refresh.as_deref(),
            Some("gcloud auth application-default login")
        );
        let base_xaa_idp = base.xaa_idp.as_ref().unwrap();
        assert_eq!(base_xaa_idp.issuer, "https://idp.example.com");
        assert_eq!(base_xaa_idp.client_id, "poem-client");
        assert_eq!(base_xaa_idp.callback_port, Some(39111));
        assert_eq!(base.force_login_method.as_deref(), Some("poemaiai"));
        assert_eq!(base.spinner_tips_enabled, Some(true));
        assert_eq!(base.syntax_highlighting_disabled, Some(false));
        assert_eq!(base.terminal_title_from_rename, Some(true));
        assert_eq!(base.effort_level.as_deref(), Some("medium"));
        assert_eq!(invalid.force_login_method, None);
        assert_eq!(invalid.effort_level, None);
        assert!(invalid.model_overrides.is_empty());
        assert_eq!(invalid.api_key_helper, None);
        assert_eq!(invalid.aws_credential_export, None);
        assert_eq!(invalid.aws_auth_refresh, None);
        assert_eq!(invalid.gcp_auth_refresh, None);
        assert_eq!(invalid.xaa_idp, None);

        let merged = base.merge(&overlay);
        assert_eq!(merged.respect_gitignore, Some(false));
        assert_eq!(
            merged.attribution.as_ref().unwrap().commit.as_deref(),
            Some("Overlay commit")
        );
        assert_eq!(merged.attribution.as_ref().unwrap().pr, None);
        assert_eq!(merged.include_co_authored_by, Some(false));
        assert_eq!(merged.include_git_instructions, Some(false));
        assert_eq!(
            merged.available_models,
            Some(vec![
                "opus".to_string(),
                "sonnet".to_string(),
                "haiku".to_string()
            ])
        );
        assert_eq!(
            merged
                .model_overrides
                .get("poem-sonnet")
                .map(String::as_str),
            Some("provider-sonnet")
        );
        assert_eq!(
            merged.model_overrides.get("poem-opus").map(String::as_str),
            Some("provider-opus-overlay")
        );
        assert_eq!(
            merged.model_overrides.get("poem-haiku").map(String::as_str),
            Some("provider-haiku")
        );
        assert_eq!(
            merged.api_key_helper.as_deref(),
            Some("/usr/local/bin/poem-api-key")
        );
        assert_eq!(
            merged.aws_credential_export.as_deref(),
            Some("/usr/local/bin/poem-aws-creds")
        );
        assert_eq!(
            merged.aws_auth_refresh.as_deref(),
            Some("aws sso login --profile poem")
        );
        assert_eq!(
            merged.gcp_auth_refresh.as_deref(),
            Some("gcloud auth application-default login --quiet")
        );
        let merged_xaa_idp = merged.xaa_idp.as_ref().unwrap();
        assert_eq!(merged_xaa_idp.issuer, "https://idp2.example.com");
        assert_eq!(merged_xaa_idp.client_id, "poem-client-2");
        assert_eq!(merged_xaa_idp.callback_port, None);
        assert_eq!(merged.force_login_method.as_deref(), Some("console"));
        assert_eq!(merged.spinner_tips_enabled, Some(false));
        assert_eq!(merged.syntax_highlighting_disabled, Some(true));
        assert_eq!(merged.terminal_title_from_rename, Some(false));
        assert_eq!(merged.effort_level.as_deref(), Some("max"));
        assert!(!merged.legacy_extra.contains_key("respectGitignore"));
        assert!(!merged.legacy_extra.contains_key("attribution"));
        assert!(!merged.legacy_extra.contains_key("includeCoAuthoredBy"));
        assert!(!merged.legacy_extra.contains_key("includeGitInstructions"));
        assert!(!merged.legacy_extra.contains_key("availableModels"));
        assert!(!merged.legacy_extra.contains_key("modelOverrides"));
        assert!(!merged.legacy_extra.contains_key("apiKeyHelper"));
        assert!(!merged.legacy_extra.contains_key("awsCredentialExport"));
        assert!(!merged.legacy_extra.contains_key("awsAuthRefresh"));
        assert!(!merged.legacy_extra.contains_key("gcpAuthRefresh"));
        assert!(!merged.legacy_extra.contains_key("xaaIdp"));
        assert!(!merged.legacy_extra.contains_key("forceLoginMethod"));
        assert!(!merged.legacy_extra.contains_key("spinnerTipsEnabled"));
        assert!(
            !merged
                .legacy_extra
                .contains_key("syntaxHighlightingDisabled")
        );
        assert!(!merged.legacy_extra.contains_key("terminalTitleFromRename"));
        assert!(!merged.legacy_extra.contains_key("effortLevel"));
    }

    /// 校验 spinner verbs/tips override SettingsSchema 对象字段解析并按 source 覆盖。
    #[test]
    fn spinner_customization_settings_parse_and_merge_like_ts_settings() {
        let base = ProjectConfig::parse_legacy_json_sample(
            r#"{"spinnerVerbs":{"mode":"append","verbs":["Polishing"]},"spinnerTipsOverride":{"tips":["Base tip"]}}"#,
        )
        .unwrap();
        let overlay = ProjectConfig::parse_legacy_json_sample(
            r#"{"spinnerVerbs":{"mode":"replace","verbs":["Reviewing","Testing"]},"spinnerTipsOverride":{"excludeDefault":true,"tips":["Overlay tip"]}}"#,
        )
        .unwrap();
        let invalid = ProjectConfig::parse_legacy_json_sample(
            r#"{"spinnerVerbs":{"mode":"merge","verbs":["Bad"]},"spinnerTipsOverride":{"excludeDefault":"yes","tips":[1]}}"#,
        )
        .unwrap();

        assert_eq!(base.spinner_verbs.as_ref().unwrap().mode, "append");
        assert_eq!(
            base.spinner_verbs.as_ref().unwrap().verbs,
            vec!["Polishing"]
        );
        assert_eq!(
            base.spinner_tips_override.as_ref().unwrap().exclude_default,
            None
        );
        assert_eq!(
            base.spinner_tips_override.as_ref().unwrap().tips,
            vec!["Base tip"]
        );
        assert_eq!(invalid.spinner_verbs, None);
        assert_eq!(
            invalid
                .spinner_tips_override
                .as_ref()
                .unwrap()
                .exclude_default,
            None
        );
        assert!(
            invalid
                .spinner_tips_override
                .as_ref()
                .unwrap()
                .tips
                .is_empty()
        );

        let merged = base.merge(&overlay);
        assert_eq!(merged.spinner_verbs.as_ref().unwrap().mode, "replace");
        assert_eq!(
            merged.spinner_verbs.as_ref().unwrap().verbs,
            vec!["Reviewing", "Testing"]
        );
        assert_eq!(
            merged
                .spinner_tips_override
                .as_ref()
                .unwrap()
                .exclude_default,
            Some(true)
        );
        assert_eq!(
            merged.spinner_tips_override.as_ref().unwrap().tips,
            vec!["Overlay tip"]
        );
        assert!(!merged.legacy_extra.contains_key("spinnerVerbs"));
        assert!(!merged.legacy_extra.contains_key("spinnerTipsOverride"));
    }

    /// 校验 release/login/survey/POEMAI.md exclude 相关简单 SettingsSchema 字段解析并合并。
    #[test]
    fn release_login_survey_settings_parse_and_merge_like_ts_settings() {
        let base = ProjectConfig::parse_legacy_json_sample(
            r#"{"forceLoginOrgUUID":"org-base","otelHeadersHelper":"/bin/base","feedbackSurveyRate":0,"companyAnnouncements":["A"],"autoUpdatesChannel":"latest","disableDeepLinkRegistration":"disable","poemaiMdExcludes":["**/a/POEMAI.md"]}"#,
        )
        .unwrap();
        let overlay = ProjectConfig::parse_legacy_json_sample(
            r#"{"forceLoginOrgUUID":"org-overlay","otelHeadersHelper":"/bin/overlay","feedbackSurveyRate":1,"companyAnnouncements":["B","A"],"autoUpdatesChannel":"stable","disableDeepLinkRegistration":"disable","poemaiMdExcludes":["**/b/POEMAI.md","**/a/POEMAI.md"]}"#,
        )
        .unwrap();
        let invalid = ProjectConfig::parse_legacy_json_sample(
            r#"{"feedbackSurveyRate":1.5,"autoUpdatesChannel":"beta","disableDeepLinkRegistration":"enable"}"#,
        )
        .unwrap();

        assert_eq!(base.force_login_org_uuid.as_deref(), Some("org-base"));
        assert_eq!(base.otel_headers_helper.as_deref(), Some("/bin/base"));
        assert_eq!(base.feedback_survey_rate, Some(0.0));
        assert_eq!(base.company_announcements, vec!["A"]);
        assert_eq!(base.auto_updates_channel.as_deref(), Some("latest"));
        assert_eq!(
            base.disable_deep_link_registration.as_deref(),
            Some("disable")
        );
        assert_eq!(base.poemai_md_excludes, vec!["**/a/POEMAI.md"]);
        assert_eq!(invalid.feedback_survey_rate, None);
        assert_eq!(invalid.auto_updates_channel, None);
        assert_eq!(invalid.disable_deep_link_registration, None);

        let merged = base.merge(&overlay);
        assert_eq!(merged.force_login_org_uuid.as_deref(), Some("org-overlay"));
        assert_eq!(merged.otel_headers_helper.as_deref(), Some("/bin/overlay"));
        assert_eq!(merged.feedback_survey_rate, Some(1.0));
        assert_eq!(merged.company_announcements, vec!["A", "B"]);
        assert_eq!(merged.auto_updates_channel.as_deref(), Some("stable"));
        assert_eq!(
            merged.poemai_md_excludes,
            vec!["**/a/POEMAI.md", "**/b/POEMAI.md"]
        );
        assert!(!merged.legacy_extra.contains_key("forceLoginOrgUUID"));
        assert!(!merged.legacy_extra.contains_key("otelHeadersHelper"));
        assert!(!merged.legacy_extra.contains_key("feedbackSurveyRate"));
        assert!(!merged.legacy_extra.contains_key("companyAnnouncements"));
        assert!(!merged.legacy_extra.contains_key("autoUpdatesChannel"));
        assert!(
            !merged
                .legacy_extra
                .contains_key("disableDeepLinkRegistration")
        );
        assert!(!merged.legacy_extra.contains_key("poemaiMdExcludes"));
    }

    #[test]
    fn proactivity_settings_are_typed_and_merge_without_changing_permissions() {
        use crate::ProactivityLevel;
        let mut base = ProjectConfig::parse_legacy_json_sample(r#"{"proactivity":"low"}"#).unwrap();
        for (label, expected) in [
            ("low", ProactivityLevel::Low),
            ("medium", ProactivityLevel::Medium),
            ("high", ProactivityLevel::High),
        ] {
            let overlay =
                ProjectConfig::parse_legacy_json_sample(&format!(r#"{{"proactivity":"{label}"}}"#))
                    .unwrap();
            assert_eq!(overlay.proactivity, Some(expected));
            assert!(!overlay.legacy_extra.contains_key("proactivity"));
            let merged = base.merge(&overlay);
            assert_eq!(merged.proactivity, Some(expected));
            assert_eq!(serde_json::to_value(expected).unwrap(), label);
            assert_eq!(merged.permissions, base.permissions);
            base = merged;
        }
        for source in [r#"{}"#, r#"{"proactivity":null}"#] {
            let overlay = ProjectConfig::parse_legacy_json_sample(source).unwrap();
            assert_eq!(overlay.proactivity, None);
            assert_eq!(
                base.merge(&overlay).proactivity,
                Some(ProactivityLevel::High)
            );
        }
        for source in [r#"{"proactivity":"extreme"}"#, r#"{"proactivity":true}"#] {
            assert!(ProjectConfig::parse_legacy_json_sample(source).is_err());
        }
    }

    /// 校验 output/advisor/fast/agent/plugin trust 简单 SettingsSchema 字段解析并覆盖合并。
    #[test]
    fn output_advisor_fast_agent_policy_settings_parse_and_merge_like_ts_settings() {
        let base = ProjectConfig::parse_legacy_json_sample(
            r#"{"outputStyle":"base","advisorModel":"claude-sonnet-4-6","fastMode":false,"fastModePerSessionOptIn":false,"agent":"base-agent","minimumVersion":"1.0.0","pluginTrustMessage":"Base trust"}"#,
        )
        .unwrap();
        let overlay = ProjectConfig::parse_legacy_json_sample(
            r#"{"outputStyle":"overlay","advisorModel":"claude-opus-4-6","fastMode":true,"fastModePerSessionOptIn":true,"agent":"overlay-agent","minimumVersion":"2.0.0","pluginTrustMessage":"Managed trust"}"#,
        )
        .unwrap();
        let invalid = ProjectConfig::parse_legacy_json_sample(
            r#"{"outputStyle":"","advisorModel":"","fastMode":"true","fastModePerSessionOptIn":"false","agent":"","minimumVersion":"","pluginTrustMessage":""}"#,
        )
        .unwrap();

        assert_eq!(base.output_style.as_deref(), Some("base"));
        assert_eq!(base.advisor_model.as_deref(), Some("claude-sonnet-4-6"));
        assert_eq!(base.fast_mode, Some(false));
        assert_eq!(base.fast_mode_per_session_opt_in, Some(false));
        assert_eq!(base.agent.as_deref(), Some("base-agent"));
        assert_eq!(base.minimum_version.as_deref(), Some("1.0.0"));
        assert_eq!(base.plugin_trust_message.as_deref(), Some("Base trust"));
        assert_eq!(invalid.output_style, None);
        assert_eq!(invalid.advisor_model, None);
        assert_eq!(invalid.fast_mode, None);
        assert_eq!(invalid.fast_mode_per_session_opt_in, None);
        assert_eq!(invalid.agent, None);
        assert_eq!(invalid.minimum_version, None);
        assert_eq!(invalid.plugin_trust_message, None);

        let merged = base.merge(&overlay);
        assert_eq!(merged.output_style.as_deref(), Some("overlay"));
        assert_eq!(merged.advisor_model.as_deref(), Some("claude-opus-4-6"));
        assert_eq!(merged.fast_mode, Some(true));
        assert_eq!(merged.fast_mode_per_session_opt_in, Some(true));
        assert_eq!(merged.agent.as_deref(), Some("overlay-agent"));
        assert_eq!(merged.minimum_version.as_deref(), Some("2.0.0"));
        assert_eq!(
            merged.plugin_trust_message.as_deref(),
            Some("Managed trust")
        );
        assert!(!merged.legacy_extra.contains_key("outputStyle"));
        assert!(!merged.legacy_extra.contains_key("advisorModel"));
        assert!(!merged.legacy_extra.contains_key("fastMode"));
        assert!(!merged.legacy_extra.contains_key("fastModePerSessionOptIn"));
        assert!(!merged.legacy_extra.contains_key("agent"));
        assert!(!merged.legacy_extra.contains_key("minimumVersion"));
        assert!(!merged.legacy_extra.contains_key("pluginTrustMessage"));
    }

    /// 校验 remote.defaultEnvironmentId 按 TS 嵌套 SettingsSchema 解析并覆盖合并。
    #[test]
    fn remote_default_environment_id_parse_and_merge_like_ts_settings() {
        let base = ProjectConfig::parse_legacy_json_sample(
            r#"{"remote":{"defaultEnvironmentId":"base-env","keep":"base"}}"#,
        )
        .unwrap();
        let overlay = ProjectConfig::parse_legacy_json_sample(
            r#"{"remote":{"defaultEnvironmentId":"overlay-env","other":"overlay"}}"#,
        )
        .unwrap();
        let invalid = ProjectConfig::parse_legacy_json_sample(
            r#"{"remote":{"defaultEnvironmentId":"","keep":"value"}}"#,
        )
        .unwrap();

        assert_eq!(
            base.remote_default_environment_id.as_deref(),
            Some("base-env")
        );
        assert_eq!(
            base.legacy_extra["remote"]["defaultEnvironmentId"],
            serde_json::json!("base-env")
        );
        assert_eq!(
            base.legacy_extra["remote"]["keep"],
            serde_json::json!("base")
        );
        assert_eq!(invalid.remote_default_environment_id, None);
        assert_eq!(
            invalid.legacy_extra["remote"]["keep"],
            serde_json::json!("value")
        );

        let merged = base.merge(&overlay);
        assert_eq!(
            merged.remote_default_environment_id.as_deref(),
            Some("overlay-env")
        );
        assert_eq!(
            merged.legacy_extra["remote"]["defaultEnvironmentId"],
            serde_json::json!("overlay-env")
        );
        assert_eq!(
            merged.legacy_extra["remote"]["keep"],
            serde_json::json!("base")
        );
        assert_eq!(
            merged.legacy_extra["remote"]["other"],
            serde_json::json!("overlay")
        );
    }

    /// 校验 worktree SettingsSchema 嵌套数组字段解析并按 source 追加去重合并。
    #[test]
    fn worktree_settings_parse_and_merge_like_ts_settings() {
        let base = ProjectConfig::parse_legacy_json_sample(
            r#"{"worktree":{"symlinkDirectories":["node_modules","target"],"sparsePaths":["src","docs"],"keep":"base"}}"#,
        )
        .unwrap();
        let overlay = ProjectConfig::parse_legacy_json_sample(
            r#"{"worktree":{"symlinkDirectories":["target","dist"],"sparsePaths":["docs","crates"],"other":"overlay"}}"#,
        )
        .unwrap();
        let invalid = ProjectConfig::parse_legacy_json_sample(
            r#"{"worktree":{"symlinkDirectories":[1,"ok"],"sparsePaths":"src","keep":"value"}}"#,
        )
        .unwrap();

        assert_eq!(
            base.worktree_symlink_directories,
            vec!["node_modules", "target"]
        );
        assert_eq!(base.worktree_sparse_paths, vec!["src", "docs"]);
        assert_eq!(
            base.legacy_extra["worktree"]["keep"],
            serde_json::json!("base")
        );
        assert_eq!(invalid.worktree_symlink_directories, vec!["ok"]);
        assert!(invalid.worktree_sparse_paths.is_empty());
        assert_eq!(
            invalid.legacy_extra["worktree"]["keep"],
            serde_json::json!("value")
        );

        let merged = base.merge(&overlay);
        assert_eq!(
            merged.worktree_symlink_directories,
            vec!["node_modules", "target", "dist"]
        );
        assert_eq!(merged.worktree_sparse_paths, vec!["src", "docs", "crates"]);
        assert_eq!(
            merged.legacy_extra["worktree"]["symlinkDirectories"],
            serde_json::json!(["node_modules", "target", "dist"])
        );
        assert_eq!(
            merged.legacy_extra["worktree"]["sparsePaths"],
            serde_json::json!(["src", "docs", "crates"])
        );
        assert_eq!(
            merged.legacy_extra["worktree"]["keep"],
            serde_json::json!("base")
        );
        assert_eq!(
            merged.legacy_extra["worktree"]["other"],
            serde_json::json!("overlay")
        );
    }

    /// 校验 proactive/KAIROS sleep duration settings 按 TS numeric bounds 解析。
    #[test]
    fn sleep_duration_settings_parse_and_merge_like_ts_settings() {
        let base = ProjectConfig::parse_legacy_json_sample(
            r#"{"minSleepDurationMs":100,"maxSleepDurationMs":5000}"#,
        )
        .unwrap();
        let overlay = ProjectConfig::parse_legacy_json_sample(
            r#"{"minSleepDurationMs":0,"maxSleepDurationMs":-1}"#,
        )
        .unwrap();
        let invalid = ProjectConfig::parse_legacy_json_sample(
            r#"{"minSleepDurationMs":-1,"maxSleepDurationMs":-2}"#,
        )
        .unwrap();

        assert_eq!(base.min_sleep_duration_ms, Some(100));
        assert_eq!(base.max_sleep_duration_ms, Some(5000));
        assert_eq!(overlay.min_sleep_duration_ms, Some(0));
        assert_eq!(overlay.max_sleep_duration_ms, Some(-1));
        let merged = base.merge(&overlay);
        assert_eq!(merged.min_sleep_duration_ms, Some(0));
        assert_eq!(merged.max_sleep_duration_ms, Some(-1));
        assert_eq!(invalid.min_sleep_duration_ms, None);
        assert_eq!(invalid.max_sleep_duration_ms, None);
    }

    /// 校验 TS SettingsSchema 的简单 boolean 字段解析并按 source 覆盖。
    #[test]
    fn miscellaneous_settings_booleans_parse_and_merge_like_ts_settings() {
        let base = ProjectConfig::parse_legacy_json_sample(
            r#"{"promptSuggestionEnabled":true,"showClearContextOnPlanAccept":false,"channelsEnabled":false,"prefersReducedMotion":false,"showThinkingSummaries":false}"#,
        )
        .unwrap();
        let overlay = ProjectConfig::parse_legacy_json_sample(
            r#"{"promptSuggestionEnabled":false,"showClearContextOnPlanAccept":true,"channelsEnabled":true,"prefersReducedMotion":true,"showThinkingSummaries":true}"#,
        )
        .unwrap();

        assert_eq!(base.prompt_suggestion_enabled, Some(true));
        assert_eq!(base.show_clear_context_on_plan_accept, Some(false));
        assert_eq!(base.channels_enabled, Some(false));
        assert_eq!(base.prefers_reduced_motion, Some(false));
        assert_eq!(base.show_thinking_summaries, Some(false));
        let merged = base.merge(&overlay);
        assert_eq!(merged.prompt_suggestion_enabled, Some(false));
        assert_eq!(merged.show_clear_context_on_plan_accept, Some(true));
        assert_eq!(merged.channels_enabled, Some(true));
        assert_eq!(merged.prefers_reduced_motion, Some(true));
        assert_eq!(merged.show_thinking_summaries, Some(true));
    }

    /// 校验新版 TS `enabledPlugins` 对象形状不会被当成无效数组丢弃。
    #[test]
    fn legacy_settings_json_parses_enabled_plugins_object_shape() {
        let source = r#"{
            "enabledPlugins":{
                "formatter@poemai-tools": true,
                "disabled@poemai-tools": false,
                "pack@market":["one","two"]
            }
        }"#;
        let config = ProjectConfig::parse_legacy_json_sample(source).unwrap();

        assert_eq!(
            config.enabled_plugins,
            vec![
                "formatter@poemai-tools".to_string(),
                "pack@market".to_string()
            ]
        );
    }

    /// 校验 TS `sshConfigs` 数组对象字段解析，并按 id 覆盖合并高优先级 source。
    #[test]
    fn ssh_configs_settings_parse_and_merge_like_ts_settings() {
        let base = ProjectConfig::parse_legacy_json_sample(
            r#"{"sshConfigs":[{"id":"prod","name":"Production","sshHost":"deploy@example.com","sshPort":2222,"sshIdentityFile":"~/.ssh/prod","startDirectory":"~/app"},{"id":"dev","name":"Dev","sshHost":"devbox"}]}"#,
        )
        .unwrap();
        let overlay = ProjectConfig::parse_legacy_json_sample(
            r#"{"sshConfigs":[{"id":"prod","name":"Production Managed","sshHost":"prod.internal","sshPort":22},{"id":"stage","name":"Stage","sshHost":"stagebox"}]}"#,
        )
        .unwrap();
        let invalid = ProjectConfig::parse_legacy_json_sample(
            r#"{"sshConfigs":[{"id":"","name":"Bad","sshHost":"host"},{"id":"missing-host","name":"Missing Host"},{"id":"ok","name":"Ok","sshHost":"ok-host"}]}"#,
        )
        .unwrap();

        assert_eq!(base.ssh_configs.len(), 2);
        assert_eq!(base.ssh_configs[0].id, "prod");
        assert_eq!(base.ssh_configs[0].ssh_host, "deploy@example.com");
        assert_eq!(base.ssh_configs[0].ssh_port, Some(2222));
        assert_eq!(
            base.ssh_configs[0].ssh_identity_file.as_deref(),
            Some("~/.ssh/prod")
        );
        assert_eq!(
            base.ssh_configs[0].start_directory.as_deref(),
            Some("~/app")
        );
        assert_eq!(invalid.ssh_configs.len(), 1);
        assert_eq!(invalid.ssh_configs[0].id, "ok");

        let merged = base.merge(&overlay);
        assert_eq!(merged.ssh_configs.len(), 3);
        assert_eq!(merged.ssh_configs[0].id, "prod");
        assert_eq!(merged.ssh_configs[0].name, "Production Managed");
        assert_eq!(merged.ssh_configs[0].ssh_host, "prod.internal");
        assert_eq!(merged.ssh_configs[0].ssh_port, Some(22));
        assert_eq!(merged.ssh_configs[1].id, "dev");
        assert_eq!(merged.ssh_configs[2].id, "stage");
        assert!(!merged.legacy_extra.contains_key("sshConfigs"));
    }

    /// 校验 TS marketplace policy/settings 字段进入结构化配置数据面。
    #[test]
    fn marketplace_settings_parse_and_merge_like_ts_settings() {
        let base = ProjectConfig::parse_legacy_json_sample(
            r#"{
                "extraKnownMarketplaces": {
                    "team-tools": {
                        "source": {
                            "source": "settings",
                            "name": "team-tools",
                            "plugins": [{"name":"formatter","source":"./plugins/formatter"}],
                            "owner": {"name":"Team"}
                        }
                    },
                    "bad": {
                        "source": {
                            "source": "settings",
                            "name": "other",
                            "plugins": []
                        }
                    }
                },
                "strictKnownMarketplaces": [
                    {"source":"github","repo":"org/market","ref":"main","path":".poem-plugin/marketplace.json","sparsePaths":[".poem-plugin","plugins"]},
                    {"source":"hostPattern","hostPattern":"^github\\.example\\.com$"}
                ],
                "blockedMarketplaces": [
                    {"source":"url","url":"https://blocked.example/marketplace.json","headers":{"Authorization":"Bearer token"}}
                ]
            }"#,
        )
        .unwrap();
        let overlay = ProjectConfig::parse_legacy_json_sample(
            r#"{
                "extraKnownMarketplaces": {
                    "team-tools": {"source": {"source": "github", "repo": "org/new-market"}},
                    "local": {"source": {"source": "directory", "path": "./.poem-plugin"}}
                },
                "strictKnownMarketplaces": [
                    {"source":"github","repo":"org/market","ref":"main","path":".poem-plugin/marketplace.json","sparsePaths":[".poem-plugin","plugins"]},
                    {"source":"pathPattern","pathPattern":"^/opt/approved/"}
                ],
                "blockedMarketplaces": [
                    {"source":"npm","package":"@bad/marketplace"}
                ]
            }"#,
        )
        .unwrap();

        assert!(base.extra_known_marketplaces.contains_key("team-tools"));
        assert!(!base.extra_known_marketplaces.contains_key("bad"));
        assert_eq!(base.strict_known_marketplaces.len(), 2);
        assert_eq!(base.blocked_marketplaces.len(), 1);

        let merged = base.merge(&overlay);
        assert_eq!(merged.extra_known_marketplaces.len(), 2);
        assert!(matches!(
            merged.extra_known_marketplaces["team-tools"].source,
            crate::schema::ConfigMarketplaceSource::GitHub { .. }
        ));
        assert_eq!(merged.strict_known_marketplaces.len(), 3);
        assert_eq!(merged.blocked_marketplaces.len(), 2);
        assert!(!merged.legacy_extra.contains_key("extraKnownMarketplaces"));
        assert!(!merged.legacy_extra.contains_key("strictKnownMarketplaces"));
        assert!(!merged.legacy_extra.contains_key("blockedMarketplaces"));
    }

    /// 校验旧配置样本可以解析 mcpServers。
    #[test]
    fn legacy_sample_parses_mcp_servers() {
        let source = r#"{
            "language":"zh",
            "api":{"format":"auto"},
            "mcpServers":{
                "docs":{
                    "type":"stdio",
                    "command":"node",
                    "args":["server.js"],
                    "env":{"TOKEN":"secret"}
                },
                "linear":{
                    "type":"http",
                    "url":"https://mcp.example/mcp",
                    "headers":{"Authorization":"Bearer token"}
                }
            }
        }"#;
        let config = ProjectConfig::parse_legacy_json_sample(source).unwrap();
        let docs = config.mcp_servers.get("docs").unwrap();
        assert_eq!(docs.transport.as_deref(), Some("stdio"));
        assert_eq!(docs.command.as_deref(), Some("node"));
        assert_eq!(docs.args, vec!["server.js"]);
        assert_eq!(docs.env.get("TOKEN").map(String::as_str), Some("secret"));
        let linear = config.mcp_servers.get("linear").unwrap();
        assert_eq!(linear.transport.as_deref(), Some("http"));
        assert_eq!(linear.url.as_deref(), Some("https://mcp.example/mcp"));
        assert_eq!(
            linear.headers.get("Authorization").map(String::as_str),
            Some("Bearer token")
        );
    }

    /// 校验 mcpServers 合并会按 server 名覆盖并保留环境变量。
    #[test]
    fn project_config_merge_preserves_mcp_servers() {
        let base = ProjectConfig::parse_legacy_json_sample(
            r#"{"language":"zh","api":{"format":"auto"},"mcpServers":{"docs":{"type":"stdio","command":"node","args":["old.js"],"env":{"A":"1"}}}}"#,
        )
        .unwrap();
        let overlay = ProjectConfig::parse_legacy_json_sample(
            r#"{"language":"zh","api":{"format":"auto"},"mcpServers":{"docs":{"args":["new.js"],"env":{"B":"2"}},"linear":{"type":"http","url":"https://mcp.example/mcp"}}}"#,
        )
        .unwrap();
        let merged = base.merge(&overlay);
        let docs = merged.mcp_servers.get("docs").unwrap();
        assert_eq!(docs.command.as_deref(), Some("node"));
        assert_eq!(docs.args, vec!["new.js"]);
        assert_eq!(docs.env.get("A").map(String::as_str), Some("1"));
        assert_eq!(docs.env.get("B").map(String::as_str), Some("2"));
        assert_eq!(
            merged.mcp_servers.get("linear").unwrap().url.as_deref(),
            Some("https://mcp.example/mcp")
        );
    }

    /// 校验旧全局配置中的 cost/idle 标记会被兼容解析。
    #[test]
    fn legacy_sample_parses_cost_and_idle_flags() {
        let source = r#"{
            "language":"zh",
            "api":{"format":"auto"},
            "hasAcknowledgedCostThreshold": true,
            "idleReturnDismissed": true
        }"#;
        let config = ProjectConfig::parse_legacy_json_sample(source).unwrap();
        assert!(config.has_acknowledged_cost_threshold);
        assert!(config.idle_return_dismissed);
    }

    /// 校验配置合并会按 TS settings 语义追加并保留重复权限规则。
    #[test]
    fn project_config_merge_preserves_permission_rules() {
        let mut base = ProjectConfig::parse_legacy_json_sample(
            r#"{"language":"zh","api":{"format":"auto"},"permissions":{"allow":["WebFetch(domain:example.com)"],"ask":["Read(secret/**)"]}}"#,
        )
        .unwrap();
        let overlay = ProjectConfig::parse_legacy_json_sample(
            r#"{"language":"zh","api":{"format":"auto"},"permissions":{"allow":["WebFetch(domain:example.com)","WebFetch(domain:github.com)"],"deny":["WebFetch(domain:blocked.example.com)"],"ask":["Read(secret/**)"]}}"#,
        )
        .unwrap();

        base = base.merge(&overlay);
        assert_eq!(
            base.permissions.allow,
            vec![
                "WebFetch(domain:example.com)".to_string(),
                "WebFetch(domain:example.com)".to_string(),
                "WebFetch(domain:github.com)".to_string()
            ]
        );
        assert_eq!(
            base.permissions.deny,
            vec!["WebFetch(domain:blocked.example.com)".to_string()]
        );
        assert_eq!(
            base.permissions.ask,
            vec!["Read(secret/**)".to_string(), "Read(secret/**)".to_string()]
        );
    }

    /// 校验旧 settings 的 env、插件和 additionalDirectories 按 overlay 合并。
    #[test]
    fn project_config_merge_preserves_legacy_settings_fields() {
        let base = ProjectConfig::parse_legacy_json_sample(
            r#"{"env":{"A":"1"},"enabledPlugins":["one"],"permissions":{"additionalDirectories":["D:/base"]},"alwaysThinkingEnabled":false,"verbose":false,"preferredNotifChannel":"iterm2","editorMode":"normal","teammateMode":"auto","theme":"dark","voiceEnabled":false,"remoteControlAtStartup":false,"classifierPermissionsEnabled":false,"minSleepDurationMs":100,"maxSleepDurationMs":1000,"taskCompleteNotifEnabled":false,"inputNeededNotifEnabled":false,"agentPushNotifEnabled":false,"autoCompactEnabled":false,"fileCheckpointingEnabled":true,"terminalProgressBarEnabled":false,"todoFeatureEnabled":false,"showTurnDuration":false,"skipWebFetchPreflight":false}"#,
        )
        .unwrap();
        let overlay = ProjectConfig::parse_legacy_json_sample(
            r#"{"env":{"A":"2","B":"3"},"enabledPlugins":["one","two"],"permissions":{"additionalDirectories":["D:/base","D:/overlay"],"disableBypassPermissionsMode":"disable","disableAutoMode":"disable"},"verbose":true,"preferredNotifChannel":"notifications_disabled","editorMode":"vim","teammateMode":"in-process","theme":"light","voiceEnabled":true,"remoteControlAtStartup":true,"classifierPermissionsEnabled":true,"minSleepDurationMs":250,"maxSleepDurationMs":-1,"taskCompleteNotifEnabled":true,"inputNeededNotifEnabled":true,"agentPushNotifEnabled":true,"autoCompactEnabled":true,"fileCheckpointingEnabled":false,"terminalProgressBarEnabled":true,"todoFeatureEnabled":true,"showTurnDuration":true,"skipWebFetchPreflight":true,"allowManagedPermissionRulesOnly":true,"hasCompletedOnboarding":true}"#,
        )
        .unwrap();

        let merged = base.merge(&overlay);
        assert_eq!(merged.env.get("A").map(String::as_str), Some("2"));
        assert_eq!(merged.env.get("B").map(String::as_str), Some("3"));
        assert_eq!(
            merged.enabled_plugins,
            vec!["one".to_string(), "two".to_string()]
        );
        assert_eq!(
            merged.permissions.additional_directories,
            vec!["D:/base".to_string(), "D:/overlay".to_string()]
        );
        assert_eq!(
            merged
                .permissions
                .disable_bypass_permissions_mode
                .as_deref(),
            Some("disable")
        );
        assert_eq!(
            merged.permissions.disable_auto_mode.as_deref(),
            Some("disable")
        );
        assert_eq!(merged.always_thinking_enabled, Some(false));
        assert_eq!(merged.verbose, Some(true));
        assert_eq!(
            merged.preferred_notif_channel.as_deref(),
            Some("notifications_disabled")
        );
        assert_eq!(merged.editor_mode.as_deref(), Some("vim"));
        assert_eq!(merged.teammate_mode.as_deref(), Some("in-process"));
        assert_eq!(merged.theme.as_deref(), Some("light"));
        assert_eq!(merged.voice_enabled, Some(true));
        assert_eq!(merged.remote_control_at_startup, Some(true));
        assert_eq!(merged.classifier_permissions_enabled, Some(true));
        assert_eq!(merged.min_sleep_duration_ms, Some(250));
        assert_eq!(merged.max_sleep_duration_ms, Some(-1));
        assert_eq!(merged.task_complete_notif_enabled, Some(true));
        assert_eq!(merged.input_needed_notif_enabled, Some(true));
        assert_eq!(merged.agent_push_notif_enabled, Some(true));
        assert_eq!(merged.auto_compact_enabled, Some(true));
        assert_eq!(merged.file_checkpointing_enabled, Some(false));
        assert_eq!(merged.terminal_progress_bar_enabled, Some(true));
        assert_eq!(merged.todo_feature_enabled, Some(true));
        assert_eq!(merged.show_turn_duration, Some(true));
        assert_eq!(merged.skip_web_fetch_preflight, Some(true));
        assert_eq!(merged.allow_managed_permission_rules_only, Some(true));
        assert!(merged.has_completed_onboarding);
    }

    #[test]
    fn env_settings_parse_and_merge_like_ts_environment_variables_schema() {
        let base = ProjectConfig::parse_legacy_json_sample(
            r#"{"env":{"A":"1","BOOL":true,"COUNT":3,"NULLISH":null,"NESTED":{"skip":true}}}"#,
        )
        .unwrap();
        let overlay =
            ProjectConfig::parse_legacy_json_sample(r#"{"env":{"A":"2","EMPTY":"","B":false}}"#)
                .unwrap();
        let merged = base.merge(&overlay);

        assert_eq!(base.env.get("A").map(String::as_str), Some("1"));
        assert_eq!(base.env.get("BOOL").map(String::as_str), Some("true"));
        assert_eq!(base.env.get("COUNT").map(String::as_str), Some("3"));
        assert_eq!(base.env.get("NULLISH").map(String::as_str), Some("null"));
        assert!(!base.env.contains_key("NESTED"));
        assert_eq!(merged.env.get("A").map(String::as_str), Some("2"));
        assert_eq!(merged.env.get("EMPTY").map(String::as_str), Some(""));
        assert_eq!(merged.env.get("B").map(String::as_str), Some("false"));
        assert_eq!(merged.env.get("BOOL").map(String::as_str), Some("true"));
    }

    #[test]
    fn project_config_merge_preserves_top_level_disable_auto_mode() {
        let base =
            ProjectConfig::parse_legacy_json_sample(r#"{"permissions":{"defaultMode":"auto"}}"#)
                .unwrap();
        let overlay =
            ProjectConfig::parse_legacy_json_sample(r#"{"disableAutoMode":"disable"}"#).unwrap();

        let merged = base.merge(&overlay);
        assert_eq!(merged.disable_auto_mode.as_deref(), Some("disable"));
        assert_eq!(
            ResolvedConfig::new(merged, Vec::new()).permission_mode,
            "default"
        );
    }

    /// 校验配置合并保留默认 diffTool，并允许覆盖为 terminal。
    #[test]
    fn project_config_merge_handles_diff_tool() {
        let base = ProjectConfig::parse_legacy_json_sample(
            r#"{"language":"zh","api":{"format":"auto"},"diffTool":"auto"}"#,
        )
        .unwrap();
        let overlay = ProjectConfig::parse_legacy_json_sample(
            r#"{"language":"zh","api":{"format":"auto"},"diffTool":"terminal"}"#,
        )
        .unwrap();
        let merged = base.merge(&overlay);
        assert_eq!(merged.diff_tool, "terminal");

        let empty_overlay = EnvConfig::default().to_project_overlay();
        let preserved = merged.merge(&empty_overlay);
        assert_eq!(preserved.diff_tool, "terminal");
    }

    /// 校验旧 settings `plansDirectory` 会被解析并按 overlay 规则合并。
    #[test]
    fn project_config_preserves_legacy_plans_directory() {
        let base = ProjectConfig::parse_legacy_json_sample(
            r#"{"language":"zh","api":{"format":"auto"},"plansDirectory":"project-plans"}"#,
        )
        .unwrap();
        assert_eq!(base.plans_directory.as_deref(), Some("project-plans"));

        let empty_overlay = EnvConfig::default().to_project_overlay();
        let preserved = base.merge(&empty_overlay);
        assert_eq!(preserved.plans_directory.as_deref(), Some("project-plans"));

        let overlay = ProjectConfig::parse_legacy_json_sample(
            r#"{"language":"zh","api":{"format":"auto"},"plansDirectory":"team/plans"}"#,
        )
        .unwrap();
        let merged = preserved.merge(&overlay);
        assert_eq!(merged.plans_directory.as_deref(), Some("team/plans"));
    }

    /// 校验 auto memory 明确关闭时不会启用 team memory guard。
    #[test]
    fn team_memory_root_none_when_auto_memory_disabled() {
        let config = MemoryConfig {
            auto_memory_enabled: Some(false),
            team_memory_enabled: true,
            ..Default::default()
        };
        assert!(
            config
                .resolve_team_memory_root(std::path::Path::new("D:/repo"))
                .is_none()
        );
    }

    /// 校验环境变量可以显式启用 team memory，并解析目录覆盖。
    #[test]
    fn env_config_extracts_team_memory_settings() {
        use std::collections::BTreeMap;
        let mut values = BTreeMap::new();
        values.insert("POEMAI_TEAM_MEMORY".to_string(), "true".to_string());
        values.insert("POEMAI_TEAM_MEMORY_DIR".to_string(), "D:/team".to_string());
        values.insert("POEM_CODE_DISABLE_AUTO_MEMORY".to_string(), "0".to_string());
        let env = EnvConfig::from_map(&values);
        let overlay = env.to_project_overlay();
        assert_eq!(overlay.memory.auto_memory_enabled, Some(true));
        assert!(overlay.memory.team_memory_enabled);
        assert_eq!(
            overlay.memory.team_memory_directory,
            Some(std::path::PathBuf::from("D:/team"))
        );
    }

    /// 校验 env_to_api_overlay 正确处理优先级。
    #[test]
    fn env_to_api_overlay_handles_priority_correctly() {
        use std::collections::BTreeMap;
        // POEMAI_API_KEY 优先级最高
        let env: BTreeMap<String, String> = [
            ("ANTHROPIC_AUTH_TOKEN", "token"),
            ("POEMAI_API_KEY", "poemai-key"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();

        let overlay = env_to_api_overlay(&env);
        assert_eq!(overlay.api_key.as_deref(), Some("poemai-key"));
        assert!(overlay.format.is_empty()); // 空格式不覆盖已有值
    }

    /// 校验 env_to_api_overlay 空 env 返回空覆盖层。
    #[test]
    fn env_to_api_overlay_empty_env_returns_empty_overlay() {
        use std::collections::BTreeMap;
        let env = BTreeMap::new();
        let overlay = env_to_api_overlay(&env);

        assert!(overlay.api_key.is_none());
        assert!(overlay.base_url.is_none());
        assert!(overlay.model.is_none());
        assert!(overlay.format.is_empty());
    }

    /// 校验 env_to_api_overlay 解析数值字段。
    #[test]
    fn env_to_api_overlay_parses_numeric_fields() {
        use std::collections::BTreeMap;
        let env: BTreeMap<String, String> = [
            ("POEMAI_TEMPERATURE", "0.7"),
            ("POEMAI_TOP_P", "0.95"),
            ("POEMAI_TIMEOUT", "60000"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();

        let overlay = env_to_api_overlay(&env);
        assert_eq!(overlay.temperature, Some(0.7));
        assert_eq!(overlay.top_p, Some(0.95));
        assert_eq!(overlay.timeout_ms, Some(60000));
    }

    /// 校验 env_to_api_overlay 与 ApiConfig::merge 正确配合。
    #[test]
    fn env_to_api_overlay_merge_preserves_existing_format() {
        use std::collections::BTreeMap;
        let base = ApiConfig::new("anthropic").unwrap();
        let env: BTreeMap<String, String> = [
            ("ANTHROPIC_AUTH_TOKEN", "env-token"),
            ("ANTHROPIC_BASE_URL", "https://env.url"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();

        let overlay = env_to_api_overlay(&env);
        let merged = base.merge(&overlay);

        // format 应保留原有值
        assert_eq!(merged.format, "anthropic");
        assert_eq!(merged.api_key.as_deref(), Some("env-token"));
        assert_eq!(merged.base_url.as_deref(), Some("https://env.url"));
    }

    #[test]
    fn concrete_format_replaces_inherited_provider_when_overlay_has_no_provider() {
        let mut base = ApiConfig::new("auto").unwrap();
        base.provider = Some("openai".to_string());
        let overlay = ApiConfig::new("anthropic").unwrap();

        let merged = base.merge(&overlay);

        assert_eq!(merged.format, "anthropic");
        assert_eq!(merged.provider.as_deref(), Some("anthropic"));
        assert_eq!(merged.effective_provider_name(), Some("anthropic"));
    }

    #[test]
    fn explicit_provider_takes_precedence_over_compatible_format() {
        let mut overlay = ApiConfig::new("openai").unwrap();
        overlay.provider = Some("azure".to_string());

        let merged = ApiConfig::default().merge(&overlay);

        assert_eq!(merged.effective_provider_name(), Some("azure"));
    }

    #[test]
    fn auto_format_without_provider_remains_unresolved() {
        let api = ApiConfig::new("auto").unwrap();

        assert_eq!(api.effective_provider_name(), None);
    }

    #[test]
    fn resolved_config_uses_effective_provider_instead_of_raw_format() {
        let mut api = ApiConfig::new("openai").unwrap();
        api.provider = Some("azure".to_string());
        let project = ProjectConfig::new("zh", api).unwrap();

        let resolved = ResolvedConfig::new(project, Vec::new());

        assert_eq!(resolved.provider, "azure");
    }
}

pub mod cache_migration;

pub mod memory_embedding;

pub mod memory_vector;
