//! Agent Plugins MCP configuration -> Poem's transport-neutral server records.
use crate::{PluginError, package::invalid};
use serde_json::{Map, Value};
use std::{collections::BTreeMap, path::Path};

pub const MCP_SCHEMA: &str = "https://agent-plugins.org/schemas/1.0.0/mcp.schema.json";

/// Stable and collision-free package data identity, independent of version/root.
pub fn portable_data_directory(plugin_id: &str) -> std::path::PathBuf {
    let identity: String = plugin_id
        .bytes()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    crate::skills::plugin_data_dir_path("agent-plugins").join(identity)
}

#[derive(Debug, Default)]
pub struct McpImport {
    pub servers: BTreeMap<String, Value>,
    pub diagnostics: Vec<String>,
}

pub fn normalize_portable_mcp(
    value: &Value,
    root: &Path,
    data: &Path,
) -> Result<McpImport, PluginError> {
    let object = value
        .as_object()
        .ok_or_else(|| invalid("mcp.json must be an object"))?;
    if object.get("$schema").and_then(Value::as_str) != Some(MCP_SCHEMA)
        || object
            .keys()
            .any(|key| !matches!(key.as_str(), "$schema" | "mcpServers"))
    {
        return Err(invalid("invalid or unsupported portable MCP document"));
    }
    let records = object
        .get("mcpServers")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("mcpServers must be an object"))?;
    let root = root.canonicalize().map_err(|e| invalid(e.to_string()))?;
    let mut result = McpImport::default();
    for (name, config) in records {
        match normalize_server(name, config, &root, data) {
            Ok(config) => {
                result.servers.insert(name.clone(), config);
            }
            Err(error) => result
                .diagnostics
                .push(format!("MCP server {name}: {error}")),
        }
    }
    Ok(result)
}

fn normalize_server(
    name: &str,
    value: &Value,
    root: &Path,
    data: &Path,
) -> Result<Value, PluginError> {
    if name.is_empty() || name.contains(':') {
        return Err(invalid("invalid server name"));
    }
    let source = value
        .as_object()
        .ok_or_else(|| invalid("server must be an object"))?;
    let transport = source
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("server requires type"))?;
    let allowed: &[&str] = match transport {
        "stdio" => &["type", "command", "args", "env", "cwd"],
        "streamable-http" | "sse" => &["type", "url", "headers"],
        _ => return Err(invalid("unsupported MCP transport")),
    };
    if source.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(invalid("unknown MCP server field"));
    }
    let mut result = source.clone();
    if transport == "stdio" {
        let command = source
            .get("command")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("stdio requires command"))?;
        if command.starts_with("./") {
            let resolved = crate::package::resolve_package_asset(root, command)?;
            if !resolved.is_file() {
                return Err(invalid("command must be a file"));
            }
            result.insert("command".into(), external_path(&resolved).into());
        } else if command.contains(['/', '\\', ':', '$'])
            || command.chars().any(char::is_whitespace)
        {
            return Err(invalid(
                "command must be a bare executable or ./package-relative executable, never a shell command",
            ));
        }
        if let Some(args) = source.get("args") {
            let args = args
                .as_array()
                .ok_or_else(|| invalid("args must be an array"))?;
            let expanded = args
                .iter()
                .map(|v| {
                    v.as_str()
                        .map(|s| Value::String(expand(s, root, data)))
                        .ok_or_else(|| invalid("args must contain strings"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            result.insert("args".into(), expanded.into());
        }
        let mut env = string_map(source.get("env"), "env")?;
        if env.keys().any(|key| {
            key.eq_ignore_ascii_case("PLUGIN_ROOT") || key.eq_ignore_ascii_case("PLUGIN_DATA")
        }) {
            return Err(invalid(
                "reserved plugin environment variables cannot be overridden",
            ));
        }
        for value in env.values_mut() {
            *value = expand(value.as_str().unwrap(), root, data).into();
        }
        env.insert("PLUGIN_ROOT".into(), external_path(root).into());
        env.insert("PLUGIN_DATA".into(), external_path(data).into());
        result.insert("env".into(), env.into());
        let cwd = match source.get("cwd") {
            None => root.to_path_buf(),
            Some(value) => {
                let raw = value
                    .as_str()
                    .ok_or_else(|| invalid("cwd must be a string"))?;
                let (base, relative) = if let Some(rest) = raw.strip_prefix("${PLUGIN_ROOT}") {
                    (root, rest.trim_start_matches('/'))
                } else if let Some(rest) = raw.strip_prefix("${PLUGIN_DATA}") {
                    (data, rest.trim_start_matches('/'))
                } else {
                    (root, raw)
                };
                if relative.contains(['\\', ':', '$'])
                    || Path::new(relative).is_absolute()
                    || Path::new(relative).components().any(|c| {
                        !matches!(
                            c,
                            std::path::Component::Normal(_) | std::path::Component::CurDir
                        )
                    })
                {
                    return Err(invalid("cwd escapes plugin root/data directory"));
                }
                let resolved = base.join(relative);
                // Existing ancestors may contain a symlink even if the final directory is missing.
                if base.exists() {
                    let canonical_base = base.canonicalize().map_err(|e| invalid(e.to_string()))?;
                    let mut ancestor = resolved.as_path();
                    while !ancestor.exists() {
                        ancestor = ancestor.parent().ok_or_else(|| invalid("invalid cwd"))?;
                    }
                    if !ancestor
                        .canonicalize()
                        .map_err(|e| invalid(e.to_string()))?
                        .starts_with(canonical_base)
                    {
                        return Err(invalid("cwd symlink escapes package/data directory"));
                    }
                }
                resolved
            }
        };
        result.insert("cwd".into(), external_path(&cwd).into());
    } else {
        let url = source
            .get("url")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("remote MCP requires url"))?;
        let parsed = url::Url::parse(url).map_err(|e| invalid(e.to_string()))?;
        let loopback = match parsed.host() {
            Some(url::Host::Domain(host)) => host == "localhost",
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        };
        if !matches!(parsed.scheme(), "http" | "https")
            || (parsed.scheme() == "http" && !loopback)
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.fragment().is_some()
        {
            return Err(invalid(
                "remote MCP requires HTTPS (HTTP only for loopback), without credentials or fragments",
            ));
        }
        string_map(source.get("headers"), "headers")?;
        if transport == "streamable-http" {
            result.insert("type".into(), "streamable_http".into());
        }
    }
    Ok(Value::Object(result))
}

fn string_map(value: Option<&Value>, label: &str) -> Result<Map<String, Value>, PluginError> {
    let Some(value) = value else {
        return Ok(Map::new());
    };
    let object = value
        .as_object()
        .ok_or_else(|| invalid(format!("{label} must be an object")))?;
    if object.values().any(|v| !v.is_string()) {
        return Err(invalid(format!("{label} values must be strings")));
    }
    Ok(object.clone())
}

/// Keep canonical paths for checks, but do not leak Windows verbatim namespaces to interpreters.
fn external_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let value = if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{}", rest)
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        raw.into_owned()
    };
    if cfg!(windows) {
        value.replace('\\', "/")
    } else {
        value
    }
}

