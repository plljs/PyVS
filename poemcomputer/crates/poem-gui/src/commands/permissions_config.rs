//! GUI projection for the standard TUI/CLI permission configuration.

use poem_i18n::t_with_params;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tauri::State;

use crate::GuiState;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionRule {
    pub id: String,
    pub terminal: Option<String>,
    pub tool_name: String,
    pub behavior: String, // "allow" | "ask" | "deny"
    pub command_pattern: Option<String>,
    pub hard_deny: bool,
}

impl PermissionRule {
    pub fn defaults() -> Vec<PermissionRule> {
        let mut rules = poem_cli::permissions::DEFAULT_PERMISSION_ALLOWLISTED_TOOLS
            .iter()
            .map(|tool_name| PermissionRule {
                id: format!("default-{tool_name}"),
                terminal: None,
                tool_name: (*tool_name).to_string(),
                behavior: "allow".to_string(),
                command_pattern: None,
                hard_deny: false,
            })
            .collect::<Vec<_>>();
        rules.extend(
            poem_cli::permissions::DEFAULT_PERMISSION_ALLOWLISTED_COMMAND_RULES
                .iter()
                .map(|(tool_name, command_pattern)| PermissionRule {
                    id: format!("default-{tool_name}-{command_pattern}"),
                    terminal: Some((*tool_name).to_string()),
                    tool_name: (*tool_name).to_string(),
                    behavior: "allow".to_string(),
                    command_pattern: Some((*command_pattern).to_string()),
                    hard_deny: false,
                }),
        );
        rules
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionToolItem {
    pub name: String,
    pub category: String,
    pub behavior: String,
    pub default_behavior: String,
}

pub fn apply_standard_permissions(
    rules: &mut Vec<PermissionRule>,
    permissions: &poem_config::PermissionsConfig,
) {
    for rule in &permissions.allow {
        push_permission_rule_from_standard(rules, "allow", rule);
    }
    for rule in &permissions.deny {
        push_permission_rule_from_standard(rules, "deny", rule);
    }
    for rule in &permissions.ask {
        push_permission_rule_from_standard(rules, "ask", rule);
    }
    if !rules.is_empty() {
        *rules = dedupe_permission_rules(std::mem::take(rules));
    }
}

fn push_permission_rule_from_standard(rules: &mut Vec<PermissionRule>, behavior: &str, raw: &str) {
    let Some((tool_name, command_pattern)) = parse_standard_permission_rule(raw) else {
        return;
    };
    let hard_deny = behavior == "deny";
    rules.push(PermissionRule {
        id: format!(
            "settings-{}-{}-{}",
            behavior,
            tool_name,
            command_pattern.clone().unwrap_or_default()
        ),
        terminal: terminal_name_for_tool(&tool_name),
        tool_name,
        behavior: behavior.to_string(),
        command_pattern,
        hard_deny,
    });
}

pub fn parse_standard_permission_rule(raw: &str) -> Option<(String, Option<String>)> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if let Some(open_index) = raw.find('(')
        && raw.ends_with(')')
        && open_index > 0
    {
        let tool = raw[..open_index].trim();
        let pattern = raw[open_index + 1..raw.len() - 1].trim();
        if !tool.is_empty() {
            return Some((
                tool.to_string(),
                (!pattern.is_empty()).then(|| pattern.to_string()),
            ));
        }
    }
    Some((raw.to_string(), None))
}

fn terminal_name_for_tool(tool_name: &str) -> Option<String> {
    match tool_name.to_ascii_lowercase().as_str() {
        "bash" => Some("Bash".to_string()),
        "powershell" => Some("PowerShell".to_string()),
        "cmd" => Some("cmd".to_string()),
        _ => None,
    }
}

pub fn dedupe_permission_rules(rules: Vec<PermissionRule>) -> Vec<PermissionRule> {
    let mut by_rule_key: BTreeMap<String, PermissionRule> = BTreeMap::new();
    for mut rule in rules {
        rule.behavior = normalize_permission_behavior(&rule.behavior);
        if rule.hard_deny {
            rule.behavior = "deny".to_string();
        }
        let tool_key = rule.tool_name.trim().to_ascii_lowercase();
        let terminal_key = rule
            .terminal
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        // Behavior is deliberately excluded from the identity key.  A rule
        // that appears in multiple permission sets must resolve to one
        // deterministic effective rule, matching the runtime evaluator's
        // precedence (deny > ask > allow), instead of whichever list happened
        // to be appended last by the GUI projection.
        let key = format!(
            "{}\u{1f}{}\u{1f}{}",
            tool_key,
            rule.command_pattern.clone().unwrap_or_default(),
            terminal_key
        );
        match by_rule_key.get_mut(&key) {
            Some(existing) => {
                let rank = |behavior: &str| match behavior {
                    "deny" => 3u8,
                    "ask" => 2u8,
                    _ => 1u8,
                };
                if rank(&rule.behavior) > rank(&existing.behavior) {
                    *existing = rule;
                }
            }
            None => {
                by_rule_key.insert(key, rule);
            }
        }
    }
    by_rule_key.into_values().collect()
}

pub fn standard_permission_rule_string(rule: &PermissionRule) -> Option<String> {
    let tool_name = rule.tool_name.trim();
    if tool_name.is_empty() {
        return None;
    }
    match rule
        .command_pattern
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(pattern) => Some(format!("{tool_name}({pattern})")),
        None => Some(tool_name.to_string()),
    }
}

pub fn push_unique_string(values: &mut Vec<String>, value: String) {
    if !values.iter().any(|item| item == &value) {
        values.push(value);
    }
}

pub fn normalize_permission_behavior(behavior: &str) -> String {
    match behavior {
        "allow" | "always_allow" => "allow",
        "deny" | "hard_deny" => "deny",
        _ => "ask",
    }
    .to_string()
}

pub fn standard_permission_rule_sets(
    rules: &[PermissionRule],
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut allow = Vec::new();
    let mut deny = Vec::new();
    let mut ask = Vec::new();
    for rule in dedupe_permission_rules(rules.to_vec()) {
        if let Some(value) = standard_permission_rule_string(&rule) {
            match normalize_permission_behavior(&rule.behavior).as_str() {
                "allow" => push_unique_string(&mut allow, value),
                "deny" => push_unique_string(&mut deny, value),
                _ => push_unique_string(&mut ask, value),
            }
        }
    }
    (allow, deny, ask)
}

fn permission_rules_for_workspace(workspace: &str) -> Result<Vec<PermissionRule>, String> {
    let resolved = poem_config::load_runtime_config(
        Path::new(&workspace),
        None,
        poem_gui_core::query::cli_env_config_from_process(),
        poem_config::ConfigOverrides::default(),
    )
    .map_err(|error| error.to_string())?;
    let mut rules = Vec::new();
    apply_standard_permissions(&mut rules, &resolved.project.permissions);
    Ok(rules)
}

/// 聊天框/手机使用的“当前生效档位”：会话级覆盖优先，其次才是真实生效的档位
/// （个人默认再叠加工作区的收紧——工作区只能收紧，不能放宽）。
#[tauri::command]
pub fn get_permission_preset(
    session_id: Option<String>,
    state: State<'_, GuiState>,
) -> Result<Option<String>, String> {
    if let Some(session_override) = session_id
        .as_deref()
        .and_then(poem_gui_core::runtime::session_permission_override)
    {
        return Ok(Some(session_override.preset_id));
    }
    effective_permission_preset(session_id, &state)
}

/// 真实生效的档位：需要工作区，因为工作区层可以把档位收紧。
fn effective_permission_preset(
    session_id: Option<String>,
    state: &State<'_, GuiState>,
) -> Result<Option<String>, String> {
    let config =
        crate::commands::config::try_effective_config_for_session(session_id.as_deref(), state)?;
    let resolved = poem_config::load_runtime_config(
        Path::new(&config.working_directory),
        None,
        poem_gui_core::query::cli_env_config_from_process(),
        poem_config::ConfigOverrides::default(),
    )
    .map_err(|error| error.to_string())?;
    let level = poem_cli::permission_presets::effective_preset_name(
        &resolved.project.permission_mode,
        resolved.project.sandbox.as_ref(),
    );
    // 自定义预设只是显示别名：仅当选中的预设级别与真实生效档位一致时才显示它的 id。
    let user_settings = poem_config::loader::user_settings_file_path();
    let definitions = crate::commands::permission_presets_store::read_definitions(&user_settings);
    let selected = crate::commands::permission_presets_store::read_selected_id(&user_settings);
    Ok(
        crate::commands::permission_presets_store::resolve_display_id(
            &definitions,
            selected.as_deref(),
            level,
        ),
    )
}

/// 设置页使用：只读个人默认（用户级设置文件）里的档位，不需要工作区，也不受当前会话的临时覆盖影响。
#[tauri::command]
pub fn get_global_permission_preset() -> Result<Option<String>, String> {
    global_permission_preset_at(&poem_config::loader::user_settings_file_path())
}

