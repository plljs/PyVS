//! Shared, read-only inspection contract for CLI and GUI.
use crate::{DiscoveredPlugin, PluginCommandLoadContext, PluginError, PluginSkillLoadContext};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginInspection {
    pub host_version: String,
    pub id: String,
    pub version: String,
    pub runtime: crate::package::PluginRuntime,
    pub skills: Vec<String>,
    pub commands: Vec<String>,
    pub tools: Vec<String>,
    pub mcp_available: bool,
    pub diagnostics: Vec<String>,
    pub executable_ready: bool,
    pub starts_with_app: bool,
    pub preflight: crate::preflight::PreflightReport,
    pub optional_dependencies: BTreeMap<String, String>,
}

/// Probe actual contributions rather than counting manifest path declarations.
/// One broken contribution is visible without hiding healthy text contributions.
pub fn inspect_plugin(plugin: &DiscoveredPlugin, host_version: &str) -> PluginInspection {
    let compatibility = plugin.manifest.validate_host_compatibility(host_version);
    let host_compatible = compatibility.is_ok();
    let mut result = PluginInspection {
        host_version: host_version.to_owned(),
        id: plugin.manifest.id.clone(),
        version: plugin.manifest.version.clone(),
        runtime: plugin.manifest.runtime,
        skills: Vec::new(),
        commands: Vec::new(),
        tools: plugin
            .manifest
            .tools
            .iter()
            .map(|t| t.name.clone())
            .collect(),
        mcp_available: plugin.manifest.mcp_servers.is_some(),
        diagnostics: Vec::new(),
        executable_ready: false,
        starts_with_app: plugin.manifest.software,
        preflight: crate::preflight::inspect(plugin, host_version),
        optional_dependencies: plugin.manifest.optional_dependencies.clone(),
    };
    if let Err(error) = compatibility {
        result.diagnostics.push(error.to_string());
    }
    if plugin.config_format == crate::ConfigFormat::Json
        && let Ok(text) = crate::manifest::read_manifest_text(&plugin.config_path)
        && let Ok(raw) = serde_json::from_str::<serde_json::Value>(&text)
    {
        for path in [
            "/extensions/com.poem/contributes/views",
            "/extensions/com.poem/contributes/commands",
            "/extensions/com.poem/activationEvents",
        ] {
            if raw.pointer(path).is_some() {
                result.diagnostics.push(format!("unsupported draft contribution {path}; use implemented commands/skills/MCP/WASM permissions instead"));
            }
        }
    }
    let skills = crate::load_plugin_skills(&PluginSkillLoadContext {
        plugin_name: plugin.manifest.id.clone(),
        source_name: plugin.manifest.id.clone(),
        plugin_root: plugin.root_dir.clone(),
        manifest: plugin.manifest.clone(),
        option_values: BTreeMap::new(),
        secure_option_values: BTreeMap::new(),
    });
    match skills {
        Ok(skills) => result.skills = skills.into_iter().map(|s| s.name).collect(),
        Err(e) => result.diagnostics.push(e.to_string()),
    }
    let commands = crate::load_plugin_commands(&PluginCommandLoadContext {
        plugin_name: plugin.manifest.id.clone(),
        source_name: plugin.manifest.id.clone(),
        plugin_root: plugin.root_dir.clone(),
        manifest: plugin.manifest.clone(),
        locale: "en-US".into(),
        option_values: BTreeMap::new(),
        secure_option_values: BTreeMap::new(),
    });
    match commands {
        Ok(commands) => result.commands = commands.into_iter().map(|s| s.name).collect(),
        Err(e) => result.diagnostics.push(e.to_string()),
    }
    if let Some(path) = plugin
        .manifest
        .mcp_servers
        .as_ref()
        .and_then(serde_json::Value::as_str)
    {
        match crate::package::resolve_package_asset(&plugin.root_dir, path)
            .and_then(|path| {
                std::fs::read_to_string(path).map_err(|e| crate::package::invalid(e.to_string()))
            })
            .and_then(|text| {
                serde_json::from_str::<serde_json::Value>(&text)
                    .map_err(|e| crate::package::invalid(e.to_string()))
            }) {
            Ok(value) if value.get("$schema").is_some() => {
                match crate::portable_mcp::normalize_portable_mcp(
                    &value,
                    &plugin.root_dir,
                    &crate::portable_mcp::portable_data_directory(&plugin.manifest.id),
                ) {
                    Ok(import) => {
                        result.mcp_available = !import.servers.is_empty();
                        result.diagnostics.extend(import.diagnostics);
                    }
                    Err(e) => {
                        result.mcp_available = false;
                        result.diagnostics.push(e.to_string());
                    }
                }
            }
            Ok(_) => {}
            Err(e) => {
                result.mcp_available = false;
                result.diagnostics.push(e.to_string());
            }
        }
    }
    if !plugin.manifest.entry.is_empty() && plugin.root_dir.join(&plugin.manifest.entry).exists() {
        match crate::verify_integrity(plugin) {
            Ok(true) => {}
            Ok(false) => result
                .diagnostics
                .push("executable entry is missing".into()),
            Err(e) => result.diagnostics.push(e.to_string()),
        }
    }
    if plugin.manifest.runtime.is_process() {
        if let Some(value) = plugin.manifest.mcp_servers.as_ref() {
            match crate::portable_mcp::normalize_portable_mcp(
                value,
                &plugin.root_dir,
                &crate::portable_mcp::portable_data_directory(&plugin.manifest.id),
            ) {
                Ok(import) => {
                    result.mcp_available = !import.servers.is_empty();
                    result.diagnostics.extend(import.diagnostics);
                }
                Err(error) => {
                    result.mcp_available = false;
                    result.diagnostics.push(error.to_string());
                }
            }
        }
        result.executable_ready = host_compatible
            && crate::package::resolve_package_asset(&plugin.root_dir, &plugin.manifest.entry)
                .is_ok_and(|entry| entry.is_file())
            && result.mcp_available;
        if !result.executable_ready {
            result
                .diagnostics
                .push("process entry or transport declaration is unavailable".into());
        }
        result.diagnostics.push("Process host uses MCP stdio; inspection does not start the executable or verify interpreter availability. The shared MCP runtime applies workspace trust and execution-policy checks and manages process-tree cleanup, but does not sandbox the child process filesystem or network access.".into());
        return result;
    }
    result.executable_ready = host_compatible
        && cfg!(feature = "wasmtime")
        && !result.tools.is_empty()
        && plugin
            .manifest
            .entry
            .to_ascii_lowercase()
            .ends_with(".wasm")
        && crate::verify_integrity(plugin).unwrap_or(false);
    if !result.tools.is_empty() && !result.executable_ready {
        result.diagnostics.push("Executable tools require a valid WASM host; Node/foreign host tools are not executed implicitly".into());
    }
    result
}

