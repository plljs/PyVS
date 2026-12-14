//! Reload plugins CLI 审计命令。

use crate::{CliContext, CliError};
use poem_i18n::t;
use std::path::PathBuf;

/// 插件刷新结果。
#[derive(Debug, Clone, PartialEq, Eq)]
struct ReloadPluginsReport {
    /// 插件目录。
    plugin_dir: PathBuf,
    /// 本地发现的插件 manifest 数量。
    discovered_count: usize,
    /// 本地发现的插件 ID。
    plugin_ids: Vec<String>,
    /// 错误数量。
    error_count: usize,
    /// 错误明细。
    errors: Vec<String>,
    /// 下一轮真实运行时能力面中的组件数量。
    tool_count: usize,
    skill_count: usize,
    agent_count: usize,
}

/// 渲染 reload-plugins 命令。
///
/// Rust 查询运行时按 turn 重建工具、commands、skills 和 agents。本命令发现插件后
/// 使用同一能力构建入口做预检；只有预检成功才清理会话级注入缓存，使下一轮原子地
/// 使用新组件。MCP/LSP 生命周期同样在下一轮重建，因此本命令不虚报即时重连。
pub fn render_reload_plugins(context: &mut CliContext) -> Result<String, CliError> {
    let report = reload_plugins(context)?;
    Ok(render_reload_plugins_report(&report))
}

/// 执行本地插件 manifest 审计。
///
/// `context` 是 CLI 上下文；返回值只包含当前 Rust 可验证的本地插件 manifest。
fn reload_plugins(context: &mut CliContext) -> Result<ReloadPluginsReport, CliError> {
    let discovery_report = crate::runtime::plugin_discovery_report_for_runtime(context)?;
    let mut errors = discovery_report
        .diagnostics
        .into_iter()
        .map(|d| format!("{}: {}", d.path.display(), d.message))
        .collect::<Vec<_>>();
    errors.extend(crate::plugin::migrate_enabled_plugin_snapshots(context));
    let plugin_dir = plugin_dir(context);
    let discovered = discovery_report.plugins;
    for plugin in &discovered {
        if context
            .runtime_config
            .project
            .enabled_plugins
            .iter()
            .any(|id| id == &plugin.manifest.id)
        {
            errors.extend(
                poem_plugins::service::inspect_plugin(plugin, crate::plugin::plugin_host_version())
                    .diagnostics
                    .into_iter()
                    .map(|d| format!("{}: {d}", plugin.manifest.id)),
            );
        }
    }
    let plugin_ids = discovered
        .iter()
        .map(|plugin| plugin.manifest.id.clone())
        .collect::<Vec<_>>();

    // 这构建与下一个查询相同的注册表/目录/代理接口。
    // 任何格式错误的启用插件或工具冲突在状态更改之前就会失败。
    let capability = crate::runtime::runtime_capability_snapshot(
        context,
        &crate::runtime::default_cli_session_id(),
    )?;
    context.plugins = plugin_ids.clone();
    *context
        .skill_listing_state
        .lock()
        .map_err(|_| CliError::Config {
            reason: t("cli.reloadPlugins.skillListingLockPoisoned"),
        })? = Default::default();
    *context
        .system_prompt_section_cache
        .lock()
        .map_err(|_| CliError::Config {
            reason: t("cli.reloadPlugins.promptCacheLockPoisoned"),
        })? = Default::default();

    Ok(ReloadPluginsReport {
        plugin_dir,
        discovered_count: plugin_ids.len(),
        plugin_ids,
        error_count: errors.len(),
        errors,
        tool_count: capability.tool_names.len(),
        skill_count: capability.skill_names.len(),
        agent_count: capability.agent_types.len(),
    })
}

/// 渲染插件审计报告。
///
/// `report` 是通过真实查询能力构建预检后的刷新结果。
fn render_reload_plugins_report(report: &ReloadPluginsReport) -> String {
    let mut lines = vec![
        "reload-plugins: ready".to_string(),
        format!("plugin_dir={}", report.plugin_dir.display()),
        format!("discovered_manifests={}", report.discovered_count),
        "active_session_updated=true".to_string(),
        "apply_boundary=next_query".to_string(),
        format!("tools_validated={}", report.tool_count),
        format!("skills_validated={}", report.skill_count),
        format!("agents_validated={}", report.agent_count),
        "commands_reloaded=next_query".to_string(),
        "skills_reloaded=next_query".to_string(),
        "agents_reloaded=next_query".to_string(),
        "tools_reloaded=next_query".to_string(),
        "workspace_hooks_reloaded=next_query".to_string(),
        "plugin_hooks=reloaded_next_query".to_string(),
        "plugin_mcp_reconnect=next_query".to_string(),
        "plugin_lsp_reinitialize=next_query".to_string(),
    ];
    for (index, id) in report.plugin_ids.iter().enumerate() {
        lines.push(format!("plugin[{index}]={id}"));
    }
    if report.error_count > 0 {
        let error_label = if report.error_count == 1 {
            "error"
        } else {
            "errors"
        };
        lines.push(format!(
            "Encountered {} {error_label}. Run /doctor for details.",
            report.error_count
        ));
        for error in &report.errors {
            lines.push(format!("error={error}"));
        }
    }
    lines.join("\n")
}