/// 从用户级设置文件解析个人默认档位及其显示 id。文件不存在 = 没有档位。
fn global_permission_preset_at(user_settings: &Path) -> Result<Option<String>, String> {
    let root = match std::fs::read_to_string(user_settings) {
        Ok(raw) => {
            poem_config::loader::decode_settings_overlay(&raw).map_err(|error| error.to_string())?
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
        Err(error) => return Err(error.to_string()),
    };
    let mode = root
        .get("permissionMode")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("default");
    let level = poem_cli::permission_presets::effective_preset_name(mode, root.get("sandbox"));
    let definitions = crate::commands::permission_presets_store::read_definitions(user_settings);
    let selected = crate::commands::permission_presets_store::read_selected_id(user_settings);
    Ok(
        crate::commands::permission_presets_store::resolve_display_id(
            &definitions,
            selected.as_deref(),
            level,
        ),
    )
}

/// 聊天框/手机使用的“当前生效档位”：会话级覆盖优先，其次是个人默认，
/// 最后才是工作区对档位的收紧（工作区只能收紧，不能放宽）。
/// 预设列表（内置三项 + 用户自定义），供设置页与聊天框选择器使用。
#[tauri::command]
pub fn list_permission_presets()
-> Vec<crate::commands::permission_presets_store::PermissionPresetDefinition> {
    crate::commands::permission_presets_store::read_definitions(
        &poem_config::loader::user_settings_file_path(),
    )
}

/// 整体保存预设定义。校验失败时不写入任何内容。
#[tauri::command]
pub fn save_permission_presets(
    presets: Vec<crate::commands::permission_presets_store::PermissionPresetDefinition>,
) -> Result<Vec<crate::commands::permission_presets_store::PermissionPresetDefinition>, String> {
    let saved = crate::commands::permission_presets_store::write_definitions(
        &poem_config::loader::user_settings_file_path(),
        presets,
    )?;
    poem_config::clear_global_cache();
    Ok(saved)
}

/// 当前会话的权限状态：生效的预设、它来自会话覆盖还是全局默认，以及全局默认是什么。
/// 聊天框据此标注“仅本会话”并提供“恢复默认”。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionPermissionState {
    pub preset: Option<String>,
    pub scope: &'static str,
    pub global_preset: Option<String>,
}

#[tauri::command]
pub fn get_session_permission_state(
    session_id: Option<String>,
    state: State<'_, GuiState>,
) -> Result<SessionPermissionState, String> {
    let global_preset = get_global_permission_preset()?;
    let session_override = session_id
        .as_deref()
        .and_then(poem_gui_core::runtime::session_permission_override);
    Ok(match session_override {
        Some(value) => SessionPermissionState {
            preset: Some(value.preset_id),
            scope: "session",
            global_preset,
        },
        None => SessionPermissionState {
            preset: effective_permission_preset(session_id, &state)?,
            scope: "global",
            global_preset,
        },
    })
}

/// 聊天框里切换预设：只对当前会话生效，只存在于内存（重启后回落到设置页的全局默认）。
/// `preset` 为 `None` 表示清除覆盖。
#[tauri::command]
pub fn set_session_permission_preset(
    session_id: String,
    preset: Option<String>,
) -> Result<(), String> {
    let session_id = session_id.trim();
    if session_id.is_empty() {
        return Err("session id is required".into());
    }
    let value = match preset.as_deref() {
        None => None,
        Some(id) => {
            let definitions = crate::commands::permission_presets_store::read_definitions(
                &poem_config::loader::user_settings_file_path(),
            );
            let level =
                crate::commands::permission_presets_store::level_for_selection(&definitions, id)?;
            Some(poem_gui_core::runtime::SessionPermissionOverride {
                level,
                preset_id: id.to_string(),
            })
        }
    };
    poem_gui_core::runtime::set_session_permission_override(session_id, value);
    Ok(())
}

#[tauri::command]
pub fn set_permission_preset(
    preset: Option<String>,
    session_id: Option<String>,
    working_directory: Option<String>,
    state: State<'_, GuiState>,
) -> Result<(), String> {
    // `preset` 可以是内置档位，也可以是用户自定义预设的 id。真正写入并生效的永远是它对应的
    // 内置档位；自定义 id 只记录下来用于显示。
    let user_path = poem_config::loader::user_settings_file_path();
    let definitions = crate::commands::permission_presets_store::read_definitions(&user_path);
    let (level, selected_id) = match preset.as_deref() {
        None => (None, None),
        Some(id) => (
            Some(crate::commands::permission_presets_store::level_for_selection(&definitions, id)?),
            Some(id.to_string()),
        ),
    };
    // 档位是个人默认（用户级设置）：写入永远不需要工作区，也不会因为工作区取不到而失败。
    write_permission_preset(&user_path, level.as_deref())?;
    crate::commands::permission_presets_store::write_selected_id(
        &user_path,
        selected_id.as_deref(),
    )?;
    // 工作区本地文件里残留的旧档位会在合并时覆盖个人默认，所以有工作区时顺手清掉；
    // 这只是清理，没有工作区（或取不到）就跳过，不影响已经写好的个人默认。
    let workspace = working_directory
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            crate::commands::config::try_effective_config_for_session(session_id.as_deref(), &state)
                .ok()
                .map(|config| PathBuf::from(config.working_directory))
        })
        .filter(|path| !path.as_os_str().is_empty());
    if let Some(workspace) = workspace {
        let local_path = poem_config::loader::editable_local_settings_path(&workspace);
        if local_path != user_path {
            clear_workspace_permission_preset(&local_path)?;
        }
    }
    poem_config::clear_global_cache();
    poem_gui_core::runtime::bump_permission_config_epoch();
    Ok(())
}

/// 写入用户级档位。只改 `sandbox.permissionPreset` 与 GUI 附件限制，不动用户已有的
/// `permissionMode`、规则和其它沙箱字段；清除档位时一并移除该键，而不是写 null。
fn write_permission_preset(path: &Path, preset: Option<&str>) -> Result<(), String> {
    poem_config::commands::mutate_json_config_atomic(path, |root| {
        let sandbox = root
            .entry("sandbox")
            .or_insert_with(|| serde_json::json!({}));
        if !sandbox.is_object() {
            *sandbox = serde_json::json!({});
        }
        let sandbox = sandbox.as_object_mut().unwrap();
        match preset {
            Some(preset) => {
                sandbox.insert("permissionPreset".into(), serde_json::json!(preset));
            }
            None => {
                sandbox.remove("permissionPreset");
            }
        }
        // 选择档位意味着由档位决定审批；`dontAsk` 等收紧型模式会让档位不生效，
        // 这里只在存在旧的提权型模式时把它归位为 ask，避免“选了完全访问却被模式覆盖”。
        let mode = root
            .get("permissionMode")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
        if preset.is_some()
            && mode
                .as_deref()
                .is_some_and(|mode| mode != "ask" && mode != "default")
        {
            root.insert("permissionMode".into(), serde_json::json!("ask"));
        }
        if let Some(preset) = preset {
            let gui = root.entry("gui").or_insert_with(|| serde_json::json!({}));
            if !gui.is_object() {
                *gui = serde_json::json!({});
            }
            gui.as_object_mut().unwrap().insert(
                "attachment_access_restricted".into(),
                serde_json::json!(preset != "full_access"),
            );
        }
        Ok(())
    })
    .map_err(|error| error.to_string())
}

