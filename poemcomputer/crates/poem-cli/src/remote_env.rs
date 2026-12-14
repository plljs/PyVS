//! 远程环境选择命令。

use crate::{CliContext, CliError};
use poem_config::commands::persist_legacy_remote_default_environment_id;
use poem_config::{ResolvedSettingSourceKind, ResolvedSettingsSource};
use poem_i18n::t;
use std::collections::BTreeMap;
use std::path::PathBuf;

const SETUP_HINT: &str = "Configure environments at: https://poem.ai/code";

/// 远程环境资源。
///
/// 该结构对应旧版 `EnvironmentResource`，字段名称保留旧 API 可见命名，便于审计
/// Rust 输出和旧 TypeScript 行为的一一对应关系。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvironmentResource {
    /// 环境类型，旧版取值包括 `anthropic_cloud`、`byoc` 和 `bridge`。
    pub kind: String,
    /// 环境唯一 ID。
    pub environment_id: String,
    /// 用户可见环境名称。
    pub name: String,
    /// 创建时间；本地配置缺失时为空字符串。
    pub created_at: String,
    /// 环境状态；旧版当前只接受 `active`。
    pub state: String,
}

/// 远程环境选择信息。
///
/// 该结构对应旧版 `getEnvironmentSelectionInfo()` 的返回值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvironmentSelectionInfo {
    /// 当前可用环境列表。
    pub available_environments: Vec<EnvironmentResource>,
    /// 按设置或默认规则选中的环境。
    pub selected_environment: Option<EnvironmentResource>,
    /// 提供默认环境设置的来源名称。
    pub selected_environment_source: Option<String>,
}

/// 渲染 remote-env 命令。
///
/// `context` 是当前 CLI 上下文；`selected_id` 是可选的环境 ID。没有传入环境 ID 时只展示
/// 当前选择状态；传入环境 ID 时必须有旧版 localSettings 持久化 runtime，Rust CLI 不把
/// 内存配置修改伪装成已保存。
pub fn render_remote_env(
    context: &mut CliContext,
    selected_id: Option<&str>,
) -> Result<String, CliError> {
    if let Some(reason) = unavailable_reason(&context.config) {
        return Err(CliError::Config {
            reason: render_unavailable(&reason),
        });
    }

    let info = get_environment_selection_info_with_sources(
        &context.config,
        context
            .runtime_config
            .project
            .remote_default_environment_id
            .as_deref(),
        &context.runtime_config.settings_sources,
    );
    if let Some(environment_id) = selected_id.filter(|value| !value.trim().is_empty()) {
        return select_remote_environment(context, &info.available_environments, environment_id);
    }
    Ok(render_selection_info(&info))
}

/// 获取远程环境选择信息。
///
/// `config` 是命令层扁平配置表。函数不访问网络，只从显式本地配置中读取环境列表，
/// 避免把旧版 OAuth API 拉取伪造成已完成迁移。
pub fn get_environment_selection_info(
    config: &BTreeMap<String, String>,
) -> EnvironmentSelectionInfo {
    get_environment_selection_info_with_sources(config, None, &[])
}

fn get_environment_selection_info_with_sources(
    config: &BTreeMap<String, String>,
    structured_default_environment_id: Option<&str>,
    settings_sources: &[ResolvedSettingsSource],
) -> EnvironmentSelectionInfo {
    let environments = configured_environments(config);
    if environments.is_empty() {
        return EnvironmentSelectionInfo {
            available_environments: Vec::new(),
            selected_environment: None,
            selected_environment_source: None,
        };
    }

    let default_environment_id = structured_default_environment_id
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            config
                .get("remote.defaultEnvironmentId")
                .map(String::as_str)
        });
    let mut selected_environment = environments
        .iter()
        .find(|environment| environment.kind != "bridge")
        .cloned()
        .unwrap_or_else(|| environments[0].clone());
    let mut selected_environment_source = None;

    if let Some(default_environment_id) = default_environment_id
        && let Some(matching_environment) = environments
            .iter()
            .find(|environment| &environment.environment_id == default_environment_id)
            .cloned()
    {
        selected_environment = matching_environment;
        selected_environment_source =
            selected_environment_source_like_ts(default_environment_id, settings_sources);
    }

    EnvironmentSelectionInfo {
        available_environments: environments,
        selected_environment: Some(selected_environment),
        selected_environment_source,
    }
}

