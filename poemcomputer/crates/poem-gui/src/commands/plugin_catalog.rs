//! One inventory for settings and marketplace; execution continues through shared CLI services.
use super::config::{GuiPlugin, McpServer, Skill};
use crate::GuiState;
use serde::Serialize;
use tauri::Manager;
use tauri::State;
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Extension {
    pub preflight: Option<poem_plugins::preflight::PreflightReport>,
    pub host_permissions: Option<HostPermissionSummary>,
    /// Static package checks only; this does not imply a runtime connection or authorization.
    pub readiness: String,
    pub id: String,
    pub name: String,
    pub description: String,
    pub kind: String,
    pub origin: String,
    pub version: Option<String>,
    pub enabled: bool,
    pub toggle_supported: bool,
    pub manage_supported: bool,
    pub runtime_id: String,
    pub source: Option<String>,
    pub detail: Option<String>,
    pub tags: Vec<String>,
    pub categories: Vec<String>,
    pub status: String,
    pub children: Vec<Extension>,
    pub capabilities: Vec<String>,
    pub ui: Option<serde_json::Value>,
    pub icon_url: Option<String>,
    pub icon_customized: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostPermissionSummary {
    pub declared_scopes: usize,
    pub blanket_grants: usize,
    pub custom_rules: usize,
}
#[derive(Serialize)]
pub struct Catalog {
    pub items: Vec<Extension>,
    pub diagnostics: Vec<String>,
}
fn all_catalog_sources_failed(plugins_failed: bool, skills_failed: bool, mcp_failed: bool) -> bool {
    plugins_failed && skills_failed && mcp_failed
}
fn normalized(path: &str) -> String {
    let path = path.replace('\\', "/");
    let path = path.strip_prefix("//?/").unwrap_or(&path);
    if cfg!(windows) {
        path.trim_end_matches('/').to_lowercase()
    } else {
        path.trim_end_matches('/').into()
    }
}
fn owner<'a>(path: Option<&str>, plugins: &'a [GuiPlugin]) -> Option<&'a GuiPlugin> {
    let path = normalized(path?);
    plugins
        .iter()
        .filter(|p| p.valid && !p.source_path.is_empty())
        .filter(|p| {
            let root = normalized(&p.source_path);
            path == root || path.starts_with(&(root + "/"))
        })
        .max_by_key(|p| p.source_path.len())
}
fn origin(source: &str) -> String {
    match source {
        "builtin" => "builtin",
        "bundled" => "bundled",
        _ => "third_party",
    }
    .into()
}
pub fn assemble(
    plugins: Vec<GuiPlugin>,
    skills: Vec<Skill>,
    servers: Vec<McpServer>,
) -> Vec<Extension> {
    let mut items = plugins
        .iter()
        .map(|p| {
            let mut categories = vec!["plugin".into()];
            if p.skills_count > 0 {
                categories.push("skill".into());
            }
            if p.mcp_available {
                categories.push("mcp".into());
            }
            let bundled = normalized(&p.source_path).contains("/resources/plugins/");
            Extension {
                id: p.id.clone(),
                name: p.name.clone(),
                description: p.description.clone(),
                kind: "plugin".into(),
                origin: if bundled { "bundled" } else { "third_party" }.into(),
                version: Some(p.version.clone()),
                enabled: p.enabled,
                toggle_supported: p.valid && !bundled,
                manage_supported: p.valid && p.managed && !bundled,
                runtime_id: p.id.clone(),
                source: Some(p.source_path.clone()),
                detail: Some(format!(
                    "{}\n{}\n{}",
                    if p.software {
                        poem_i18n::t("gui.text.768827fc8472")
                    } else {
                        poem_i18n::t("gui.text.bafcc9c12805")
                    },
                    if p.managed {
                        poem_i18n::t("gui.text.6219e36c6474")
                    } else {
                        poem_i18n::t("gui.text.168a71717978")
                    },
                    p.diagnostics.join("\n")
                )),
                tags: categories.clone(),
                categories,
                status: if p.valid {
                    if p.preflight.as_ref().is_some_and(|report| {
                        report.checks.iter().any(|check| {
                            check.code == "host.compatibility" && check.status == "error"
                        })
                    }) {
                        "incompatible"
                    } else if p.enabled {
                        "enabled"
                    } else {
                        "disabled"
                    }
                } else {
                    "invalid"
                }
                .into(),
                children: vec![],
                capabilities: p.capabilities.clone(),
                ui: p.ui.clone(),
                icon_url: super::plugin_icons::package_icon(
                    std::path::Path::new(&p.source_path),
                    p.icon
                        .as_deref()
                        .or_else(|| p.ui.as_ref()?.get("icon")?.as_str()),
                ),
                icon_customized: false,
                preflight: p.preflight.clone(),
                host_permissions: None,
                readiness: if !p.valid {
                    "invalid"
                } else if p.preflight.as_ref().is_some_and(|report| !report.ready) {
                    "checks_blocked"
                } else if p.preflight.is_some() {
                    "checks_pass"
                } else {
                    "unknown"
                }
                .into(),
            }
        })
        .collect::<Vec<_>>();
    let mut components = Vec::new();
    for s in skills {
        let parent = owner(s.source_file.as_deref(), &plugins).map(|p| p.id.clone());
        let source = s.source.clone().unwrap_or_default();
        let origin = origin(&source);
        components.push((
            parent,
            Extension {
                id: s.id.clone(),
                name: s.name,
                description: s.description,
                kind: "skill".into(),
                origin: origin.clone(),
                version: None,
                enabled: s.enabled,
                toggle_supported: origin == "third_party",
                manage_supported: origin == "third_party"
                    && s.source_file
                        .as_deref()
                        .is_some_and(|path| path.ends_with(".md")),
                runtime_id: s.id,
                source: s.source_file,
                detail: Some(source),
                tags: vec!["skill".into()],
                categories: vec!["skill".into()],
                status: if s.enabled { "enabled" } else { "disabled" }.into(),
                children: vec![],
                capabilities: Vec::new(),
                ui: None,
                icon_url: None,
                icon_customized: false,
                preflight: None,
                host_permissions: None,
                readiness: "unknown".into(),
            },
        ));
    }
    for m in servers {
        let parent = owner(m.source_path.as_deref(), &plugins)
            .or_else(|| {
                plugins.iter().find(|p| {
                    let folder = std::path::Path::new(&p.source_path)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("");
                    let source = if p.id.contains('@') {
                        p.id.as_str()
                    } else if folder.contains('@') {
                        folder
                    } else {
                        p.id.as_str()
                    };
                    m.id.starts_with(&format!("plugin:{source}:"))
                })
            })
            .map(|p| p.id.clone());
        let source = if m.server_type == "builtin" || m.id.starts_with("builtin:") {
            "builtin"
        } else if m.server_type == "bundled" || m.id.starts_with("bundled:") {
            "bundled"
        } else {
            "third_party"
        };
        let origin = origin(source);
        let enabled = !m.disabled;
        let readiness = match m.status.as_str() {
            "failed" | "policy_blocked" => "blocked",
            "connected" => "running",
            _ => "unknown",
        };
        components.push((
            parent,
            Extension {
                id: m.id.clone(),
                name: m.name,
                description: m.detail.clone().unwrap_or_default(),
                kind: "mcp".into(),
                origin: origin.clone(),
                version: None,
                enabled,
                toggle_supported: m.source_path.is_some() && m.server_type != "file",
                manage_supported: false,
                runtime_id: m.id,
                source: m.source_path,
                detail: m.detail,
                tags: vec!["mcp".into(), m.server_type, m.status.clone()],
                categories: vec!["mcp".into()],
                status: m.status,
                children: vec![],
                capabilities: Vec::new(),
                ui: None,
                icon_url: None,
                icon_customized: false,
                preflight: None,
                host_permissions: None,
                readiness: readiness.into(),
            },
        ));
    }
    for (parent, mut item) in components {
        if let Some(parent) = parent.and_then(|id| items.iter_mut().find(|p| p.id == id)) {
            // Package contributions are managed by the package, not as duplicate standalone plugins.
            item.toggle_supported = false;
            if !parent.categories.contains(&item.kind) {
                parent.categories.push(item.kind.clone());
                parent.tags.push(item.kind.clone());
            }
            parent.children.push(item);
        } else {
            items.push(item);
        }
    }
    items.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    items
}
#[tauri::command]
pub async fn list_plugin_catalog(state: State<'_, GuiState>) -> Result<Catalog, String> {
    let config = super::config::active_config(&state)?;
    let mut diagnostics = Vec::new();
    let plugin_result = super::config::list_plugins_for_config(&config);
    let skill_result = super::config::discover_runtime_skills(Some(&config));
    let mcp_result = super::mcp_runtime::current_mcp_status_for_config(&state, &config);
    let all_sources_failed = all_catalog_sources_failed(
        plugin_result.is_err(),
        skill_result.is_err(),
        mcp_result.is_err(),
    );
    let plugins = plugin_result.unwrap_or_else(|e| {
        diagnostics.push(format!("plugins: {e}"));
        vec![]
    });
    let skills = skill_result.unwrap_or_else(|e| {
        diagnostics.push(format!("skills: {e}"));
        vec![]
    });
    let servers = mcp_result.unwrap_or_else(|e| {
        diagnostics.push(format!("mcp: {e}"));
        vec![]
    });
    if all_sources_failed {
        return Err(diagnostics.join("\n"));
    }
    let mut items = assemble(plugins, skills, servers);
    for item in items.iter_mut().filter(|item| item.kind == "plugin") {
        item.host_permissions = super::plugin_host::permission_summary(&state, &item.id)
            .ok()
            .map(
                |(declared_scopes, blanket_grants, custom_rules)| HostPermissionSummary {
                    declared_scopes,
                    blanket_grants,
                    custom_rules,
                },
            );
    }
    for item in items
        .iter_mut()
        .filter(|item| item.kind == "mcp" && item.origin == "third_party" && item.toggle_supported)
    {
        item.manage_supported = item
            .source
            .as_deref()
            .and_then(|path| std::path::Path::new(path).canonicalize().ok())
            .is_some_and(|path| {
                super::plugin_host::editable_mcp_source(
                    &path,
                    std::path::Path::new(&config.working_directory),
                )
            });
    }
    if let Err(error) = super::plugin_icons::apply_icons(&mut items, &state.app_handle) {
        diagnostics.push(format!("plugin icons: {error}"));
    }
    Ok(Catalog { items, diagnostics })
}