/// 移除工作区本地设置里的 `sandbox.permissionPreset`（文件不存在则什么都不做）。
fn clear_workspace_permission_preset(path: &Path) -> Result<(), String> {
    if !path.is_file() {
        return Ok(());
    }
    poem_config::commands::mutate_json_config_atomic(path, |root| {
        if let Some(sandbox) = root
            .get_mut("sandbox")
            .and_then(serde_json::Value::as_object_mut)
        {
            sandbox.remove("permissionPreset");
            if sandbox.is_empty() {
                root.remove("sandbox");
            }
        }
        Ok(())
    })
    .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn list_available_permission_tools(
    session_id: Option<String>,
    state: State<'_, GuiState>,
) -> Result<Vec<PermissionToolItem>, String> {
    let owned = GuiState {
        cron: state.cron.clone(),
        runtime: state.runtime.clone(),
        app_handle: state.app_handle.clone(),
        agent_bridge: state.agent_bridge.clone(),
    };
    tauri::async_runtime::spawn_blocking(move || {
        list_available_permission_tools_for_state(session_id, &owned)
    })
    .await
    .map_err(|error| error.to_string())?
}

fn list_available_permission_tools_for_state(
    session_id: Option<String>,
    state: &GuiState,
) -> Result<Vec<PermissionToolItem>, String> {
    // 工具清单需要一个运行时上下文来枚举（含 MCP）工具；会话取不到时回退到个人默认的工作目录，
    // 而不是让整个弹窗打不开。
    let mut config =
        crate::commands::config::try_effective_config_for_session(session_id.as_deref(), state)
            .or_else(|_| {
                crate::commands::config::config_for_workspace(&state.runtime.working_directory())
            })?;
    let working_directory = PathBuf::from(&config.working_directory);
    // “当前行为”只反映个人默认里的规则（本弹窗保存的就是这里），不混入项目规则；
    // 项目/托管规则在弹窗里单独只读展示。
    config.permission_rules = read_global_rules(&poem_config::loader::user_settings_file_path())?;
    let resolved = poem_config::load_runtime_config(
        &working_directory,
        None,
        poem_gui_core::query::cli_env_config_from_process(),
        poem_config::ConfigOverrides::default(),
    )
    .map_err(|error| error.to_string())?;
    config.sandbox = resolved
        .project
        .sandbox
        .clone()
        .unwrap_or_else(|| serde_json::json!({}));

    let default_behavior_for_runtime = runtime_default_permission_behavior(&working_directory)?;
    let mut context = crate::commands::config::cli_context_for_app_config(&config)?;
    let mcp_runtime = state.runtime.mcp_runtime_for_context(&context)?;
    context.mcp_runtime = mcp_runtime.clone();
    context.mcp_inspection_only = true;
    let runtime_session =
        poem_protocol::SessionId::new(session_id.as_deref().unwrap_or("gui-permission-settings"))
            .map_err(|error| error.to_string())?;
    let providers = mcp_runtime
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .active_provider_leases();
    let mut names = poem_cli::runtime::permission_tool_names(&context, &runtime_session, providers)
        .map_err(|error| error.to_string())?;
    names.extend(
        context
            .runtime_config
            .project
            .mcp_servers
            .keys()
            .map(|server| {
                format!(
                    "mcp__{}__*",
                    poem_mcp::naming::normalize_name_for_mcp(server)
                )
            }),
    );
    // Offline tools and wildcard rules remain editable even without a provider.
    names.extend(
        config
            .permission_rules
            .iter()
            .filter(|rule| rule.command_pattern.is_none())
            .map(|rule| rule.tool_name.clone()),
    );
    names.sort_by_key(|name| name.to_ascii_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    let mut tools = names
        .into_iter()
        .map(|name| {
            let mut default_behavior =
                if poem_cli::permissions::is_default_permission_allowlisted_tool(&name) {
                    "allow".to_string()
                } else {
                    default_behavior_for_runtime.clone()
                };
            if let Some(preset) = poem_cli::permission_presets::effective_preset_name(
                &resolved.project.permission_mode,
                Some(&config.sandbox),
            ) {
                default_behavior = poem_cli::permission_presets::preset_behavior(
                    preset,
                    &name,
                    &serde_json::json!({}),
                    &working_directory,
                )
                .as_str()
                .to_string();
            }
            // 使用与执行器完全一致的 deny > ask > allow 规则优先级。
            // 带 command_pattern 的规则依赖具体请求内容，不能在工具总览中静态套用。
            let mut allow = Vec::new();
            let mut deny = Vec::new();
            let mut ask = Vec::new();
            for rule in &config.permission_rules {
                if rule.command_pattern.is_some() {
                    continue;
                }
                let Some(serialized) = standard_permission_rule_string(rule) else {
                    continue;
                };
                match normalize_permission_behavior(&rule.behavior).as_str() {
                    "deny" => deny.push(serialized),
                    "allow" => allow.push(serialized),
                    _ => ask.push(serialized),
                }
            }
            let effect =
                poem_permission::evaluate_permission_rules(&allow, &deny, &ask, &name, None);
            let behavior = permission_tool_behavior(
                if poem_cli::permission_presets::effective_preset_name(
                    &resolved.project.permission_mode,
                    Some(&config.sandbox),
                )
                .is_some_and(|preset| preset != "dont_ask")
                    && effect != Some(poem_permission::PermissionEffect::Deny)
                {
                    None
                } else {
                    effect
                },
                &default_behavior,
            );
            PermissionToolItem {
                category: permission_tool_category(&name).to_string(),
                name,
                behavior,
                default_behavior,
            }
        })
        .collect::<Vec<_>>();

    tools.sort_by(|a, b| {
        a.category.cmp(&b.category).then_with(|| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        })
    });
    Ok(tools)
}

fn permission_tool_behavior(
    effect: Option<poem_permission::PermissionEffect>,
    default_behavior: &str,
) -> String {
    match effect {
        Some(poem_permission::PermissionEffect::Deny) => "deny".to_string(),
        Some(poem_permission::PermissionEffect::Ask) => "ask".to_string(),
        Some(poem_permission::PermissionEffect::Allow) => "allow".to_string(),
        None => default_behavior.to_string(),
    }
}

fn runtime_default_permission_behavior(working_directory: &Path) -> Result<String, String> {
    let mode = poem_config::load_runtime_config(
        working_directory,
        None,
        poem_gui_core::query::cli_env_config_from_process(),
        poem_config::ConfigOverrides::default(),
    )
    .map_err(|error| {
        t_with_params(
            "gui.loadPermissionRuntimeConfigFailed",
            &[("error", &error.to_string())],
        )
    })?
    .permission_mode;
    Ok(match mode.trim().to_ascii_lowercase().as_str() {
        "allow" | "allowall" | "allow-all" | "bypass" | "bypasspermissions" | "yolo" => "allow",
        "deny" | "denyall" | "deny-all" | "dontask" => "deny",
        _ => "ask",
    }
    .to_string())
}

fn permission_tool_category(tool_name: &str) -> String {
    let lower = tool_name.to_ascii_lowercase();
    if lower.contains("bash")
        || lower.contains("shell")
        || lower.contains("command")
        || lower.contains("exec")
    {
        t_with_params("gui.permissionCategoryCommandExecution", &[])
    } else if lower.contains("write")
        || lower.contains("edit")
        || lower.contains("delete")
        || lower.contains("move")
        || lower.contains("patch")
        || lower.contains("create")
    {
        t_with_params("gui.permissionCategoryFileModification", &[])
    } else if lower.contains("read")
        || lower.contains("grep")
        || lower.contains("glob")
        || lower.contains("search")
        || lower.contains("list")
        || lower.contains("find")
    {
        t_with_params("gui.permissionCategoryReadSearch", &[])
    } else if lower.contains("web")
        || lower.contains("fetch")
        || lower.contains("http")
        || lower.contains("mcp")
    {
        t_with_params("gui.permissionCategoryNetworkMcp", &[])
    } else if lower.contains("agent") || lower.contains("task") || lower.contains("team") {
        t_with_params("gui.permissionCategoryAgentTask", &[])
    } else {
        t_with_params("gui.permissionCategoryOtherTools", &[])
    }
}

// ---------------------------------------------------------------------------
// 个人默认（全局）规则与预设导入导出
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct PresetImportResult {
    pub presets: Vec<crate::commands::permission_presets_store::PermissionPresetDefinition>,
    pub summary: crate::commands::permission_presets_store::ImportSummary,
}

#[tauri::command]
pub fn export_permission_presets() -> Result<String, String> {
    crate::commands::permission_presets_store::export_json(
        &crate::commands::permission_presets_store::read_definitions(
            &poem_config::loader::user_settings_file_path(),
        ),
    )
}

#[tauri::command]
pub fn import_permission_presets(content: String) -> Result<PresetImportResult, String> {
    use crate::commands::permission_presets_store as store;
    let user_path = poem_config::loader::user_settings_file_path();
    let imported = store::parse_import(&content)?;
    let (merged, summary) = store::merge_imported(store::read_definitions(&user_path), imported)?;
    let presets = store::write_definitions(&user_path, merged)?;
    poem_config::clear_global_cache();
    Ok(PresetImportResult { presets, summary })
}

fn is_command_rule(rule: &PermissionRule) -> bool {
    rule.command_pattern
        .as_deref()
        .is_some_and(|pattern| !pattern.trim().is_empty())
}

/// 读取个人默认（用户级设置文件）里的规则；文件不存在视为没有规则。
fn read_global_rules(path: &Path) -> Result<Vec<PermissionRule>, String> {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    let root =
        poem_config::loader::decode_settings_overlay(&raw).map_err(|error| error.to_string())?;
    let list = |key: &str| -> Vec<String> {
        root.get("permissions")
            .and_then(|permissions| permissions.get(key))
            .and_then(serde_json::Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    let permissions = poem_config::PermissionsConfig {
        allow: list("allow"),
        deny: list("deny"),
        ask: list("ask"),
        ..Default::default()
    };
    let mut rules = Vec::new();
    apply_standard_permissions(&mut rules, &permissions);
    Ok(rules)
}

/// 只替换某一类规则（`tool` = 不带命令模式的工具规则，`command` = 终端命令规则），
/// 另一类原样保留，所以两个编辑弹窗互不覆盖。
fn rewrite_global_rules(
    path: &Path,
    kind: &str,
    edited: Vec<PermissionRule>,
) -> Result<(), String> {
    let want_command = match kind {
        "command" => true,
        "tool" => false,
        other => return Err(format!("未知的规则类别：{other}")),
    };
    let mut merged: Vec<PermissionRule> = read_global_rules(path)?
        .into_iter()
        .filter(|rule| is_command_rule(rule) != want_command)
        .collect();
    merged.extend(
        edited
            .into_iter()
            .filter(|rule| is_command_rule(rule) == want_command),
    );
    let (allow, deny, ask) = standard_permission_rule_sets(&merged);
    poem_config::commands::replace_permission_rule_sets(path, &allow, &deny, &ask)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

// ---------------------------------------------------------------------------
// 终端命令规则：独立于预设，按项目路径分组
// ---------------------------------------------------------------------------

/// 一个项目路径及其终端命令规则的概况。
#[derive(Debug, Clone, Serialize)]
pub struct ProjectTerminalRules {
    pub path: String,
    /// 路径是否仍然存在（项目被删除或移动后为 false，此时只读，不会被悄悄重建）。
    pub exists: bool,
    pub rule_count: usize,
    /// 是否是当前工作目录。
    pub current: bool,
    /// 项目是否被用户显式信任。未信任时，项目里的“允许”规则在运行时会被忽略（只有询问/拒绝生效）。
    pub trusted: bool,
    /// 信任是否直接记录在这个项目上。为 false 且 `trusted` 为 true 时，信任继承自 `trust_inherited_from`。
    pub trust_direct: bool,
    /// 信任继承自哪个上级目录；只在继承时有值。
    pub trust_inherited_from: Option<String>,
}

fn normalize_project_key(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches(['/', '\\']);
    if cfg!(windows) {
        trimmed.replace('/', "\\").to_ascii_lowercase()
    } else {
        trimmed.to_string()
    }
}

/// 某个项目里终端命令规则的存放文件（也是弹窗“始终允许”写入的文件）。
fn project_rules_file(project: &Path) -> PathBuf {
    poem_config::loader::editable_local_settings_path(project)
}

fn read_project_terminal_rules(project: &Path) -> Result<Vec<PermissionRule>, String> {
    Ok(read_global_rules(&project_rules_file(project))?
        .into_iter()
        .filter(is_command_rule)
        .collect())
}

/// 校验项目路径：必须是已存在的目录，防止通过伪造路径往任意位置写设置文件。
fn existing_project_dir(path: &str) -> Result<PathBuf, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("项目路径不能为空".to_string());
    }
    let dir = PathBuf::from(trimmed);
    if !dir.is_dir() {
        return Err(format!("项目路径不存在：{trimmed}"));
    }
    Ok(dir)
}

/// 从会话工作目录和当前工作目录得到去重后的项目列表（纯函数，便于测试）。
/// 当前工作目录排第一；同一目录的不同写法（大小写、斜杠、结尾分隔符）只算一个。
fn collect_project_paths(session_dirs: &[String], current: Option<&str>) -> Vec<(String, bool)> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out: Vec<(String, bool)> = Vec::new();
    let current_key = current.map(normalize_project_key);
    let candidates = current
        .into_iter()
        .chain(session_dirs.iter().map(String::as_str));
    for path in candidates {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            continue;
        }
        let key = normalize_project_key(trimmed);
        if seen.insert(key.clone()) {
            out.push((
                trimmed.to_string(),
                current_key.as_deref() == Some(key.as_str()),
            ));
        }
    }
    out
}

