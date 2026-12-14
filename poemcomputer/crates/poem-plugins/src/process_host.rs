//! Language-independent extension processes use the shared MCP stdio supervisor.
//! No shell command interpolation, implicit builds, npm/pip installs or dynamic libraries.
use crate::{
    PluginError,
    package::{PluginRuntime, invalid},
};
use serde_json::{Map, Value, json};

/// Choose an explicit platform entry, never guess a binary from directory contents.
pub fn select_entry(
    runtime: PluginRuntime,
    host: &Map<String, Value>,
) -> Result<String, PluginError> {
    let default = host
        .get("entry")
        .map(|v| v.as_str().ok_or_else(|| invalid("entry must be a string")))
        .transpose()?;
    let entries = host
        .get("entries")
        .map(|v| {
            v.as_object()
                .ok_or_else(|| invalid("entries must be a platform map"))
        })
        .transpose()?;
    if let Some(entries) = entries {
        for (platform, value) in entries {
            if ![
                "default",
                "windows",
                "linux",
                "macos",
                "windows-x86_64",
                "windows-aarch64",
                "linux-x86_64",
                "linux-aarch64",
                "macos-x86_64",
                "macos-aarch64",
            ]
            .contains(&platform.as_str())
            {
                return Err(invalid("unsupported entry platform"));
            }
            validate_entry(
                runtime,
                value
                    .as_str()
                    .ok_or_else(|| invalid("platform entry must be a string"))?,
            )?;
        }
    }
    let target = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let selected = entries
        .and_then(|e| {
            e.get(&target)
                .or_else(|| e.get(std::env::consts::OS))
                .or_else(|| e.get("default"))
        })
        .and_then(Value::as_str)
        .or(default)
        .ok_or_else(|| invalid(format!("plugin has no entry for {target}")))?;
    validate_entry(runtime, selected)?;
    Ok(selected.to_owned())
}