/// Idempotent desired-state operation; callers never guess the underlying configuration store.
#[tauri::command]
pub async fn set_plugin_enabled(
    kind: String,
    id: String,
    enabled: bool,
    state: State<'_, GuiState>,
) -> Result<(), String> {
    set_plugin_enabled_checked(kind, id, enabled, state, || Ok(())).await
}
pub(super) async fn set_plugin_enabled_checked(
    kind: String,
    id: String,
    enabled: bool,
    state: State<'_, GuiState>,
    check: impl Fn() -> Result<(), String> + Send + 'static,
) -> Result<(), String> {
    check()?;
    let catalog = list_plugin_catalog(state.clone()).await?;
    check()?;
    let item = catalog
        .items
        .iter()
        .flat_map(|item| std::iter::once(item).chain(item.children.iter()))
        .find(|item| item.kind == kind && item.id == id)
        .ok_or("plugin is not installed")?;
    if !item.toggle_supported {
        return Err("component is managed by its owning package or runtime".into());
    }
    if item.enabled == enabled {
        return Ok(());
    }
    let result = match kind.as_str() {
        "skill" => super::config::toggle_skill_checked(
            item.runtime_id.clone(),
            enabled,
            state.clone(),
            &check,
        ),
        "plugin" => {
            super::config::toggle_plugin_checked(
                item.runtime_id.clone(),
                enabled,
                state.clone(),
                check,
            )
            .await
        }
        "mcp" => super::config::set_mcp_server_enabled_checked(
            item.runtime_id.clone(),
            enabled,
            state.clone(),
            &check,
        )
        .map(|_| ())
        .map_err(|e| e.to_string()),
        _ => Err("unsupported plugin category".into()),
    };
    if result.is_ok() {
        notify_catalog_changed(&state).await?;
        // 启用即连接；停用时同步会撤销已有连接。
        super::mcp_runtime::start_software_plugins(&state);
    }
    result
}