#[tauri::command]
pub fn list_terminal_rule_projects(
    state: State<'_, GuiState>,
) -> Result<Vec<ProjectTerminalRules>, String> {
    let current = state.runtime.working_directory().display().to_string();
    let session_dirs: Vec<String> = state
        .runtime
        .session_handler
        .list_summaries_across_workspaces()
        .into_iter()
        .filter_map(|summary| summary.working_directory)
        .collect();
    Ok(collect_project_paths(&session_dirs, Some(&current))
        .into_iter()
        .map(|(path, is_current)| {
            let dir = PathBuf::from(&path);
            let exists = dir.is_dir();
            let rule_count = if exists {
                read_project_terminal_rules(&dir)
                    .map(|rules| rules.len())
                    .unwrap_or(0)
            } else {
                0
            };
            let state = if exists {
                poem_config::workspace_trust::workspace_trust_state_at(
                    &dir,
                    &poem_config::workspace_trust::global_config_path(),
                )
                .unwrap_or(poem_config::workspace_trust::WorkspaceTrustState {
                    trusted: false,
                    direct: false,
                    inherited_from: None,
                    revoked: false,
                })
            } else {
                poem_config::workspace_trust::WorkspaceTrustState {
                    trusted: false,
                    direct: false,
                    inherited_from: None,
                    revoked: false,
                }
            };
            ProjectTerminalRules {
                path,
                exists,
                rule_count,
                current: is_current,
                trusted: state.trusted,
                trust_direct: state.direct,
                trust_inherited_from: state.inherited_from,
            }
        })
        .collect())
}

/// 用户在界面上明确点击“信任此项目”后才会调用：把项目写入全局信任记录。
/// 信任会让项目里的“允许”规则、额外目录等真正生效，所以必须是用户的显式动作，且路径必须存在。
#[tauri::command]
pub fn trust_project(project: String) -> Result<(), String> {
    let dir = existing_project_dir(&project)?;
    poem_config::workspace_trust::trust_workspace(&dir).map_err(|error| error.to_string())?;
    poem_config::clear_global_cache();
    poem_gui_core::runtime::bump_permission_config_epoch();
    Ok(())
}

/// 用户在界面上明确点击“取消信任”：只取消这一个项目，不影响其它项目。
/// 取消后，该项目里的“允许”规则、额外目录等立刻不再生效（只剩询问/拒绝）。
/// 路径可以已经不存在：项目被删除后也应该能撤销它的信任记录。
#[tauri::command]
pub fn untrust_project(project: String) -> Result<(), String> {
    let trimmed = project.trim();
    if trimmed.is_empty() {
        return Err("project path is empty".to_string());
    }
    poem_config::workspace_trust::untrust_workspace(std::path::Path::new(trimmed))
        .map_err(|error| error.to_string())?;
    poem_config::clear_global_cache();
    poem_gui_core::runtime::bump_permission_config_epoch();
    Ok(())
}