/// 按 TS `getEnvironmentSelectionInfo()` 反查 defaultEnvironmentId 的来源。
///
/// TS 会从 `SETTING_SOURCES` 末尾往前遍历，并跳过 `flagSettings`，因此策略源优先，
/// 其次 local/project/user。若只有合并后的默认 ID 但找不到具体 source，则返回 `None`
/// 而不是猜测为 localSettings。
fn selected_environment_source_like_ts(
    default_environment_id: &str,
    settings_sources: &[ResolvedSettingsSource],
) -> Option<String> {
    [
        ResolvedSettingSourceKind::PolicySettings,
        ResolvedSettingSourceKind::LocalSettings,
        ResolvedSettingSourceKind::ProjectSettings,
        ResolvedSettingSourceKind::UserSettings,
    ]
    .into_iter()
    .find(|source| {
        settings_sources.iter().any(|settings| {
            settings.source == *source
                && remote_default_environment_id_from_source(settings).as_deref()
                    == Some(default_environment_id)
        })
    })
    .map(|source| source.as_str().to_string())
}

fn remote_default_environment_id_from_source(source: &ResolvedSettingsSource) -> Option<String> {
    source
        .config
        .remote_default_environment_id
        .clone()
        .or_else(|| {
            source
                .config
                .legacy_extra
                .get("remote")
                .and_then(serde_json::Value::as_object)
                .and_then(|remote| remote.get("defaultEnvironmentId"))
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .map(ToString::to_string)
        })
}

/// 从本地配置读取远程环境列表。
///
/// 支持 `remote.environments` 或 `remote.environmentIds` 的逗号分隔 ID 列表，并读取
/// `remote.environment.<id>.name/kind/state/created_at` 点号键。若未声明列表，也会扫描
/// 已存在的 `remote.environment.<id>.*` 键。
pub fn configured_environments(config: &BTreeMap<String, String>) -> Vec<EnvironmentResource> {
    let mut ids = Vec::new();
    for key in ["remote.environments", "remote.environmentIds"] {
        if let Some(value) = config.get(key) {
            push_unique_ids(&mut ids, split_csv(value));
        }
    }
    for key in config.keys() {
        if let Some(rest) = key.strip_prefix("remote.environment.")
            && let Some((environment_id, _field)) = rest.split_once('.')
            && !environment_id.trim().is_empty()
        {
            push_unique_id(&mut ids, environment_id);
        }
    }

    ids.into_iter()
        .map(|environment_id| environment_from_config(config, &environment_id))
        .collect()
}

/// 从配置读取单个远程环境。
///
/// `environment_id` 是已经发现的环境 ID；缺失字段使用旧版可见默认边界，状态默认为
/// `active`，名称默认为环境 ID。
fn environment_from_config(
    config: &BTreeMap<String, String>,
    environment_id: &str,
) -> EnvironmentResource {
    let prefix = format!("remote.environment.{environment_id}.");
    EnvironmentResource {
        kind: config
            .get(&format!("{prefix}kind"))
            .cloned()
            .unwrap_or_else(|| "anthropic_cloud".to_string()),
        environment_id: environment_id.to_string(),
        name: config
            .get(&format!("{prefix}name"))
            .cloned()
            .unwrap_or_else(|| environment_id.to_string()),
        created_at: config
            .get(&format!("{prefix}created_at"))
            .cloned()
            .unwrap_or_default(),
        state: config
            .get(&format!("{prefix}state"))
            .cloned()
            .unwrap_or_else(|| "active".to_string()),
    }
}

