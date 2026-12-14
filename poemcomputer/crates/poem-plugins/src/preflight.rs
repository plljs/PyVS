//! Read-only environment admission. Never spawns commands, installs packages or contacts servers.
use crate::{DiscoveredPlugin, package::PluginRuntime};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreflightCheck {
    pub code: String,
    pub status: String,
    pub message: String,
    pub remediation: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreflightReport {
    /// Static prerequisites only; successful initialization/authentication is not implied.
    pub ready: bool,
    pub checks: Vec<PreflightCheck>,
}
impl PreflightReport {
    fn check(&mut self, code: &str, ok: bool, message: String, fix: &str) {
        self.ready &= ok;
        self.checks.push(PreflightCheck {
            code: code.into(),
            status: if ok { "pass" } else { "error" }.into(),
            message,
            remediation: (!ok).then(|| fix.into()),
        });
    }
    fn warning(&mut self, code: &str, message: &str, fix: &str) {
        self.checks.push(PreflightCheck {
            code: code.into(),
            status: "warning".into(),
            message: message.into(),
            remediation: Some(fix.into()),
        });
    }
}

fn executable(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    true
}
/// Deliberately excludes cwd/empty PATH segments. Finding a binary does not execute it.
pub fn find_executable(command: &str, search_path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let path = Path::new(command);
    if path.is_absolute() {
        return executable(path).then(|| path.into());
    }
    if command.is_empty() || command.contains(['/', '\\', ':']) {
        return None;
    }
    for directory in std::env::split_paths(search_path?) {
        if !directory.is_absolute() {
            continue;
        }
        let candidate = directory.join(command);
        #[cfg(windows)]
        {
            // Runtime uses direct process execution, not shell scripts or PATHEXT commands.
            if path.extension().is_none() {
                let candidate = candidate.with_extension("exe");
                if executable(&candidate) {
                    return Some(candidate);
                }
            } else if executable(&candidate) {
                return Some(candidate);
            }
        }
        #[cfg(not(windows))]
        if executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

pub fn inspect(plugin: &DiscoveredPlugin, host_version: &str) -> PreflightReport {
    let mut report = PreflightReport {
        ready: true,
        checks: vec![],
    };
    for (id, range) in &plugin.manifest.optional_dependencies {
        report.check("dependencies.optional.declaration",true,format!("Optional integration {id} requires {range}; absence does not block this plugin. Availability is checked against the installed dependency graph."),"");
    }
    let compatibility = plugin.manifest.validate_host_compatibility(host_version);
    report.check("host.compatibility",compatibility.is_ok(),compatibility.err().map(|e|e.to_string()).unwrap_or_else(||format!("Host {host_version} satisfies declared version and capabilities")),"Update PoemAI to a version supporting the declared minHostVersion/requiredCapabilities, or obtain a compatible plugin package.");
    let assets = crate::service::validate_package_assets(plugin);
    report.check("package.assets",assets.is_ok(),assets.err().map(|e|e.to_string()).unwrap_or_else(||"Declared package assets remain inside the package and exist".into()),"Rebuild the plugin with its declared entry, UI and contribution assets included, then update the installed package.");
    if plugin.manifest.runtime.is_process() {
        report.check("process.transport",plugin.manifest.mcp_servers.is_some(),"Process plugins require an MCP transport declaration".into(),"Declare the process runtime with protocol mcp and package an entry for this operating system/architecture.");
    }
    if plugin.manifest.runtime == PluginRuntime::Wasm
        || plugin
            .manifest
            .entry
            .to_ascii_lowercase()
            .ends_with(".wasm")
    {
        report.check(
            "wasm.host",
            cfg!(feature = "wasmtime"),
            "WASM runtime support in this host build".into(),
            "Install a PoemAI build with the wasmtime feature enabled.",
        );
        let header =
            crate::package::resolve_package_asset(&plugin.root_dir, &plugin.manifest.entry)
                .ok()
                .and_then(|path| {
                    let mut file = std::fs::File::open(path).ok()?;
                    let mut bytes = [0; 8];
                    file.read_exact(&mut bytes).ok()?;
                    Some(bytes)
                });
        report.check("wasm.header",header==Some([0,97,115,109,1,0,0,0]),"Entry must be a core WebAssembly v1 binary".into(),"Build the WASI preview1/core WASM entry and package the compiled .wasm file; renaming a JavaScript file is insufficient.");
        report.warning("wasm.validation","Static preflight does not instantiate WASM or prove its imports/exports match the tool ABI.","Use the explicit load/run action to validate initialization and tool exports.");
    }
    if let Some(declaration) = &plugin.manifest.mcp_servers {
        let document = if let Some(relative) = declaration.as_str() {
            crate::package::resolve_package_asset(&plugin.root_dir, relative)
                .map_err(|e| e.to_string())
                .and_then(|path| {
                    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
                    let mut bytes = vec![];
                    file.take(1024 * 1024 + 1)
                        .read_to_end(&mut bytes)
                        .map_err(|e| e.to_string())?;
                    if bytes.len() > 1024 * 1024 {
                        return Err("MCP declaration exceeds 1 MiB".into());
                    }
                    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
                })
        } else {
            Ok(declaration.clone())
        };
        match document {
            Err(error) => report.check(
                "mcp.declaration",
                false,
                error,
                "Fix the package-local MCP JSON declaration and reinstall/update the package.",
            ),
            Ok(document) => {
                let normalized = if document.get("$schema").is_some() {
                    crate::portable_mcp::normalize_portable_mcp(
                        &document,
                        &plugin.root_dir,
                        &crate::portable_mcp::portable_data_directory(&plugin.manifest.id),
                    )
                    .map(|i| (serde_json::json!(i.servers), i.diagnostics))
                    .map_err(|e| e.to_string())
                } else {
                    Ok((
                        document.get("mcpServers").cloned().unwrap_or(document),
                        vec![],
                    ))
                };
                match normalized {
                    Err(error) => report.check(
                        "mcp.declaration",
                        false,
                        error,
                        "Correct the MCP transport declaration and package-relative command paths.",
                    ),
                    Ok((servers, diagnostics)) => {
                        for diagnostic in diagnostics {
                            report.check("mcp.declaration",false,diagnostic,"Correct the rejected MCP server declaration before loading the plugin.");
                        }
                        if let Some(servers) = servers.as_object() {
                            for (name, server) in servers {
                                if let Some(command) =
                                    server.get("command").and_then(|v| v.as_str())
                                {
                                    let configured_path = server
                                        .get("env")
                                        .and_then(|env| env.as_object())
                                        .and_then(|env| {
                                            env.iter().find(|(key, _)| {
                                                if cfg!(windows) {
                                                    key.eq_ignore_ascii_case("PATH")
                                                } else {
                                                    key.as_str() == "PATH"
                                                }
                                            })
                                        })
                                        .and_then(|(_, v)| v.as_str())
                                        .map(std::ffi::OsString::from);
                                    let search_path =
                                        configured_path.or_else(|| std::env::var_os("PATH"));
                                    let found = if command.starts_with("./") {
                                        crate::package::resolve_package_asset(
                                            &plugin.root_dir,
                                            command,
                                        )
                                        .ok()
                                        .filter(|p| executable(p))
                                    } else {
                                        find_executable(command, search_path.as_deref())
                                    };
                                    report.check("mcp.executable",found.is_some(),format!("Server {name}: {}",found.as_ref().map(|p|p.display().to_string()).unwrap_or_else(||format!("executable {command} unavailable on the configured PATH"))),"Install the runtime required by this server (Node.js, Python, Java or .NET as declared), ensure its exact executable name is on PATH, then restart PoemAI. For native hosts include the correct OS/architecture executable and executable permissions.");
                                    #[cfg(windows)]
                                    if command.eq_ignore_ascii_case("python") {
                                        if found.as_ref().is_some_and(|p| {
                                            p.to_string_lossy()
                                                .to_ascii_lowercase()
                                                .contains("windowsapps")
                                        }) {
                                            report.warning("python.app_execution_alias","Python resolves through a Windows App Execution Alias; installation and startup have not been verified.","Install Python from python.org and disable the python.exe Store alias in Windows app execution alias settings if it opens the Store.");
                                        }
                                    }
                                } else if server.get("url").is_some() {
                                    report.warning("mcp.remote","Remote MCP availability and authentication were not contacted during preflight.","Use the explicit MCP connect action and complete authentication when prompted.");
                                } else {
                                    report.check("mcp.transport",false,format!("Server {name} declares neither an executable nor a remote URL"),"Declare a supported stdio command or remote MCP URL.");
                                }
                            }
                        } else {
                            report.check("mcp.declaration",false,"MCP servers must be an object".into(),"Replace the malformed MCP declaration with a server-name to configuration object map.");
                        }
                    }
                }
            }
        }
    }
    report.warning("runtime.not_started","Preflight did not start plugin code or MCP servers, authorize permissions, install dependencies, or perform network requests.","After resolving errors, explicitly load/call the plugin. Runtime dependencies, protocol negotiation, permissions and authentication are checked during that action.");
    report
}