/// A committed mutation must refresh every window, including callers whose
/// original component was closed before the operation returned.
pub(super) async fn notify_catalog_changed(state: &GuiState) -> Result<(), String> {
    use tauri::Emitter;
    let runtime = state.runtime.clone();
    let cleanup =
        tauri::async_runtime::spawn_blocking(move || runtime.revalidate_mcp_sources()).await;
    // Committed changes must be rediscovered even when source cleanup panics.
    // Stop embedded native windows of plugins that were disabled or uninstalled.
    if let Ok(catalog) = list_plugin_catalog(state.app_handle.state::<GuiState>()).await {
        let live: Vec<String> = catalog
            .items
            .iter()
            .filter(|item| item.kind == "plugin" && item.enabled)
            .map(|item| item.id.clone())
            .collect();
        super::plugin_embed::retain_only(&live);
    }
    let _ = state.app_handle.emit("plugin-catalog-changed", ());
    cleanup
        .map(|_| ())
        .map_err(|error| format!("Plugin changes committed; MCP source cleanup failed: {error}"))
}

/// Apply a prepared dependency plan through the shared CLI plugin service.
/// The input file is validated and bounded by the CLI implementation.
#[tauri::command]
pub async fn apply_plugin_plan(
    input: String,
    state: State<'_, GuiState>,
) -> Result<String, String> {
    let config = super::config::active_config(&state)?;
    let mut context = super::config::cli_context_for_app_config(&config)?;
    context.mcp_runtime = state.runtime.mcp_runtime_for_context(&context)?;
    let result = poem_cli::plugin::render_plugin(&mut context, &["apply-plan".into(), input])
        .map_err(|error| error.to_string());
    if result.is_ok() {
        notify_catalog_changed(&state).await?;
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    fn package() -> GuiPlugin {
        GuiPlugin {
            preflight: None,
            valid: true,
            managed: true,
            software: false,
            id: "package".into(),
            name: "Package".into(),
            version: "1.0.0".into(),
            description: "test".into(),
            enabled: true,
            source_path: "C:/plugins/package".into(),
            skills_count: 1,
            mcp_available: true,
            runtime: poem_plugins::package::PluginRuntime::Declarative,
            diagnostics: vec![],
            tools_count: 0,
            capabilities: vec![],
            ui: None,
            icon: None,
        }
    }
    fn skill(path: &str) -> Skill {
        Skill {
            id: path.into(),
            name: "skill".into(),
            description: "test".into(),
            enabled: true,
            source: Some("user".into()),
            source_file: Some(path.into()),
        }
    }

    #[test]
    fn contribution_has_one_owner_and_categories() {
        let items = assemble(
            vec![package()],
            vec![skill("C:/plugins/package/skills/example/SKILL.md")],
            vec![],
        );
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].children.len(), 1);
        assert!(!items[0].children[0].toggle_supported);
        assert!(items[0].categories.contains(&"skill".into()));
    }
    #[test]
    fn directory_prefix_cannot_steal_another_package() {
        let items = assemble(
            vec![package()],
            vec![skill("C:/plugins/package-other/SKILL.md")],
            vec![],
        );
        assert_eq!(items.len(), 2);
        assert!(
            items
                .iter()
                .find(|p| p.kind == "plugin")
                .unwrap()
                .children
                .is_empty()
        );
    }
    #[test]
    fn failed_connection_remains_enabled() {
        let server = McpServer {
            id: "server".into(),
            name: "server".into(),
            status: "failed".into(),
            server_type: "stdio".into(),
            source_path: Some("C:/project/.mcp.json".into()),
            detail: None,
            command: None,
            url: None,
            disabled: false,
            tool_count: None,
            resource_count: None,
        };
        let items = assemble(vec![], vec![], vec![server]);
        assert!(items[0].enabled);
        assert_eq!(items[0].status, "failed");
        assert_eq!(items[0].readiness, "blocked");
    }
    #[test]
    fn plugin_readiness_is_separate_from_activation() {
        let mut plugin = package();
        plugin.enabled = false;
        plugin.preflight = Some(poem_plugins::preflight::PreflightReport {
            ready: false,
            checks: vec![],
        });
        let item = assemble(vec![plugin], vec![], vec![]).remove(0);
        assert_eq!(item.status, "disabled");
        assert_eq!(item.readiness, "checks_blocked");
    }
    #[test]
    fn catalog_failure_aggregation_is_independent_of_diagnostic_count() {
        assert!(all_catalog_sources_failed(true, true, true));
        assert!(!all_catalog_sources_failed(true, false, true));
        assert!(!all_catalog_sources_failed(false, false, false));
    }
    #[test]
    fn runtime_mcp_identity_groups_marketplace_packages() {
        let mut plugin = package();
        plugin.source_path = "C:/plugins/package@market".into();
        let server:McpServer=serde_json::from_value(serde_json::json!({"id":"plugin:package@market:server","name":"server","type":"stdio","status":"configured","source_path":"C:/project/settings.json"})).unwrap();
        let items = assemble(vec![plugin], vec![], vec![server]);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].children.len(), 1);
        assert_eq!(items[0].children[0].kind, "mcp");
    }
}