/// 写入默认远程环境。
///
/// `context` 是可变 CLI 上下文；`environments` 是当前可选环境列表；`environment_id`
/// 是用户选择的环境 ID。
fn select_remote_environment(
    context: &mut CliContext,
    environments: &[EnvironmentResource],
    environment_id: &str,
) -> Result<String, CliError> {
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }
    let selected_environment = environments
        .iter()
        .find(|environment| environment.environment_id == environment_id)
        .ok_or_else(|| CliError::Config {
            reason: t("cli.remoteEnv.selectedNotFound"),
        })?;
    let config_path = local_settings_path(context);
    persist_legacy_remote_default_environment_id(
        &config_path,
        &selected_environment.environment_id,
    )
    .map_err(|error| CliError::Config {
        reason: error.to_string(),
    })?;
    context.config.insert(
        "remote.defaultEnvironmentId".to_string(),
        selected_environment.environment_id.clone(),
    );
    context.runtime_config.project.remote_default_environment_id =
        Some(selected_environment.environment_id.clone());
    context.config.insert(
        "remote.defaultEnvironmentId.source".to_string(),
        "localSettings".to_string(),
    );
    Ok(format!(
        "Set default remote environment to {} ({})\nsettings_path={}",
        selected_environment.name,
        selected_environment.environment_id,
        config_path.display()
    ))
}

/// 计算旧 TS localSettings 路径。
///
/// TS `getSettingsFilePathForSource("localSettings")` 写当前项目 `.poem/settings.local.json`。
/// Rust CLI 使用启动工作区根目录作为项目边界；若目录不存在，写入 helper 会创建。
fn local_settings_path(context: &CliContext) -> PathBuf {
    context
        .workspace_root
        .join(".poem")
        .join("settings.local.json")
}

/// 渲染选择信息。
///
/// `info` 是已经计算好的选择快照；返回值使用稳定文本，便于自动化审计。
fn render_selection_info(info: &EnvironmentSelectionInfo) -> String {
    let mut lines = vec![
        "remote-env: selection".to_string(),
        format!("setup={SETUP_HINT}"),
    ];
    if info.selected_environment.is_none() {
        lines.push(format!("message={}", t("cli.remoteEnv.noneAvailable")));
        lines.push("available=0".to_string());
        return lines.join("\n");
    }

    let Some(selected) = info.selected_environment.as_ref() else {
        // 如果未来的调用者提供不一致的快照，则保持防御性；
        // 渲染诊断必须保持不可失败。
        return lines.join("\n");
    };
    lines.push(format!("available={}", info.available_environments.len()));
    lines.push(format!("selected.name={}", selected.name));
    lines.push(format!(
        "selected.environment_id={}",
        selected.environment_id
    ));
    lines.push(format!("selected.kind={}", selected.kind));
    lines.push(format!("selected.state={}", selected.state));
    if let Some(source) = &info.selected_environment_source {
        lines.push(format!("selected.source={source}"));
    }
    if info.available_environments.len() == 1 {
        lines.push(format!(
            "message=Using {} ({})",
            selected.name, selected.environment_id
        ));
    } else {
        let source_suffix = info
            .selected_environment_source
            .as_ref()
            .filter(|source| source.as_str() != "localSettings")
            .map(|source| format!(" (from {source} settings)"))
            .unwrap_or_default();
        lines.push(format!(
            "message=Currently using: {}{}",
            selected.name, source_suffix
        ));
        for environment in &info.available_environments {
            lines.push(format!(
                "environment={} name={} kind={} state={}",
                environment.environment_id, environment.name, environment.kind, environment.state
            ));
        }
    }
    lines.join("\n")
}

/// 渲染不可用状态。
///
/// `reason` 是权限或订阅门禁原因。旧版会隐藏命令；Rust CLI 显式调用时输出可审计状态。
fn render_unavailable(reason: &str) -> String {
    [
        "remote-env: unavailable".to_string(),
        format!("reason={reason}"),
        "legacy_enabled=isPoemAISubscriber && allow_remote_sessions".to_string(),
    ]
    .join("\n")
}

/// 判断 remote-env 是否因旧版门禁不可用。
///
/// `config` 是扁平配置表；只有显式 false 才判定不可用，避免测试和离线审计因为缺失账户
/// 元数据而无法查看本地配置状态。
fn unavailable_reason(config: &BTreeMap<String, String>) -> Option<String> {
    if explicit_false(
        config,
        &["account.isSubscriber", "isSubscriber", "poemai.subscriber"],
    ) {
        return Some("not_subscriber".to_string());
    }
    if explicit_false(
        config,
        &["policy.allow_remote_sessions", "allow_remote_sessions"],
    ) {
        return Some("policy_disallowed".to_string());
    }
    None
}