fn expand(input: &str, root: &Path, data: &Path) -> String {
    let mut output = String::new();
    let mut rest = input;
    while let Some(start) = rest.find("${PLUGIN_") {
        output.push_str(&rest[..start]);
        rest = &rest[start..];
        if let Some(after) = rest.strip_prefix("${PLUGIN_ROOT}") {
            output.push_str(&external_path(root));
            rest = after;
        } else if let Some(after) = rest.strip_prefix("${PLUGIN_DATA}") {
            output.push_str(&external_path(data));
            rest = after;
        } else {
            output.push('$');
            rest = &rest[1..];
        }
    }
    output.push_str(rest);
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn interpreter_paths_strip_verbatim_namespace_and_preserve_unc() {
        assert_eq!(
            external_path(Path::new(r"\\?\D:\My Plugins\host.mjs")),
            "D:/My Plugins/host.mjs"
        );
        assert_eq!(
            external_path(Path::new(r"\\?\UNC\server\share\host.py")),
            "//server/share/host.py"
        );
        let temp = tempfile::tempdir().unwrap();
        let value = serde_json::json!({"$schema":MCP_SCHEMA,"mcpServers":{"node":{"type":"stdio","command":"node","args":["${PLUGIN_ROOT}/main.mjs"]}}});
        let import =
            normalize_portable_mcp(&value, temp.path(), &temp.path().join("data")).unwrap();
        assert!(
            !import.servers["node"]["args"][0]
                .as_str()
                .unwrap()
                .contains("?")
        );
    }

    #[test]
    fn stdio_is_normalized_and_bad_entry_is_isolated() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        let value = serde_json::json!({"$schema":MCP_SCHEMA,"mcpServers":{
            "ok":{"type":"stdio","command":"python","args":["${PLUGIN_ROOT}/main.py"],"env":{"DATA":"${PLUGIN_DATA}"}},
            "bad":{"type":"stdio","command":"python main.py"},
            "remote":{"type":"streamable-http","url":"https://example.com/mcp"}
        }});
        let result = normalize_portable_mcp(&value, root.path(), &data).unwrap();
        assert_eq!(result.servers.len(), 2);
        assert_eq!(result.diagnostics.len(), 1);
        assert!(result.servers["ok"]["env"]["PLUGIN_ROOT"].is_string());
        assert!(!data.exists(), "inspection never creates data directories");
    }
    #[test]
    fn expansion_is_single_pass() {
        assert_eq!(
            expand(
                "${PLUGIN_ROOT}",
                Path::new("${PLUGIN_DATA}"),
                Path::new("secret")
            ),
            "${PLUGIN_DATA}"
        );
    }

    #[test]
    fn unsafe_endpoints_reserved_env_and_traversal_are_isolated() {
        let root = tempfile::tempdir().unwrap();
        let document = serde_json::json!({"$schema":MCP_SCHEMA,"mcpServers":{
            "public-http":{"type":"streamable-http","url":"http://example.com/mcp"},
            "secret-url":{"type":"streamable-http","url":"https://user:secret@example.com/mcp"},
            "traversal":{"type":"stdio","command":"python","cwd":"../outside"},
            "reserved-env":{"type":"stdio","command":"python","env":{"plugin_root":"outside"}},
            "local":{"type":"streamable-http","url":"http://[::1]:8080/mcp"}
        }});
        let result =
            normalize_portable_mcp(&document, root.path(), &root.path().join("data")).unwrap();
        assert_eq!(result.servers.len(), 1);
        assert!(result.servers.contains_key("local"));
        assert_eq!(result.diagnostics.len(), 4);
    }
}