/// Validate all declared package-local paths using one boundary policy.
pub fn validate_package_assets(plugin: &DiscoveredPlugin) -> Result<(), PluginError> {
    if plugin.manifest.runtime != crate::package::PluginRuntime::Declarative
        && (!plugin.manifest.tools.is_empty()
            || plugin.manifest.runtime != crate::package::PluginRuntime::Legacy)
    {
        let entry =
            crate::package::resolve_package_asset(&plugin.root_dir, &plugin.manifest.entry)?;
        if plugin.manifest.runtime.is_process() && !entry.is_file() {
            return Err(crate::package::invalid(
                "process runtime entry must be a file",
            ));
        }
    }
    if let Some(entry) = plugin
        .manifest
        .ui
        .as_ref()
        .and_then(|ui| ui.get("entry"))
        .and_then(serde_json::Value::as_str)
    {
        let path = crate::package::resolve_package_asset(&plugin.root_dir, entry)?;
        let metadata =
            std::fs::metadata(&path).map_err(|e| crate::package::invalid(e.to_string()))?;
        if !metadata.is_file()
            || path.extension().and_then(|s| s.to_str()) != Some("html")
            || metadata.len() > 4 * 1024 * 1024
        {
            return Err(crate::package::invalid(
                "plugin ui entry must be an HTML file no larger than 4 MiB; place built web assets beside it",
            ));
        }
    }
    // An embedded native window must ship its executable inside the package.
    if let Some(exe) = plugin
        .manifest
        .ui
        .as_ref()
        .and_then(|ui| ui.get("embed")?.get("exe")?.as_str())
    {
        let path = crate::package::resolve_package_asset(&plugin.root_dir, exe)?;
        if !path.is_file() {
            return Err(crate::package::invalid(
                "plugin ui embed exe must be a file in the package",
            ));
        }
    }
    for path in plugin
        .manifest
        .skills
        .iter()
        .chain(&plugin.manifest.agents)
        .chain(&plugin.manifest.commands.paths)
        .chain(&plugin.manifest.output_styles)
    {
        crate::package::resolve_package_asset(&plugin.root_dir, path)?;
    }
    for command in plugin.manifest.commands.metadata.values() {
        if let Some(path) = &command.source {
            crate::package::resolve_package_asset(&plugin.root_dir, path)?;
        }
    }
    for component in [
        &plugin.manifest.hooks,
        &plugin.manifest.mcp_servers,
        &plugin.manifest.lsp_servers,
    ] {
        if let Some(path) = component.as_ref().and_then(serde_json::Value::as_str) {
            crate::package::resolve_package_asset(&plugin.root_dir, path)?;
        }
    }
    // Validate names/frontmatter and collisions in file-based contributions too.
    // Loading declarations is read-only and never executes embedded commands.
    crate::load_plugin_commands(&PluginCommandLoadContext {
        plugin_name: plugin.manifest.id.clone(),
        source_name: plugin.manifest.id.clone(),
        plugin_root: plugin.root_dir.clone(),
        manifest: plugin.manifest.clone(),
        locale: "en-US".into(),
        option_values: BTreeMap::new(),
        secure_option_values: BTreeMap::new(),
    })?;
    Ok(())
}