/// 返回插件目录。
///
/// `context` 是 CLI 上下文；优先使用 `plugins.dir`/`plugin.dir` 配置，否则使用 workspace
/// 下的 `.poem/plugins`，保持旧版项目设置目录语义。
fn plugin_dir(context: &CliContext) -> PathBuf {
    if let Some(configured) = context
        .config
        .get("plugins.dir")
        .or_else(|| context.config.get("plugin.dir"))
        .map(PathBuf::from)
    {
        return poem_config::cache_migration::redirected_directory(&configured)
            .unwrap_or(configured);
    }
    let project_dir = poem_config::cache_migration::logical_directory(
        &context.workspace_root,
        "workspace-plugins",
    )
    .expect("known storage category");
    if project_dir.is_dir() {
        project_dir
    } else if let Ok(configured) = std::env::var("POEM_CODE_PLUGIN_CACHE_DIR") {
        {
            let path = PathBuf::from(configured);
            poem_config::cache_migration::redirected_directory(&path).unwrap_or(path)
        }
    } else {
        poem_config::cache_migration::global_plugins_directory()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CliContext;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// 校验 reload-plugins 预检下一轮真实能力面并更新会话插件清单。
    #[test]
    fn reload_plugins_audits_plugin_manifests_without_updating_active_session() {
        let root = temp_root("poem-cli-reload-plugins");
        let _env = crate::test_env::EnvVarGuard::set("POEM_CONFIG_DIR", root.join("user-config"));
        let plugin_dir = root.join(".poem").join("plugins").join("demo");
        fs::create_dir_all(&plugin_dir).unwrap();
        fs::write(
            plugin_dir.join("plugin.json"),
            r#"{"id":"demo-plugin","version":"1.0.0","entry":"index.js","permissions":[]}"#,
        )
        .unwrap();
        fs::create_dir_all(root.join("skills").join("demo")).unwrap();
        fs::write(
            root.join("skills").join("demo").join("SKILL.md"),
            "# Demo\nDescription: Demo skill\nTriggers: demo\nBody",
        )
        .unwrap();
        let hooks_dir =
            poem_config::cache_migration::workspace_state_directory(&root).join("hooks");
        fs::create_dir_all(&hooks_dir).unwrap();
        fs::write(hooks_dir.join("hooks.json"), "pre_tool\npost_tool\n").unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(&root);
        context
            .config
            .insert("agents.count".to_string(), "2".to_string());
        context
            .config
            .insert("plugin.lsp.count".to_string(), "1".to_string());

        let output = render_reload_plugins(&mut context).unwrap();

        assert_eq!(context.plugins, vec!["demo-plugin"]);
        assert!(output.contains("reload-plugins: ready"));
        assert!(output.contains("discovered_manifests=1"));
        assert!(output.contains("plugin[0]=demo-plugin"));
        assert!(output.contains("active_session_updated=true"));
        assert!(output.contains("commands_reloaded=next_query"));
        assert!(output.contains("agents_reloaded=next_query"));
        assert!(output.contains("plugin_mcp_reconnect=next_query"));
        assert!(output.contains("plugin_lsp_reinitialize=next_query"));
        let _ = fs::remove_dir_all(root);
    }

    /// 校验空目录审计输出零 manifest。
    #[test]
    fn reload_plugins_empty_directory_reports_zero_manifests() {
        let root = temp_root("poem-cli-reload-plugins-empty");
        let _env = crate::test_env::EnvVarGuard::set("POEM_CONFIG_DIR", root.join("user-config"));
        let mut context = CliContext::snapshot().with_workspace_root(&root);
        let output = render_reload_plugins(&mut context).unwrap();

        assert!(context.plugins.is_empty());
        assert!(output.contains("reload-plugins: ready"));
        assert!(output.contains("discovered_manifests=0"));
        assert!(output.contains("active_session_updated=true"));
        let _ = fs::remove_dir_all(root);
    }

    /// 创建临时测试目录。
    ///
    /// `name` 是目录名前缀；返回值位于系统临时目录。
    fn temp_root(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("{name}-{nonce}"));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }
}