pub fn validate_entry(runtime: PluginRuntime, entry: &str) -> Result<(), PluginError> {
    let path = std::path::Path::new(entry);
    if entry.is_empty()
        || entry.contains(':')
        || entry.contains('\\')
        || path.is_absolute()
        || path.components().any(|p| {
            !matches!(
                p,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        })
    {
        return Err(invalid("process entry must stay inside the plugin package"));
    }
    let lower = entry.to_ascii_lowercase();
    let valid = match runtime {
        PluginRuntime::Node => [".js", ".mjs", ".cjs"].iter().any(|e| lower.ends_with(e)),
        PluginRuntime::Python => lower.ends_with(".py"),
        PluginRuntime::Java => lower.ends_with(".jar"),
        PluginRuntime::Dotnet => lower.ends_with(".dll"),
        PluginRuntime::Native => ![".dll", ".so", ".dylib", ".bat", ".cmd", ".ps1", ".sh"]
            .iter()
            .any(|e| lower.ends_with(e)),
        _ => false,
    };
    if !valid {
        return Err(invalid("entry extension does not match process runtime"));
    }
    Ok(())
}

/// Produce the very same transport records as an explicit MCP plugin.
/// The existing runtime performs canonical path resolution and reserved-variable injection.
pub fn declaration(
    id: &str,
    runtime: PluginRuntime,
    host: &Map<String, Value>,
) -> Result<Value, PluginError> {
    if host.keys().any(|k| {
        !matches!(
            k.as_str(),
            "kind" | "entry" | "entries" | "protocol" | "args" | "env"
        )
    }) {
        return Err(invalid(
            "unknown process runtime option; supported: kind, entry, entries, protocol, args, env",
        ));
    }
    if host.get("protocol").and_then(Value::as_str) != Some("mcp") {
        return Err(invalid("process runtime requires protocol: mcp"));
    }
    let entry = select_entry(runtime, host)?;
    let root_entry = format!("${{PLUGIN_ROOT}}/{entry}");
    let (command, mut args) = match runtime {
        PluginRuntime::Node => ("node".to_owned(), vec![root_entry]),
        PluginRuntime::Python => ("python".to_owned(), vec!["-u".into(), root_entry]),
        PluginRuntime::Java => ("java".to_owned(), vec!["-jar".into(), root_entry]),
        PluginRuntime::Dotnet => ("dotnet".to_owned(), vec![root_entry]),
        PluginRuntime::Native => (format!("./{entry}"), vec![]),
        _ => return Err(invalid("runtime is not a process host")),
    };
    if let Some(extra) = host.get("args") {
        let extra = extra
            .as_array()
            .ok_or_else(|| invalid("runtime args must be an array"))?;
        if extra.len() > 128 {
            return Err(invalid("too many runtime arguments"));
        }
        for arg in extra {
            let arg = arg
                .as_str()
                .filter(|s| !s.contains('\0'))
                .ok_or_else(|| invalid("runtime argument must be a string without NUL"))?;
            args.push(arg.to_owned());
        }
    }
    let env = host.get("env").cloned().unwrap_or_else(|| json!({}));
    let env_map = env
        .as_object()
        .ok_or_else(|| invalid("runtime env must be an object"))?;
    for (key, value) in env_map {
        if key.is_empty()
            || key.contains(['=', '\0'])
            || key.eq_ignore_ascii_case("PLUGIN_ROOT")
            || key.eq_ignore_ascii_case("PLUGIN_DATA")
            || !value.as_str().is_some_and(|s| !s.contains('\0'))
        {
            return Err(invalid("invalid or reserved process environment variable"));
        }
    }
    Ok(json!({"$schema": crate::portable_mcp::MCP_SCHEMA,
        "mcpServers": { format!("{id}-host"): {"type":"stdio", "command":command, "args":args, "env":env}}}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn platform_entries_choose_current_target_and_validate_other_paths() {
        let key = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
        let host =
            json!({"entry":"fallback.exe","entries":{key:"selected.exe","default":"generic.exe"}});
        assert_eq!(
            select_entry(PluginRuntime::Native, host.as_object().unwrap()).unwrap(),
            "selected.exe"
        );
        let bad = json!({"entry":"fallback.exe","entries":{"default":"../escape.exe"}});
        assert!(select_entry(PluginRuntime::Native, bad.as_object().unwrap()).is_err());
    }
    #[test]
    fn languages_generate_argument_vectors() {
        for (kind, entry, command) in [
            (PluginRuntime::Node, "main.mjs", "node"),
            (PluginRuntime::Python, "main.py", "python"),
            (PluginRuntime::Native, "bin/host.exe", "./bin/host.exe"),
            (PluginRuntime::Java, "host.jar", "java"),
            (PluginRuntime::Dotnet, "host.dll", "dotnet"),
        ] {
            let host = json!({"protocol":"mcp", "entry":entry, "args":["a b", "$(never)"]});
            let result = declaration("demo", kind, host.as_object().unwrap()).unwrap();
            assert_eq!(result["mcpServers"]["demo-host"]["command"], command);
            assert_eq!(
                result["mcpServers"]["demo-host"]["args"]
                    .as_array()
                    .unwrap()
                    .last()
                    .unwrap(),
                "$(never)"
            );
        }
    }
    #[test]
    fn reject_unsafe_and_ambiguous_hosts() {
        for host in [
            json!({"entry":"main.py"}),
            json!({"entry":"../main.py","protocol":"mcp"}),
            json!({"entry":"main.py","protocol":"mcp","env":{"plugin_root":"x"}}),
            json!({"entry":"main.py","protocol":"mcp","command":"evil"}),
        ] {
            assert!(declaration("demo", PluginRuntime::Python, host.as_object().unwrap()).is_err());
        }
        assert!(validate_entry(PluginRuntime::Native, "host.dll").is_err());
    }
}