/// 手动添加一个项目路径（没有开过会话的项目也能预先配置）。路径必须是已存在的目录；
/// 返回规范化后的路径。添加本身不写任何文件，只有保存规则时才会写。
#[tauri::command]
pub fn validate_project_path(path: String) -> Result<String, String> {
    let dir = existing_project_dir(&path)?;
    Ok(std::fs::canonicalize(&dir)
        .map(|resolved| {
            // Windows 的规范化路径带 `\\?\` 前缀，界面上不需要。
            resolved
                .display()
                .to_string()
                .trim_start_matches(r"\\?\")
                .to_string()
        })
        .unwrap_or_else(|_| dir.display().to_string()))
}

#[tauri::command]
pub fn list_project_terminal_rules(project: String) -> Result<Vec<PermissionRule>, String> {
    read_project_terminal_rules(&existing_project_dir(&project)?)
}

/// 只替换该项目里的终端命令规则；同一文件里的工具规则和其它设置原样保留。
#[tauri::command]
pub fn save_project_terminal_rules(
    project: String,
    rules: Vec<PermissionRule>,
) -> Result<(), String> {
    let dir = existing_project_dir(&project)?;
    rewrite_global_rules(&project_rules_file(&dir), "command", rules)?;
    poem_config::clear_global_cache();
    poem_gui_core::runtime::bump_permission_config_epoch();
    Ok(())
}

/// 迁移结果。
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct LegacyMigrationReport {
    /// 个人默认里发现的终端命令规则数量。
    pub found: usize,
    /// 已搬到目标项目的数量（含目标里本来就有而被去重的）。
    pub moved: usize,
    /// 目标项目路径；没有可用项目时为 None（此时什么都没动）。
    pub target: Option<String>,
}

/// 以前版本把终端命令规则存在个人默认里。这里把它们搬到 `project`，之后个人默认只保留工具规则。
///
/// 安全顺序：先合并写入目标项目并读回确认每一条都在，**确认之后**才从个人默认删除；
/// 任何一步失败都不删除，规则留在原处继续生效，不会丢失。
fn migrate_legacy_terminal_rules(
    user_file: &Path,
    project: &Path,
) -> Result<LegacyMigrationReport, String> {
    let legacy: Vec<PermissionRule> = read_global_rules(user_file)?
        .into_iter()
        .filter(is_command_rule)
        .collect();
    let mut report = LegacyMigrationReport {
        found: legacy.len(),
        ..Default::default()
    };
    if legacy.is_empty() {
        return Ok(report);
    }
    let project_file = project_rules_file(project);
    // 个人默认文件本身就是该项目的规则文件时（例如安装目录），没有“搬”的意义。
    if project_file == user_file {
        return Ok(report);
    }
    let key = |rule: &PermissionRule| {
        format!(
            "{}|{}|{}",
            rule.tool_name.to_ascii_lowercase(),
            rule.command_pattern.as_deref().unwrap_or(""),
            rule.behavior
        )
    };
    let mut merged = read_project_terminal_rules(project)?;
    let existing: std::collections::BTreeSet<String> = merged.iter().map(key).collect();
    merged.extend(
        legacy
            .iter()
            .filter(|rule| !existing.contains(&key(rule)))
            .cloned(),
    );
    rewrite_global_rules(&project_file, "command", merged)?;
    // 读回确认：目标里必须包含迁移的每一条，否则不删除原处。
    let after: std::collections::BTreeSet<String> = read_project_terminal_rules(project)?
        .iter()
        .map(key)
        .collect();
    if !legacy.iter().all(|rule| after.contains(&key(rule))) {
        return Err("迁移校验失败：目标项目里缺少部分规则，已保留个人默认里的原规则".to_string());
    }
    rewrite_global_rules(user_file, "command", Vec::new())?;
    report.moved = legacy.len();
    report.target = Some(project.display().to_string());
    Ok(report)
}

/// 启动或打开设置页时调用：把个人默认里残留的终端命令规则迁移到当前项目（没有则什么都不做）。
#[tauri::command]
pub fn migrate_legacy_terminal_rules_to_current_project(
    state: State<'_, GuiState>,
) -> Result<LegacyMigrationReport, String> {
    let project = state.runtime.working_directory();
    if project.as_os_str().is_empty() || !project.is_dir() {
        return Ok(LegacyMigrationReport::default());
    }
    let report =
        migrate_legacy_terminal_rules(&poem_config::loader::user_settings_file_path(), &project)?;
    if report.moved > 0 {
        poem_config::clear_global_cache();
        poem_gui_core::runtime::bump_permission_config_epoch();
    }
    Ok(report)
}

/// 项目/托管层里与个人默认并存的规则（只读展示）。只来自工作区和托管来源，不含个人默认。
#[derive(Debug, Clone, Serialize)]
pub struct ProjectRuleView {
    #[serde(flatten)]
    pub rule: PermissionRule,
    /// 规则来自哪个文件或来源。
    pub source: String,
}

/// 只读：列出项目/托管来源里的规则，让用户知道哪些规则会与个人默认叠加（尤其是项目里的拒绝规则）。
/// 读取个人默认不需要工作区；只有这个“项目规则”视图才需要它，并且没有工作区时返回空列表。
#[tauri::command]
pub fn list_project_permission_rules(
    session_id: Option<String>,
    state: State<'_, GuiState>,
) -> Result<Vec<ProjectRuleView>, String> {
    let Ok(config) =
        crate::commands::config::try_effective_config_for_session(session_id.as_deref(), &state)
    else {
        return Ok(Vec::new());
    };
    let workspace = config.working_directory;
    if workspace.trim().is_empty() {
        return Ok(Vec::new());
    }
    project_rules_for_workspace(Path::new(&workspace))
}

fn project_rules_for_workspace(workspace: &Path) -> Result<Vec<ProjectRuleView>, String> {
    let resolved = poem_config::load_runtime_config(
        workspace,
        None,
        poem_gui_core::query::cli_env_config_from_process(),
        Default::default(),
    )
    .map_err(|error| error.to_string())?;
    let user_settings = poem_config::loader::user_settings_file_path();
    let mut out = Vec::new();
    for source in &resolved.settings_sources {
        // 个人默认在编辑弹窗里单独管理，这里只列其它来源。
        if source
            .path
            .as_ref()
            .is_some_and(|path| path == &user_settings)
        {
            continue;
        }
        let mut rules = Vec::new();
        apply_standard_permissions(&mut rules, &source.config.permissions);
        let label = source
            .path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| source.source.as_str().to_string());
        out.extend(rules.into_iter().map(|rule| ProjectRuleView {
            rule,
            source: label.clone(),
        }));
    }
    Ok(out)
}

#[tauri::command]
pub fn list_global_permission_rules() -> Result<Vec<PermissionRule>, String> {
    read_global_rules(&poem_config::loader::user_settings_file_path())
}

#[tauri::command]
pub fn save_global_permission_rules(
    kind: String,
    rules: Vec<PermissionRule>,
) -> Result<(), String> {
    rewrite_global_rules(
        &poem_config::loader::user_settings_file_path(),
        &kind,
        rules,
    )?;
    poem_config::clear_global_cache();
    poem_gui_core::runtime::bump_permission_config_epoch();
    Ok(())
}

#[tauri::command]
pub fn save_permission_rules_to_source(
    rules: Vec<PermissionRule>,
    source: Option<String>,
    working_directory: Option<String>,
) -> Result<(), String> {
    let working_directory = working_directory
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let resolved = poem_config::load_runtime_config(
        &working_directory,
        None,
        poem_gui_core::query::cli_env_config_from_process(),
        poem_config::ConfigOverrides::default(),
    )
    .map_err(|error| {
        t_with_params(
            "gui.loadPermissionConfigFailed",
            &[("error", &error.to_string())],
        )
    })?;
    let source = match source.as_deref() {
        None => poem_config::PermissionSettingsSource::UserSettings,
        Some(value) => poem_config::PermissionSettingsSource::parse(value)
            .ok_or_else(|| format!("invalid permission settings source: {value}"))?,
    };
    let persistence = poem_config::permission_persistence_for_source(&resolved, source)
        .ok_or_else(|| {
            t_with_params(
                "gui.noWritablePermissionConfigSource",
                &[("source", source.as_str())],
            )
        })?;
    let (allow, deny, ask) = standard_permission_rule_sets(&rules);
    persistence
        .replace_rule_set(poem_config::PermissionRuleSet::new(allow, deny, ask))
        .map_err(|error| error.to_string())?;
    poem_config::clear_global_cache();
    poem_gui_core::runtime::bump_permission_config_epoch();
    Ok(())
}
#[cfg(test)]
mod global_preset_tests {
    use super::*;

    #[test]
    fn global_preset_is_read_from_the_user_file_without_any_workspace() {
        let _lock = crate::commands::config::tests::CONFIG_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        // 文件不存在：没有档位。
        assert_eq!(global_permission_preset_at(&path).unwrap(), None);
        std::fs::write(&path, r#"{"sandbox":{"permissionPreset":"risk_only"}}"#).unwrap();
        assert_eq!(
            global_permission_preset_at(&path).unwrap().as_deref(),
            Some("risk_only")
        );
        // 提权型模式等同完全访问；dontAsk 压过一切。
        std::fs::write(&path, r#"{"permissionMode":"bypassPermissions"}"#).unwrap();
        assert_eq!(
            global_permission_preset_at(&path).unwrap().as_deref(),
            Some("full_access")
        );
        std::fs::write(
            &path,
            r#"{"permissionMode":"dontAsk","sandbox":{"permissionPreset":"full_access"}}"#,
        )
        .unwrap();
        assert_eq!(
            global_permission_preset_at(&path).unwrap().as_deref(),
            Some("dont_ask")
        );
        // 文件损坏：返回错误而不是悄悄当作没有档位。
        std::fs::write(&path, "{not json").unwrap();
        assert!(global_permission_preset_at(&path).is_err());
    }

    #[test]
    fn a_custom_preset_alias_is_shown_only_when_its_level_matches() {
        let _lock = crate::commands::config::tests::CONFIG_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(
            &path,
            r#"{"permissionPresetDefinitions":[
                {"id":"ask_external","name":"","description":"","level":"ask_external","builtin":true},
                {"id":"risk_only","name":"","description":"","level":"risk_only","builtin":true},
                {"id":"full_access","name":"","description":"","level":"full_access","builtin":true},
                {"id":"mine","name":"我的","description":"","level":"risk_only","builtin":false}],
              "sandbox":{"permissionPreset":"risk_only","permissionPresetId":"mine"}}"#,
        )
        .unwrap();
        assert_eq!(
            global_permission_preset_at(&path).unwrap().as_deref(),
            Some("mine")
        );
        // 档位被别处改成别的级别：不再显示与真实权限不符的名字。
        std::fs::write(
            &path,
            r#"{"sandbox":{"permissionPreset":"full_access","permissionPresetId":"mine"}}"#,
        )
        .unwrap();
        assert_eq!(
            global_permission_preset_at(&path).unwrap().as_deref(),
            Some("full_access")
        );
    }
}

#[cfg(test)]
mod global_rule_runtime_tests {
    use super::*;

    fn rule(tool: &str, pattern: Option<&str>, behavior: &str) -> PermissionRule {
        PermissionRule {
            id: format!("{tool}-{behavior}"),
            terminal: None,
            tool_name: tool.into(),
            behavior: behavior.into(),
            command_pattern: pattern.map(str::to_string),
            hard_deny: behavior == "deny",
        }
    }