#[cfg(test)]
mod page_entry_tests {
    #[test]
    fn command_admission_checks_file_names_and_inline_file_collisions() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("commands")).unwrap();
        let manifest = root.path().join("plugin.json");
        std::fs::write(&manifest, r#"{"name":"demo","version":"1.0.0"}"#).unwrap();
        std::fs::write(root.path().join("commands/office.md"), "Office prompt").unwrap();
        let plugin = crate::PluginDiscovery::discover_plugin_dir(root.path()).unwrap();
        super::validate_package_assets(&plugin).unwrap();
        let bad = root.path().join("commands/bad name.md");
        std::fs::write(&bad, "Prompt").unwrap();
        assert!(
            super::validate_package_assets(&plugin)
                .unwrap_err()
                .to_string()
                .contains("Invalid plugin command name")
        );
        std::fs::remove_file(&bad).unwrap();
        std::fs::write(&manifest, r#"{"name":"demo","version":"1.0.0","commands":{"office":{"content":"Another office"}}}"#).unwrap();
        let plugin = crate::PluginDiscovery::discover_plugin_dir(root.path()).unwrap();
        assert!(
            super::validate_package_assets(&plugin)
                .unwrap_err()
                .to_string()
                .contains("Duplicate plugin command name")
        );
    }
    #[test]
    fn inspection_uses_the_explicit_host_version_instead_of_library_version() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("plugin.json"),
            r#"{"name":"host-context","minHostVersion":"1.4.0"}"#,
        )
        .unwrap();
        let plugin = crate::PluginDiscovery::discover_plugin_dir(root.path()).unwrap();
        let supported = super::inspect_plugin(&plugin, "1.5.0");
        assert_eq!(supported.host_version, "1.5.0");
        assert!(
            supported
                .preflight
                .checks
                .iter()
                .any(|check| check.code == "host.compatibility" && check.status == "pass")
        );
        let unsupported = super::inspect_plugin(&plugin, "1.3.0");
        assert!(!unsupported.preflight.ready);
        assert!(!unsupported.executable_ready);
        assert!(
            unsupported
                .diagnostics
                .iter()
                .any(|message| message.contains("1.4.0"))
        );
    }
    #[test]
    fn embedded_exe_must_exist_inside_the_package() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("plugin.json"),
            r#"{"name":"embed","ui":{"route":"embed","embed":{"exe":"bin/App.exe"}}}"#,
        )
        .unwrap();
        let plugin = crate::PluginDiscovery::discover_plugin_dir(root.path()).unwrap();
        assert!(
            super::validate_package_assets(&plugin).is_err(),
            "missing exe must be rejected"
        );
        std::fs::create_dir(root.path().join("bin")).unwrap();
        std::fs::write(root.path().join("bin/App.exe"), b"MZ").unwrap();
        super::validate_package_assets(&plugin).unwrap();
        std::fs::write(
            root.path().join("plugin.json"),
            r#"{"name":"embed","ui":{"route":"embed","embed":{"exe":"../outside.exe"}}}"#,
        )
        .unwrap();
        let plugin = crate::PluginDiscovery::discover_plugin_dir(root.path()).unwrap();
        assert!(
            super::validate_package_assets(&plugin).is_err(),
            "traversal must be rejected"
        );
    }
    #[test]
    fn built_page_entry_must_exist_inside_the_package() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("plugin.json"),
            r#"{"name":"page","ui":{"route":"page","entry":"web/index.html"}}"#,
        )
        .unwrap();
        let plugin = crate::PluginDiscovery::discover_plugin_dir(root.path()).unwrap();
        assert!(super::validate_package_assets(&plugin).is_err());
        std::fs::create_dir(root.path().join("web")).unwrap();
        std::fs::write(
            root.path().join("web/index.html"),
            "<!doctype html><h1>Page</h1>",
        )
        .unwrap();
        assert!(super::validate_package_assets(&plugin).is_ok());
        let mut bad = plugin;
        bad.manifest.ui.as_mut().unwrap()["entry"] = "../outside.html".into();
        assert!(super::validate_package_assets(&bad).is_err());
    }
}