/// 判断一组布尔配置键是否存在显式 false。
///
/// `keys` 按兼容旧版和 Rust 配置的别名顺序提供。
fn explicit_false(config: &BTreeMap<String, String>, keys: &[&str]) -> bool {
    keys.iter()
        .filter_map(|key| config.get(*key))
        .any(|value| matches!(value.as_str(), "false" | "0" | "no" | "off"))
}

/// 拆分逗号分隔配置值。
///
/// `value` 是用户配置的 ID 列表；返回值会去掉空白项。
fn split_csv(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn push_unique_ids(ids: &mut Vec<String>, values: Vec<String>) {
    for value in values {
        push_unique_id(ids, &value);
    }
}

fn push_unique_id(ids: &mut Vec<String>, value: &str) {
    let value = value.trim();
    if value.is_empty() || ids.iter().any(|existing| existing == value) {
        return;
    }
    ids.push(value.to_string());
}

#[cfg(test)]
mod tests {
    use super::{get_environment_selection_info, render_remote_env};
    use crate::CliContext;
    use poem_config::{ProjectConfig, ResolvedSettingSourceKind, ResolvedSettingsSource};

    /// 校验无环境时输出旧版空状态文案。
    #[test]
    fn remote_env_renders_no_environments() {
        let mut context = CliContext::snapshot();
        let output = render_remote_env(&mut context, None).unwrap();
        assert!(output.contains("remote-env: selection"));
        assert!(output.contains("No remote environments available."));
        assert!(output.contains("https://poem.ai/code"));
    }

    /// 校验默认选择优先使用第一个非 bridge 环境。
    #[test]
    fn remote_env_defaults_to_first_non_bridge_environment() {
        let mut context = CliContext::snapshot();
        context.config.insert(
            "remote.environmentIds".to_string(),
            "bridge-1,cloud-1".to_string(),
        );
        context.config.insert(
            "remote.environment.bridge-1.kind".to_string(),
            "bridge".to_string(),
        );
        context.config.insert(
            "remote.environment.bridge-1.name".to_string(),
            "Bridge".to_string(),
        );
        context.config.insert(
            "remote.environment.cloud-1.kind".to_string(),
            "anthropic_cloud".to_string(),
        );
        context.config.insert(
            "remote.environment.cloud-1.name".to_string(),
            "Cloud".to_string(),
        );

        let info = get_environment_selection_info(&context.config);
        let selected = info.selected_environment.unwrap();
        assert_eq!(selected.environment_id, "cloud-1");
    }

    /// 校验环境列表保留旧版 API/配置发现顺序，不按 ID 字符串重新排序。
    #[test]
    fn remote_env_preserves_environment_order_for_default_selection() {
        let mut context = CliContext::snapshot();
        context.config.insert(
            "remote.environmentIds".to_string(),
            "cloud-b,cloud-a".to_string(),
        );
        context.config.insert(
            "remote.environment.cloud-b.name".to_string(),
            "Cloud B".to_string(),
        );
        context.config.insert(
            "remote.environment.cloud-a.name".to_string(),
            "Cloud A".to_string(),
        );

        let info = get_environment_selection_info(&context.config);
        let selected = info.selected_environment.unwrap();
        assert_eq!(selected.environment_id, "cloud-b");
        assert_eq!(
            info.available_environments
                .iter()
                .map(|environment| environment.environment_id.as_str())
                .collect::<Vec<_>>(),
            vec!["cloud-b", "cloud-a"]
        );
    }

    /// 校验配置中的默认环境 ID 会覆盖默认选择。
    #[test]
    fn remote_env_uses_configured_default_environment() {
        let mut context = CliContext::snapshot();
        context.config.insert(
            "remote.environmentIds".to_string(),
            "cloud-1,byoc-1".to_string(),
        );
        context.config.insert(
            "remote.environment.cloud-1.name".to_string(),
            "Cloud".to_string(),
        );
        context.config.insert(
            "remote.environment.byoc-1.name".to_string(),
            "BYOC".to_string(),
        );
        context.config.insert(
            "remote.defaultEnvironmentId".to_string(),
            "byoc-1".to_string(),
        );

        let output = render_remote_env(&mut context, None).unwrap();
        assert!(output.contains("selected.environment_id=byoc-1"));
        assert!(!output.contains("selected.source="));
    }

    /// 校验 merged runtime config 中的结构化 remote.defaultEnvironmentId 优先于旧扁平快照。
    #[test]
    fn remote_env_reads_structured_runtime_default_environment_like_ts() {
        let mut context = CliContext::snapshot();
        context.config.insert(
            "remote.environmentIds".to_string(),
            "cloud-1,byoc-1".to_string(),
        );
        context.config.insert(
            "remote.environment.cloud-1.name".to_string(),
            "Cloud".to_string(),
        );
        context.config.insert(
            "remote.environment.byoc-1.name".to_string(),
            "BYOC".to_string(),
        );
        context.runtime_config.project.remote_default_environment_id = Some("byoc-1".to_string());

        let output = render_remote_env(&mut context, None).unwrap();

        assert!(output.contains("selected.environment_id=byoc-1"));
        assert!(output.contains("selected.name=BYOC"));
    }

    /// 校验 defaultEnvironmentId 的来源按 TS SETTING_SOURCES 反向遍历推导，且跳过 flagSettings。
    #[test]
    fn remote_env_reports_default_environment_source_like_ts_setting_sources() {
        let mut context = CliContext::snapshot();
        context.config.insert(
            "remote.environmentIds".to_string(),
            "user-env,flag-env,local-env,policy-env".to_string(),
        );
        context.config.insert(
            "remote.environment.policy-env.name".to_string(),
            "Policy".to_string(),
        );
        context.config.insert(
            "remote.defaultEnvironmentId".to_string(),
            "policy-env".to_string(),
        );
        context.runtime_config.settings_sources = vec![
            remote_settings_source(ResolvedSettingSourceKind::UserSettings, "user-env"),
            remote_settings_source(ResolvedSettingSourceKind::FlagSettings, "policy-env"),
            remote_settings_source(ResolvedSettingSourceKind::LocalSettings, "policy-env"),
            remote_settings_source(ResolvedSettingSourceKind::PolicySettings, "policy-env"),
        ];

        let output = render_remote_env(&mut context, None).unwrap();
        assert!(output.contains("selected.environment_id=policy-env"));
        assert!(output.contains("selected.source=policySettings"));
        assert!(output.contains("message=Currently using: Policy (from policySettings settings)"));
    }

    /// 校验 source 反查可使用已结构化解析的 remote.defaultEnvironmentId 字段。
    #[test]
    fn remote_env_reports_default_environment_source_from_structured_settings_sources() {
        let mut context = CliContext::snapshot();
        context.config.insert(
            "remote.environmentIds".to_string(),
            "user-env,local-env".to_string(),
        );
        context.config.insert(
            "remote.environment.local-env.name".to_string(),
            "Local".to_string(),
        );
        context.runtime_config.project.remote_default_environment_id =
            Some("local-env".to_string());
        context.runtime_config.settings_sources = vec![
            remote_settings_source_structured(ResolvedSettingSourceKind::UserSettings, "user-env"),
            remote_settings_source_structured(
                ResolvedSettingSourceKind::LocalSettings,
                "local-env",
            ),
        ];

        let output = render_remote_env(&mut context, None).unwrap();

        assert!(output.contains("selected.environment_id=local-env"));
        assert!(output.contains("selected.source=localSettings"));
    }

    /// 校验缺少 settings sources 快照时不回退伪造的 localSettings 来源。
    #[test]
    fn remote_env_without_settings_sources_leaves_selected_source_null_like_ts() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("remote.environmentIds".to_string(), "cloud-1".to_string());
        context.config.insert(
            "remote.environment.cloud-1.name".to_string(),
            "Cloud".to_string(),
        );
        context.config.insert(
            "remote.defaultEnvironmentId".to_string(),
            "cloud-1".to_string(),
        );

        let output = render_remote_env(&mut context, None).unwrap();
        assert!(output.contains("selected.environment_id=cloud-1"));
        assert!(!output.contains("selected.source="));
        assert!(!output.contains("(from "));
    }

    /// 校验选择环境会写入旧版 localSettings 的嵌套 remote.defaultEnvironmentId。
    #[test]
    fn remote_env_selection_persists_local_settings_like_ts_dialog() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("poem-cli-remote-env-{nonce}"));
        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context.config.insert(
            "remote.environmentIds".to_string(),
            "cloud-1,byoc-1".to_string(),
        );
        context.config.insert(
            "remote.environment.byoc-1.name".to_string(),
            "BYOC".to_string(),
        );

        let output = render_remote_env(&mut context, Some("byoc-1")).unwrap();
        assert!(output.contains("Set default remote environment to BYOC (byoc-1)"));
        assert_eq!(
            context.config.get("remote.defaultEnvironmentId"),
            Some(&"byoc-1".to_string())
        );
        assert_eq!(
            context
                .runtime_config
                .project
                .remote_default_environment_id
                .as_deref(),
            Some("byoc-1")
        );

        let settings_path = root.join(".poem").join("settings.local.json");
        let settings = std::fs::read_to_string(&settings_path).unwrap();
        assert!(settings.contains("\"remote\""));
        assert!(settings.contains("\"defaultEnvironmentId\": \"byoc-1\""));
        let _ = std::fs::remove_dir_all(root);
    }

    /// 校验写入 remote.defaultEnvironmentId 时保留 localSettings 其它未知字段。
    #[test]
    fn remote_env_selection_preserves_unknown_local_settings_fields() {
        let _lock = crate::test_env::lock();
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("poem-cli-remote-env-preserve-{nonce}"));
        let settings_path = root.join(".poem").join("settings.local.json");
        std::fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
        // 创建备份目录
        let backup_dir = root.join("config").join("backups");
        std::fs::create_dir_all(&backup_dir).unwrap();
        // SAFETY: 测试中设置环境变量是安全的
        unsafe {
            std::env::set_var("POEM_CONFIG_DIR", root.join("config").to_str().unwrap());
        }
        std::fs::write(
            &settings_path,
            r#"{"unknown":true,"remote":{"keep":"value","defaultEnvironmentId":"old"}}"#,
        )
        .unwrap();

        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context
            .config
            .insert("remote.environmentIds".to_string(), "cloud-1".to_string());
        context.config.insert(
            "remote.environment.cloud-1.name".to_string(),
            "Cloud".to_string(),
        );

        render_remote_env(&mut context, Some("cloud-1")).unwrap();
        let settings = std::fs::read_to_string(&settings_path).unwrap();
        assert!(settings.contains("\"unknown\": true"));
        assert!(settings.contains("\"keep\": \"value\""));
        assert!(settings.contains("\"defaultEnvironmentId\": \"cloud-1\""));
        unsafe {
            std::env::remove_var("POEM_CONFIG_DIR");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    /// 校验旧版订阅或策略门禁显式关闭时不会伪装成可用状态查询。
    #[test]
    fn remote_env_policy_gate_fails_closed() {
        let mut context = CliContext::snapshot();
        context.config.insert(
            "policy.allow_remote_sessions".to_string(),
            "false".to_string(),
        );

        let error = render_remote_env(&mut context, None).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("remote-env: unavailable"));
        assert!(message.contains("policy_disallowed"));
        assert!(message.contains("legacy_enabled=isPoemAISubscriber"));
    }

    fn remote_settings_source(
        kind: ResolvedSettingSourceKind,
        default_environment_id: &str,
    ) -> ResolvedSettingsSource {
        let mut config = ProjectConfig::default();
        config.legacy_extra.insert(
            "remote".to_string(),
            serde_json::json!({ "defaultEnvironmentId": default_environment_id }),
        );
        ResolvedSettingsSource::new(kind, config, None)
    }

    fn remote_settings_source_structured(
        kind: ResolvedSettingSourceKind,
        default_environment_id: &str,
    ) -> ResolvedSettingsSource {
        let mut config = ProjectConfig::default();
        config.remote_default_environment_id = Some(default_environment_id.to_string());
        ResolvedSettingsSource::new(kind, config, None)
    }
}