    /// 写到个人默认的规则要在运行时真正生效：允许规则不受“项目未信任”影响，
    /// 而项目里的 deny 仍然优先于个人默认的 allow。
    #[test]
    fn rules_saved_to_personal_defaults_take_effect_at_runtime() {
        crate::commands::config::tests::with_isolated_config_home(|home, workspace| {
            std::fs::create_dir_all(home).unwrap();
            let user = home.join("settings.json");
            rewrite_global_rules(&user, "tool", vec![rule("WebSearch", None, "allow")]).unwrap();
            rewrite_global_rules(
                &user,
                "command",
                vec![rule("Bash", Some("npm run:*"), "allow")],
            )
            .unwrap();
            poem_config::clear_global_cache();
            // 项目未被信任：项目自己的 allow 会被丢弃，但个人默认的 allow 必须保留。
            std::fs::create_dir_all(workspace.join(".poem")).unwrap();
            std::fs::write(
                workspace.join(".poem/settings.json"),
                r#"{"permissions":{"allow":["Glob"],"deny":["Bash(rm:*)"]}}"#,
            )
            .unwrap();
            poem_config::clear_global_cache();
            let resolved = poem_config::load_runtime_config(
                workspace,
                None,
                poem_gui_core::query::cli_env_config_from_process(),
                poem_config::ConfigOverrides {
                    trust_project_settings: Some(false),
                    ..Default::default()
                },
            )
            .unwrap();
            let permissions = &resolved.project.permissions;
            assert!(
                permissions.allow.iter().any(|item| item == "WebSearch"),
                "{permissions:?}"
            );
            assert!(
                permissions
                    .allow
                    .iter()
                    .any(|item| item == "Bash(npm run:*)"),
                "{permissions:?}"
            );
            assert!(
                !permissions.allow.iter().any(|item| item == "Glob"),
                "未信任项目的 allow 应被丢弃"
            );
            assert!(
                permissions.deny.iter().any(|item| item == "Bash(rm:*)"),
                "项目的 deny 仍然生效"
            );
        });
    }
}

#[cfg(test)]
mod project_terminal_rule_tests {
    use super::*;

    fn rule(pattern: &str, behavior: &str) -> PermissionRule {
        PermissionRule {
            id: format!("r-{pattern}"),
            terminal: None,
            tool_name: "Bash".into(),
            behavior: behavior.into(),
            command_pattern: Some(pattern.into()),
            hard_deny: behavior == "deny",
        }
    }

    #[test]
    fn project_list_is_deduplicated_and_marks_the_current_one() {
        let dirs = vec![
            "D:\\work\\a".to_string(),
            "d:/work/a/".to_string(), // 同一目录的不同写法
            "D:\\work\\b".to_string(),
            "  ".to_string(),
        ];
        let out = collect_project_paths(&dirs, Some("D:\\work\\b"));
        assert_eq!(out.len(), 2, "{out:?}");
        assert!(out[0].1, "当前工作目录排第一并标记");
        assert!(out.iter().any(|(path, _)| path.contains('a')));
    }

    #[test]
    fn rules_are_saved_per_project_and_do_not_leak_between_projects() {
        crate::commands::config::tests::with_isolated_config_home(|home, workspace| {
            std::fs::create_dir_all(home).unwrap();
            let (a, b) = (workspace.join("a"), workspace.join("b"));
            std::fs::create_dir_all(&a).unwrap();
            std::fs::create_dir_all(&b).unwrap();
            let (a_s, b_s) = (a.display().to_string(), b.display().to_string());
            save_project_terminal_rules(a_s.clone(), vec![rule("npm run:*", "ask")]).unwrap();
            save_project_terminal_rules(b_s.clone(), vec![rule("rm:*", "deny")]).unwrap();
            assert_eq!(
                list_project_terminal_rules(a_s.clone()).unwrap()[0]
                    .command_pattern
                    .as_deref(),
                Some("npm run:*")
            );
            assert_eq!(
                list_project_terminal_rules(b_s.clone()).unwrap()[0]
                    .command_pattern
                    .as_deref(),
                Some("rm:*")
            );
            // 清空 a 只清 a，不动 b。
            save_project_terminal_rules(a_s.clone(), Vec::new()).unwrap();
            assert!(list_project_terminal_rules(a_s).unwrap().is_empty());
            assert_eq!(list_project_terminal_rules(b_s).unwrap().len(), 1);
        });
    }

    fn load_for(project: &Path, trusted: Option<bool>) -> poem_config::ResolvedConfig {
        poem_config::load_runtime_config(
            project,
            None,
            poem_gui_core::query::cli_env_config_from_process(),
            poem_config::ConfigOverrides {
                trust_project_settings: trusted,
                ..Default::default()
            },
        )
        .unwrap()
    }

    /// 端到端：在项目里保存的终端规则写在 `.poem/settings.local.json`（由本机写入，不是仓库共享的），
    /// 用该项目的工作目录加载运行时配置后，deny / ask / allow **都**生效，不依赖项目是否被信任。
    /// 对照：同样的 allow 如果写在仓库共享的 `.poem/settings.json`，项目未被信任时会被丢弃。
    #[test]
    fn project_terminal_rules_reach_the_runtime_regardless_of_trust() {
        crate::commands::config::tests::with_isolated_config_home(|home, workspace| {
            std::fs::create_dir_all(home).unwrap();
            let project = workspace.to_string_lossy().to_string();
            save_project_terminal_rules(
                project,
                vec![
                    rule("npm run:*", "allow"),
                    rule("rm:*", "deny"),
                    rule("git push:*", "ask"),
                ],
            )
            .unwrap();
            poem_config::clear_global_cache();
            for trusted in [Some(false), Some(true)] {
                poem_config::clear_global_cache();
                let permissions = load_for(workspace, trusted).project.permissions;
                assert!(
                    permissions.deny.iter().any(|item| item == "Bash(rm:*)"),
                    "{trusted:?} {permissions:?}"
                );
                assert!(
                    permissions
                        .ask
                        .iter()
                        .any(|item| item == "Bash(git push:*)"),
                    "{trusted:?} {permissions:?}"
                );
                assert!(
                    permissions
                        .allow
                        .iter()
                        .any(|item| item == "Bash(npm run:*)"),
                    "本地文件里的 allow 不受信任影响（trusted={trusted:?}）: {permissions:?}"
                );
            }

            // 对照：共享的 settings.json 里的 allow，未信任时被丢弃，信任后生效。
            let other = workspace.join("shared");
            std::fs::create_dir_all(other.join(".poem")).unwrap();
            std::fs::write(
                other.join(".poem/settings.json"),
                r#"{"permissions":{"allow":["Bash(make:*)"],"deny":[],"ask":[]}}"#,
            )
            .unwrap();
            poem_config::clear_global_cache();
            assert!(
                !load_for(&other, Some(false))
                    .project
                    .permissions
                    .allow
                    .iter()
                    .any(|item| item == "Bash(make:*)")
            );
            poem_config::clear_global_cache();
            assert!(
                load_for(&other, Some(true))
                    .project
                    .permissions
                    .allow
                    .iter()
                    .any(|item| item == "Bash(make:*)")
            );
        });
    }

    /// 真实的信任记录：用户显式信任后，`list_terminal_rule_projects` 使用的判断变为已信任，
    /// 而且信任只对该项目（及其子目录）生效，不泄漏给兄弟目录。
    #[test]
    fn trusting_a_project_is_explicit_and_scoped() {
        crate::commands::config::tests::with_isolated_config_home(|home, workspace| {
            std::fs::create_dir_all(home).unwrap();
            let a = workspace.join("a");
            let b = workspace.join("b");
            std::fs::create_dir_all(&a).unwrap();
            std::fs::create_dir_all(&b).unwrap();
            assert!(!poem_config::workspace_trust::is_workspace_trusted(&a));
            trust_project(a.display().to_string()).unwrap();
            assert!(poem_config::workspace_trust::is_workspace_trusted(&a));
            assert!(poem_config::workspace_trust::is_workspace_trusted(
                &a.join("sub")
            ));
            assert!(
                !poem_config::workspace_trust::is_workspace_trusted(&b),
                "信任不能泄漏给兄弟目录"
            );
            // 不存在的路径不能被信任。
            assert!(trust_project(workspace.join("ghost").display().to_string()).is_err());
            // 取消信任只影响这一个项目；再信任 b 后互不牵连。
            trust_project(b.display().to_string()).unwrap();
            untrust_project(a.display().to_string()).unwrap();
            assert!(!poem_config::workspace_trust::is_workspace_trusted(&a));
            assert!(
                poem_config::workspace_trust::is_workspace_trusted(&b),
                "取消 a 不能影响 b"
            );
            assert!(untrust_project("   ".into()).is_err());
        });
    }