// --- Native plugin store management -------------------------------------------------------------
// Trusted native commands only; the plugin iframe bridge never exposes them. Each one loads a CLI
// context for the active workspace and runs the shared `poem-cli` implementation off the async
// runtime, because they take the plugin-store file lock.

async fn with_plugin_context<T: Send + 'static>(
    state: &GuiState,
    work: impl FnOnce(&mut poem_cli::CliContext) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let config = super::config::active_config(state)?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut context = super::config::cli_context_for_app_config(&config)?;
        work(&mut context)
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Reports a half-finished plugin install/update/remove left by a crash. Read only.
#[tauri::command]
pub async fn inspect_plugin_recovery(
    state: State<'_, GuiState>,
) -> Result<serde_json::Value, String> {
    with_plugin_context(&state, |context| {
        serde_json::to_value(poem_cli::plugin::inspect_plugin_recovery(context))
            .map_err(|error| error.to_string())
    })
    .await
}

/// Finishes or rolls back pending plugin transactions. Returns how many were recovered.
#[tauri::command]
pub async fn recover_plugin_transactions(
    preserve_current_setting: Option<bool>,
    state: State<'_, GuiState>,
) -> Result<usize, String> {
    let recovered = with_plugin_context(&state, move |context| {
        poem_cli::plugin::recover_pending_transactions_with_policy(
            context,
            preserve_current_setting.unwrap_or(false),
        )
        .map_err(|error| error.to_string())
    })
    .await?;
    notify_catalog_changed(&state).await?;
    Ok(recovered)
}

/// Previews the keep-current repair of a legacy plugin store. Changes nothing.
#[tauri::command]
pub async fn preview_plugin_legacy_repair(
    state: State<'_, GuiState>,
) -> Result<serde_json::Value, String> {
    with_plugin_context(&state, |context| {
        let plan = poem_cli::plugin::preview_legacy_plugin_repair(context)
            .map_err(|error| error.to_string())?;
        serde_json::to_value(plan).map_err(|error| error.to_string())
    })
    .await
}

/// Applies a reviewed legacy repair. `confirm_keep_current` must be true and `review_token` must
/// be the token returned by the preview the user saw.
#[tauri::command]
pub async fn apply_plugin_legacy_repair(
    review_token: String,
    confirm_keep_current: bool,
    state: State<'_, GuiState>,
) -> Result<serde_json::Value, String> {
    let result = with_plugin_context(&state, move |context| {
        let result = poem_cli::plugin::apply_legacy_plugin_repair(
            context,
            &review_token,
            confirm_keep_current,
        )
        .map_err(|error| error.to_string())?;
        serde_json::to_value(result).map_err(|error| error.to_string())
    })
    .await?;
    notify_catalog_changed(&state).await?;
    Ok(result)
}