    #[test]
    fn validating_a_project_path_requires_an_existing_directory() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("p");
        std::fs::create_dir_all(&dir).unwrap();
        let resolved = validate_project_path(dir.display().to_string()).unwrap();
        assert!(!resolved.starts_with(r"\\?\"), "{resolved}");
        assert!(validate_project_path(root.path().join("none").display().to_string()).is_err());
        assert!(validate_project_path("   ".into()).is_err());
        // 文件不是项目目录。
        let file = root.path().join("f.txt");
        std::fs::write(&file, "x").unwrap();
        assert!(validate_project_path(file.display().to_string()).is_err());
    }

    #[test]
    fn legacy_terminal_rules_move_to_the_project_and_tool_rules_stay() {
        let _lock = crate::commands::config::tests::CONFIG_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = tempfile::tempdir().unwrap();
        let user = root.path().join("user-settings.json");
        let project = root.path().join("proj");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            &user,
            r#"{"theme":"dark","permissions":{"allow":["WebSearch","Bash(npm run:*)"],"deny":["Bash(rm:*)"],"ask":[]}}"#,
        )
        .unwrap();
        // 目标里已经有一条相同的规则：应当去重而不是重复。
        save_project_terminal_rules(
            project.display().to_string(),
            vec![rule("npm run:*", "allow")],
        )
        .unwrap();

        let report = migrate_legacy_terminal_rules(&user, &project).unwrap();
        assert_eq!((report.found, report.moved), (2, 2));
        let moved: Vec<String> = list_project_terminal_rules(project.display().to_string())
            .unwrap()
            .into_iter()
            .map(|r| format!("{}:{}", r.command_pattern.unwrap(), r.behavior))
            .collect();
        assert_eq!(
            moved
                .iter()
                .filter(|item| item.starts_with("npm run:*"))
                .count(),
            1,
            "{moved:?}"
        );
        assert!(
            moved.iter().any(|item| item.starts_with("rm:*")),
            "{moved:?}"
        );
        // 个人默认：终端规则没了，工具规则和其它设置还在。
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&user).unwrap()).unwrap();
        assert_eq!(raw["theme"], "dark");
        assert_eq!(
            raw["permissions"]["allow"],
            serde_json::json!(["WebSearch"])
        );
        assert_eq!(raw["permissions"]["deny"], serde_json::json!([]));
        // 再迁移一次：没有东西可搬，幂等。
        assert_eq!(
            migrate_legacy_terminal_rules(&user, &project).unwrap(),
            LegacyMigrationReport::default()
        );
    }

    #[test]
    fn legacy_migration_never_deletes_the_original_when_the_target_cannot_be_written() {
        let _lock = crate::commands::config::tests::CONFIG_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = tempfile::tempdir().unwrap();
        let user = root.path().join("user-settings.json");
        std::fs::write(
            &user,
            r#"{"permissions":{"allow":["Bash(ls:*)"],"deny":[],"ask":[]}}"#,
        )
        .unwrap();
        // 目标的规则文件位置被一个同名目录占住，写入必然失败。
        let project = root.path().join("proj");
        let blocker = project_rules_file(&project);
        std::fs::create_dir_all(&blocker).unwrap();
        let before = std::fs::read_to_string(&user).unwrap();
        assert!(migrate_legacy_terminal_rules(&user, &project).is_err());
        assert_eq!(
            std::fs::read_to_string(&user).unwrap(),
            before,
            "失败时个人默认里的规则必须原样保留"
        );
    }

    #[test]
    fn missing_or_empty_project_paths_are_rejected_without_creating_anything() {
        let root = tempfile::tempdir().unwrap();
        let ghost = root.path().join("does-not-exist");
        let ghost_s = ghost.display().to_string();
        assert!(save_project_terminal_rules(ghost_s.clone(), vec![rule("x:*", "ask")]).is_err());
        assert!(list_project_terminal_rules(ghost_s).is_err());
        assert!(!ghost.exists(), "不能为不存在的项目悄悄创建目录");
        assert!(save_project_terminal_rules("  ".into(), Vec::new()).is_err());
    }

    #[test]
    fn saving_terminal_rules_keeps_tool_rules_and_other_settings_in_the_same_file() {
        let _lock = crate::commands::config::tests::CONFIG_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("p");
        std::fs::create_dir_all(&project).unwrap();
        let file = project_rules_file(&project);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            &file,
            r#"{"theme":"dark","permissions":{"allow":["WebSearch"],"deny":[],"ask":[]}}"#,
        )
        .unwrap();
        save_project_terminal_rules(project.display().to_string(), vec![rule("ls:*", "allow")])
            .unwrap();
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(raw["theme"], "dark");
        let allow: Vec<&str> = raw["permissions"]["allow"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item.as_str())
            .collect();
        assert!(allow.contains(&"WebSearch"), "工具规则必须保留: {allow:?}");
        assert!(allow.iter().any(|item| item.contains("ls")), "{allow:?}");
    }
}

#[cfg(test)]
mod global_rule_tests {
    use super::*;

    fn rule(tool: &str, pattern: Option<&str>, behavior: &str) -> PermissionRule {
        PermissionRule {
            id: format!("{tool}-{behavior}"),
            terminal: None,
            tool_name: tool.into(),
            behavior: behavior.into(),
            command_pattern: pattern.map(str::to_string),
            hard_deny: behavior == "deny",
        }
    }

    #[test]
    fn saving_one_kind_keeps_the_other_and_other_settings() {
        let _lock = crate::commands::config::tests::CONFIG_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(
            &path,
            r#"{"theme":"dark","sandbox":{"permissionPreset":"risk_only"}}"#,
        )
        .unwrap();
        rewrite_global_rules(&path, "tool", vec![rule("WebSearch", None, "allow")]).unwrap();
        rewrite_global_rules(
            &path,
            "command",
            vec![rule("Bash", Some("npm run:*"), "ask")],
        )
        .unwrap();
        // 再改一次工具规则：终端规则必须还在。
        rewrite_global_rules(&path, "tool", vec![rule("Read", None, "deny")]).unwrap();
        let rules = read_global_rules(&path).unwrap();
        assert!(rules
            .iter()
            .any(|r| r.tool_name == "Bash" && r.command_pattern.as_deref() == Some("npm run:*")));
        assert!(
            rules
                .iter()
                .any(|r| r.tool_name == "Read" && r.behavior == "deny")
        );
        assert!(
            !rules.iter().any(|r| r.tool_name == "WebSearch"),
            "被替换的旧工具规则应当消失"
        );
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw["theme"], "dark");
        assert_eq!(raw["sandbox"]["permissionPreset"], "risk_only");
    }

    #[test]
    fn a_missing_file_has_no_rules_and_an_unknown_kind_is_rejected() {
        let _lock = crate::commands::config::tests::CONFIG_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.json");
        assert!(read_global_rules(&path).unwrap().is_empty());
        assert!(rewrite_global_rules(&path, "bogus", Vec::new()).is_err());
        // 工具类别不会混进带命令模式的规则，反之亦然。
        rewrite_global_rules(&path, "tool", vec![rule("Bash", Some("rm:*"), "deny")]).unwrap();
        assert!(read_global_rules(&path).unwrap().is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::MutexGuard;

    #[test]
    fn preset_patch_preserves_rules_and_sandbox_and_is_scoped_to_its_workspace() {
        let _lock = crate::commands::config::tests::CONFIG_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root =
            std::env::temp_dir().join(format!("permission-preset-patch-{}", uuid::Uuid::new_v4()));
        let first = root.join("one/.poem/settings.local.json");
        let second = root.join("two/.poem/settings.local.json");
        let original = serde_json::json!({
            "sandbox":{"enabled":true,"permissionPreset":"ask_external"},
            "permissions":{"deny":["mcp__cad__*"],"allow":["Read"],"ask":["Write"]},
            "gui":{"appearance":{"radius":7}}
        });
        for path in [&first, &second] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, original.to_string()).unwrap();
        }
        write_permission_preset(&first, Some("full_access")).unwrap();
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&first).unwrap()).unwrap();
        assert_eq!(saved["permissions"], original["permissions"]);
        assert_eq!(saved["sandbox"]["enabled"], true);
        assert_eq!(saved["sandbox"]["permissionPreset"], "full_access");
        assert_eq!(saved["gui"]["appearance"], original["gui"]["appearance"]);
        assert_eq!(saved["gui"]["attachment_access_restricted"], false);
        assert_eq!(
            std::fs::read_to_string(&second).unwrap(),
            original.to_string()
        );
        write_permission_preset(&first, None).unwrap();
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&first).unwrap()).unwrap();
        // 清除档位是删除该键，而不是写 null。
        assert!(saved["sandbox"].get("permissionPreset").is_none());
        assert_eq!(saved["sandbox"]["enabled"], true);
        assert_eq!(saved["permissions"], original["permissions"]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn preset_write_keeps_user_mode_and_only_resets_elevated_modes() {
        // 写配置会把备份放进当前配置目录（POEM_CONFIG_DIR）；其它测试会临时改写并删除它，必须持锁。
        let _lock = crate::commands::config::tests::CONFIG_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root =
            std::env::temp_dir().join(format!("permission-preset-mode-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let read = |path: &Path| -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
        };

        // 没有 permissionMode：不凭空写入。
        let none = root.join("none.json");
        write_permission_preset(&none, Some("risk_only")).unwrap();
        assert!(read(&none).get("permissionMode").is_none());

        // 已是 ask：保持不变。
        let ask = root.join("ask.json");
        std::fs::write(&ask, r#"{"permissionMode":"ask"}"#).unwrap();
        write_permission_preset(&ask, Some("risk_only")).unwrap();
        assert_eq!(read(&ask)["permissionMode"], "ask");

        // 提权型模式会让档位失效：归位为 ask。
        let bypass = root.join("bypass.json");
        std::fs::write(&bypass, r#"{"permissionMode":"bypassPermissions"}"#).unwrap();
        write_permission_preset(&bypass, Some("ask_external")).unwrap();
        assert_eq!(read(&bypass)["permissionMode"], "ask");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn clearing_workspace_preset_removes_only_the_preset() {
        let _lock = crate::commands::config::tests::CONFIG_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root =
            std::env::temp_dir().join(format!("permission-preset-clear-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let read = |path: &Path| -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
        };

        // 文件不存在：不创建文件。
        let missing = root.join("missing.json");
        clear_workspace_permission_preset(&missing).unwrap();
        assert!(!missing.exists());

        // 只有档位：沙箱对象随之移除，其它键保留。
        let only = root.join("only.json");
        std::fs::write(
            &only,
            r#"{"sandbox":{"permissionPreset":"full_access"},"permissions":{"allow":["Read"]}}"#,
        )
        .unwrap();
        clear_workspace_permission_preset(&only).unwrap();
        let saved = read(&only);
        assert!(saved.get("sandbox").is_none());
        assert_eq!(saved["permissions"]["allow"][0], "Read");

        // 沙箱里还有别的字段：只删档位键。
        let shared = root.join("shared.json");
        std::fs::write(
            &shared,
            r#"{"sandbox":{"permissionPreset":"risk_only","filesystem":{"denyRead":["/a"]}}}"#,
        )
        .unwrap();
        clear_workspace_permission_preset(&shared).unwrap();
        let saved = read(&shared);
        assert!(saved["sandbox"].get("permissionPreset").is_none());
        assert_eq!(saved["sandbox"]["filesystem"]["denyRead"][0], "/a");
        let _ = std::fs::remove_dir_all(root);
    }

    struct PermissionEnvGuard {
        _lock: MutexGuard<'static, ()>,
        previous_poem_config_dir: Option<std::ffi::OsString>,
        previous_claude_config_dir: Option<std::ffi::OsString>,
        previous_cowork_plugins: Option<std::ffi::OsString>,
    }

    impl PermissionEnvGuard {
        fn with_config_home(config_home: &std::path::Path) -> Self {
            // Share the lock with config::tests::with_isolated_config_home: both mutate
            // POEM_CONFIG_DIR, and two different locks let them race each other.
            let lock = crate::commands::config::tests::CONFIG_ENV_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let previous_poem_config_dir = std::env::var_os("POEM_CONFIG_DIR");
            let previous_claude_config_dir = std::env::var_os("CLAUDE_CONFIG_DIR");
            let previous_cowork_plugins = std::env::var_os("POEM_CODE_USE_COWORK_PLUGINS");
            unsafe {
                std::env::set_var("POEM_CONFIG_DIR", config_home);
                std::env::remove_var("CLAUDE_CONFIG_DIR");
                std::env::remove_var("POEM_CODE_USE_COWORK_PLUGINS");
            }
            Self {
                _lock: lock,
                previous_poem_config_dir,
                previous_claude_config_dir,
                previous_cowork_plugins,
            }
        }
    }

    impl Drop for PermissionEnvGuard {
        fn drop(&mut self) {
            unsafe {
                restore_env("POEM_CONFIG_DIR", self.previous_poem_config_dir.take());
                restore_env("CLAUDE_CONFIG_DIR", self.previous_claude_config_dir.take());
                restore_env(
                    "POEM_CODE_USE_COWORK_PLUGINS",
                    self.previous_cowork_plugins.take(),
                );
            }
        }
    }

    unsafe fn restore_env(key: &str, value: Option<std::ffi::OsString>) {
        match value {
            Some(value) => unsafe { std::env::set_var(key, value) },
            None => unsafe { std::env::remove_var(key) },
        }
    }

    #[test]
    fn explicit_ask_is_visible_even_when_tool_default_is_allow() {
        assert_eq!(
            permission_tool_behavior(Some(poem_permission::PermissionEffect::Ask), "allow"),
            "ask"
        );
        assert_eq!(permission_tool_behavior(None, "allow"), "allow");
    }

    #[test]
    fn save_permission_rules_creates_user_settings_when_source_is_missing() {
        let root = std::env::temp_dir().join(format!(
            "poem-gui-permission-first-use-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let config_home = root.join("config-home");
        let settings_path = config_home.join("settings.json");
        let _env = PermissionEnvGuard::with_config_home(&config_home);

        save_permission_rules_to_source(
            vec![
                PermissionRule {
                    id: "allow-read".to_string(),
                    terminal: None,
                    tool_name: "Read".to_string(),
                    behavior: "allow".to_string(),
                    command_pattern: Some("src/**".to_string()),
                    hard_deny: false,
                },
                PermissionRule {
                    id: "deny-write".to_string(),
                    terminal: None,
                    tool_name: "Write".to_string(),
                    behavior: "deny".to_string(),
                    command_pattern: Some("secrets/**".to_string()),
                    hard_deny: true,
                },
                PermissionRule {
                    id: "ask-fetch".to_string(),
                    terminal: None,
                    tool_name: "WebFetch".to_string(),
                    behavior: "ask".to_string(),
                    command_pattern: Some("domain:example.com".to_string()),
                    hard_deny: false,
                },
            ],
            Some("userSettings".to_string()),
            Some(root.to_string_lossy().to_string()),
        )
        .unwrap();

        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert_eq!(
            persisted["permissions"]["allow"],
            serde_json::json!(["Read(src/**)"])
        );
        assert_eq!(
            persisted["permissions"]["deny"],
            serde_json::json!(["Write(secrets/**)"])
        );
        assert_eq!(
            persisted["permissions"]["ask"],
            serde_json::json!(["WebFetch(domain:example.com)"])
        );

        drop(_env);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dedupe_permission_rules_normalizes_tool_name_case() {
        let rules = vec![
            PermissionRule {
                id: "allow".to_string(),
                terminal: None,
                tool_name: "TodoWrite".to_string(),
                behavior: "allow".to_string(),
                command_pattern: None,
                hard_deny: false,
            },
            PermissionRule {
                id: "ask".to_string(),
                terminal: None,
                tool_name: "todowrite".to_string(),
                behavior: "ask".to_string(),
                command_pattern: None,
                hard_deny: false,
            },
        ];
        let deduped = dedupe_permission_rules(rules);
        assert_eq!(deduped.len(), 1);
        assert_eq!(deduped[0].behavior, "ask");
    }

    #[test]
    fn dedupe_permission_rules_uses_runtime_precedence_for_conflicts() {
        let rules = vec![
            PermissionRule {
                id: "allow".to_string(),
                terminal: None,
                tool_name: "Bash".to_string(),
                behavior: "allow".to_string(),
                command_pattern: Some("git status".to_string()),
                hard_deny: false,
            },
            PermissionRule {
                id: "deny".to_string(),
                terminal: None,
                tool_name: "bash".to_string(),
                behavior: "deny".to_string(),
                command_pattern: Some("git status".to_string()),
                hard_deny: true,
            },
        ];
        let deduped = dedupe_permission_rules(rules);
        assert_eq!(deduped.len(), 1);
        assert_eq!(deduped[0].behavior, "deny");
        assert!(deduped[0].hard_deny);
    }

    #[test]
    fn default_rules_match_shared_runtime_allowlist() {
        let defaults = PermissionRule::defaults();

        assert!(defaults.iter().any(|rule| {
            rule.tool_name == "TodoWrite"
                && rule.command_pattern.is_none()
                && rule.behavior == "allow"
        }));
        assert!(defaults.iter().any(|rule| {
            rule.tool_name == "PowerShell"
                && rule.command_pattern.as_deref() == Some("Get-ChildItem:*")
                && rule.behavior == "allow"
        }));
        for unsafe_tool in ["Read", "Write", "WebFetch", "McpCall", "Agent"] {
            assert!(
                !defaults.iter().any(|rule| {
                    rule.tool_name.eq_ignore_ascii_case(unsafe_tool)
                        && rule.command_pattern.is_none()
                }),
                "{unsafe_tool} must not be globally allowlisted"
            );
        }
        assert!(!defaults.iter().any(|rule| {
            rule.tool_name == "Bash"
                && rule
                    .command_pattern
                    .as_deref()
                    .is_some_and(|pattern| pattern.starts_with("git diff"))
        }));
    }
}
