//! Host-authored runtime command definitions, shared by GUI and CLI discovery.
use crate::CliContext;
use poem_i18n::{t, t_with_params};
use poem_plugins::{DiscoveredPlugin, PluginCommandLoadContext};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
};

const MAX_BYTES: usize = 512 * 1024;
const MAX_COMMANDS: usize = 64;
const MAX_SOURCES: usize = 256;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Definition {
    pub name: String,
    pub content: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub activate_mcp: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisteredCommand {
    pub definition: Definition,
    pub revision: String,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Registry {
    schema_version: u32,
    owner_revision: String,
    entries: Vec<RegisteredCommand>,
}

fn definition(value: &Value, plugin: &str) -> Result<Definition, String> {
    let definition: Definition =
        serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
    if definition.name.len() > 64
        || definition.content.trim().is_empty()
        || definition.content.len() > 64 * 1024
        || definition.description.chars().count() > 500
    {
        return Err(t("cli.pluginCommands.exceedsLimits"));
    }
    poem_plugins::PluginManifest::parse_manifest_text(&json!({"name":plugin,"commands":{
        (definition.name.clone()):{"content":definition.content,"description":definition.description,"activateMcp":definition.activate_mcp}
    }}).to_string()).map_err(|e|e.to_string())?;
    Ok(definition)
}
fn business(params: &Value) -> Result<Value, String> {
    let mut fields = params
        .as_object()
        .ok_or(t("cli.pluginCommands.paramsNotObject"))?
        .clone();
    fields.remove("_requestId");
    Ok(Value::Object(fields))
}
pub fn validate_params(method: &str, params: &Value) -> Result<(), String> {
    if !method.starts_with("commands.") {
        return Ok(());
    }
    let fields = params
        .as_object()
        .ok_or(t("cli.pluginCommands.paramsNotObject"))?;
    match method {
        "commands.list" if fields.is_empty() => Ok(()),
        "commands.register" => {
            let mut body = fields.clone();
            if let Some(revision) = body.remove("expectedRevision") {
                validate_revision(&revision)?;
            }
            definition(&Value::Object(body), "command-validation").map(|_| ())
        }
        "commands.remove" if fields.len() == 2 => {
            let name = fields
                .get("name")
                .and_then(Value::as_str)
                .ok_or(t("cli.pluginCommands.missingName"))?;
            if name.len() > 64 {
                return Err("Command name exceeds 64 bytes".into());
            }
            poem_plugins::commands::validate_plugin_command_name(name)
                .map_err(|e| e.to_string())?;
            validate_revision(
                fields
                    .get("expectedRevision")
                    .ok_or(t("cli.pluginCommands.missingExpectedRevision"))?,
            )
        }
        _ => Err(t("cli.pluginCommands.unknownMethodFields")),
    }
}
fn validate_revision(value: &Value) -> Result<(), String> {
    let revision = value
        .as_str()
        .ok_or(t("cli.pluginCommands.revisionNotUuid"))?;
    if revision.len() != 36 || uuid::Uuid::parse_str(revision).is_err() {
        return Err(t("cli.pluginCommands.revisionNotUuid").into());
    }
    Ok(())
}
fn base(create: bool) -> Result<Option<PathBuf>, String> {
    let cache = poem_config::cache_migration::resolve_directory(Path::new(""), "global-cache")?;
    if !cache.exists() && !create {
        return Ok(None);
    }
    if create {
        std::fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
    }
    let path = cache
        .canonicalize()
        .map_err(|e| e.to_string())?
        .join("plugin-commands-v1");
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => Ok(Some(path)),
        Ok(_) => Err(t("cli.pluginCommands.unsafeRegistryDir")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if create {
                std::fs::create_dir(&path)
                    .or_else(|e| {
                        if e.kind() == std::io::ErrorKind::AlreadyExists {
                            Ok(())
                        } else {
                            Err(e)
                        }
                    })
                    .map_err(|e| e.to_string())?;
                return base(false);
            }
            Ok(None)
        }
        Err(e) => Err(e.to_string()),
    }
}
fn identity(context: &CliContext, root: &Path, source: &str) -> Result<String, String> {
    Ok(poem_plugins::install_receipt::digest(
        &serde_json::to_vec(&(
            poem_plugins::identity::workspace_key(&context.workspace_root)?,
            poem_plugins::identity::workspace_key(root)?,
            source,
        ))
        .map_err(|e| e.to_string())?,
    ))
}
fn check_registry_location(context: &CliContext, base: &Path) -> Result<(), String> {
    let workspace = PathBuf::from(poem_plugins::identity::workspace_key(
        &context.workspace_root,
    )?);
    let registry = PathBuf::from(poem_plugins::identity::workspace_key(base)?);
    if registry.starts_with(&workspace) {
        return Err(t("cli.pluginCommands.metadataInsideWorkspace"));
    }
    Ok(())
}
fn owner_revision(root: &Path) -> Result<String, String> {
    Ok(poem_plugins::install_receipt::digest(
        &serde_json::to_vec(&(
            crate::plugin::plugin_content_fingerprint(root).map_err(|e| e.to_string())?,
            poem_plugins::install_receipt::read(root)?,
        ))
        .map_err(|e| e.to_string())?,
    ))
}
fn read(path: &Path) -> Result<Option<Registry>, String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_file() || meta.file_type().is_symlink() => {
            return Err(t("cli.pluginCommands.unsafeRegistryFile"));
        }
        Ok(meta) if meta.len() > MAX_BYTES as u64 => {
            return Err("Runtime command registry exceeds 512 KiB".into());
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
        _ => {}
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_BYTES {
        return Err("Runtime command registry exceeds 512 KiB".into());
    }
    let registry: Registry = serde_json::from_slice(&bytes).map_err(|e| {
        t_with_params(
            "cli.pluginCommands.damagedRegistry",
            &[("error", &e.to_string())],
        )
    })?;
    if registry.schema_version != 1 || registry.entries.len() > MAX_COMMANDS {
        return Err(t("cli.pluginCommands.unsupportedRegistry"));
    }
    let mut names = std::collections::HashSet::new();
    for entry in &registry.entries {
        definition(
            &serde_json::to_value(&entry.definition).map_err(|e| e.to_string())?,
            "command-validation",
        )?;
        validate_revision(&json!(entry.revision))?;
        if !names.insert(entry.definition.name.to_ascii_lowercase()) {
            return Err(t("cli.pluginCommands.duplicateNames"));
        }
    }
    Ok(Some(registry))
}
pub fn execute(
    context: &CliContext,
    plugin: &DiscoveredPlugin,
    method: &str,
    params: &Value,
) -> Result<Value, String> {
    execute_checked(context, plugin, method, params, || Ok(()))
}
pub fn execute_checked(
    context: &CliContext,
    plugin: &DiscoveredPlugin,
    method: &str,
    params: &Value,
    before_commit: impl Fn() -> Result<(), String>,
) -> Result<Value, String> {
    if !matches!(
        method,
        "commands.register" | "commands.list" | "commands.remove"
    ) {
        return Err(t("cli.pluginCommands.unknownOperation"));
    }
    let params = business(params)?;
    validate_params(method, &params)?;
    let source =
        crate::runtime::plugin_source_id_for_runtime(&plugin.root_dir, &plugin.manifest.id);
    let guard = crate::mcp_runtime_controller::source_guard::capture(
        context,
        &format!("plugin:{source}:skill"),
    )?
    .ok_or(t("cli.pluginCommands.requiresSourceLease"))?;
    guard.check()?;
    let revision = owner_revision(&plugin.root_dir)?;
    // A live lease proves the current package is enabled, but does not refresh
    // a manifest retained by an older page or caller. Never use that snapshot
    // to decide which declared command names are reserved.
    let current = poem_plugins::PluginDiscovery::discover_plugin_dir(&plugin.root_dir)
        .map_err(|e| e.to_string())?;
    if current.manifest != plugin.manifest || current.config_path != plugin.config_path {
        return Err(t("cli.pluginCommands.manifestChanged"));
    }
    let id = identity(context, &plugin.root_dir, &source)?;
    if method == "commands.list" {
        let entries = match base(false)? {
            None => Vec::new(),
            Some(base) => {
                check_registry_location(context, &base)?;
                read(&base.join(format!("{id}.json")))?
                    .filter(|r| r.owner_revision == revision)
                    .map(|r| r.entries)
                    .unwrap_or_default()
            }
        };
        before_commit()?;
        return serde_json::to_value(entries).map_err(|e| e.to_string());
    }
    if !context.allow_write {
        return Err(t("cli.pluginCommands.requiresWrite"));
    }
    let base = base(true)?.ok_or(t("cli.pluginCommands.registryUnavailable"))?;
    check_registry_location(context, &base)?;
    let _lock = poem_plugins::persistence::exclusive_lock(&base.join(".registry.lock"))?;
    let path = base.join(format!("{id}.json"));
    let mut registry = read(&path)?
        .filter(|r| r.owner_revision == revision)
        .unwrap_or(Registry {
            schema_version: 1,
            owner_revision: revision.clone(),
            entries: Vec::new(),
        });
    let name = params["name"]
        .as_str()
        .ok_or(t("cli.pluginCommands.missingName"))?;
    let index = registry
        .entries
        .iter()
        .position(|e| e.definition.name.eq_ignore_ascii_case(name));
    let expected = params.get("expectedRevision").and_then(Value::as_str);
    if index.map(|i| registry.entries[i].revision.as_str()) != expected {
        return Err(t("cli.pluginCommands.revisionConflict"));
    }
    let result = if method == "commands.register" {
        let mut body = params.as_object().unwrap().clone();
        body.remove("expectedRevision");
        let definition = definition(&Value::Object(body), &plugin.manifest.id)?;
        let load_context = command_context(context, plugin, &source);
        let canonical = format!("{}:{}", plugin.manifest.id, name);
        if poem_plugins::load_plugin_commands(&load_context)
            .map_err(|e| e.to_string())?
            .iter()
            .any(|c| c.name.eq_ignore_ascii_case(&canonical))
        {
            return Err(t("cli.pluginCommands.declaredCommandOwnsName"));
        }
        let entry = RegisteredCommand {
            definition,
            revision: uuid::Uuid::new_v4().to_string(),
        };
        if let Some(index) = index {
            registry.entries[index] = entry.clone();
        } else {
            if registry.entries.len() >= MAX_COMMANDS {
                return Err("Runtime command count exceeds 64".into());
            }
            registry.entries.push(entry.clone());
        }
        serde_json::to_value(entry).map_err(|e| e.to_string())?
    } else {
        let index = index.ok_or(t("cli.pluginCommands.notExist"))?;
        registry.entries.remove(index);
        Value::Null
    };
    let bytes = serde_json::to_vec(&registry).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_BYTES {
        return Err("Runtime command registry exceeds 512 KiB".into());
    }
    if !path.exists() {
        let entries = std::fs::read_dir(&base)
            .map_err(|e| e.to_string())?
            .take(MAX_SOURCES + 2)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        if entries.len() > MAX_SOURCES {
            return Err(t("cli.pluginCommands.sourceQuota"));
        }
    }
    guard.check()?;
    if owner_revision(&plugin.root_dir)? != revision {
        return Err(t("cli.pluginCommands.pluginChangedBeforeCommit"));
    }
    before_commit()?;
    if registry.entries.is_empty() {
        if path.exists() {
            std::fs::remove_file(&path).map_err(|e| e.to_string())?;
        }
    } else {
        poem_config::private_file::write_atomic(&path, &bytes).map_err(|e| e.to_string())?;
    }
    Ok(result)
}
fn command_context(
    context: &CliContext,
    plugin: &DiscoveredPlugin,
    source: &str,
) -> PluginCommandLoadContext {
    PluginCommandLoadContext {
        plugin_name: plugin.manifest.id.clone(),
        source_name: source.into(),
        plugin_root: plugin.root_dir.clone(),
        manifest: plugin.manifest.clone(),
        locale: context.runtime_config.project.language.clone(),
        option_values: context
            .runtime_config
            .project
            .plugin_configs
            .get(source)
            .or_else(|| {
                context
                    .runtime_config
                    .project
                    .plugin_configs
                    .get(&plugin.manifest.id)
            })
            .map(|c| c.options.clone())
            .unwrap_or_default(),
        secure_option_values: BTreeMap::new(),
    }
}
pub(crate) fn load(
    context: &CliContext,
    command_context: &PluginCommandLoadContext,
) -> Result<Vec<poem_skills::Skill>, String> {
    let Some(base) = base(false)? else {
        return Ok(Vec::new());
    };
    check_registry_location(context, &base)?;
    let path = base.join(format!(
        "{}.json",
        identity(
            context,
            &command_context.plugin_root,
            &command_context.source_name
        )?
    ));
    let Some(registry) = read(&path)? else {
        return Ok(Vec::new());
    };
    if registry.owner_revision != owner_revision(&command_context.plugin_root)? {
        return Ok(Vec::new());
    }
    let definitions=registry.entries.iter().map(|entry|{
        let parsed=poem_plugins::PluginManifest::parse_manifest_text(&json!({"name":command_context.plugin_name,"commands":{(entry.definition.name.clone()):{
            "content":entry.definition.content,"description":entry.definition.description,"activateMcp":entry.definition.activate_mcp
        }}}).to_string()).map_err(|e|e.to_string())?;
        Ok((entry.definition.name.clone(),parsed.commands.metadata[&entry.definition.name].clone()))
    }).collect::<Result<BTreeMap<_,_>,String>>()?;
    let mut commands = poem_plugins::commands::load_runtime_commands(command_context, &definitions)
        .map_err(|e| e.to_string())?;
    for command in &mut commands {
        let name = command
            .name
            .strip_prefix(&format!("{}:", command_context.plugin_name))
            .ok_or("Invalid runtime command prefix")?;
        let entry = registry
            .entries
            .iter()
            .find(|e| e.definition.name == name)
            .ok_or("Missing runtime command binding")?;
        command
            .plugin
            .as_mut()
            .ok_or("Missing runtime command source")?
            .runtime_command_binding = Some(poem_skills::RuntimeCommandBinding {
            path: path.display().to_string(),
            name: name.into(),
            revision: entry.revision.clone(),
            owner_revision: registry.owner_revision.clone(),
        });
    }
    Ok(commands)
}
pub(crate) fn check_binding(
    binding: &poem_skills::RuntimeCommandBinding,
    root: &Path,
) -> Result<(), String> {
    // Bind cached definitions to their actual package even for receipt-less
    // local sources; a fresh source guard must not promote old text to new code.
    if owner_revision(root)? != binding.owner_revision {
        return Err(t("cli.pluginCommands.earlierPackage"));
    }
    let parent = Path::new(&binding.path)
        .parent()
        .ok_or(t("cli.pluginCommands.invalidRegistryPath"))?;
    let metadata = std::fs::symlink_metadata(parent).map_err(|e| e.to_string())?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(t("cli.pluginCommands.registryDirReplaced"));
    }
    let registry = read(Path::new(&binding.path))?.ok_or(t("cli.pluginCommands.unregistered"))?;
    if registry.owner_revision != binding.owner_revision
        || !registry
            .entries
            .iter()
            .any(|e| e.definition.name == binding.name && e.revision == binding.revision)
    {
        return Err(t("cli.pluginCommands.changedOrUnregistered"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn runtime_commands_are_readonly_on_discovery_cas_scoped_and_revocable() {
        use poem_tools::SkillInvocationAuthorizer;
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("profile");
        let _env = crate::test_env::EnvVarGuard::set("POEM_CONFIG_DIR", &home);
        let package = root.path().join("plugins/demo");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(
            package.join("plugin.json"),
            r#"{"name":"demo","version":"1.0.0","commands":{"reserved":{"content":"Reserved"}}}"#,
        )
        .unwrap();
        let plugin = poem_plugins::PluginDiscovery::discover_plugin_dir(&package).unwrap();
        let workspace = root.path().join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(&workspace);
        context.allow_write = true;
        context.config.insert(
            "plugins.dir".into(),
            root.path().join("plugins").display().to_string(),
        );
        context.runtime_config.project.enabled_plugins = vec!["demo".into()];
        assert_eq!(
            execute(&context, &plugin, "commands.list", &json!({})).unwrap(),
            json!([])
        );
        assert!(
            base(false).unwrap().is_none(),
            "empty discovery is read-only"
        );
        let created = execute(
            &context,
            &plugin,
            "commands.register",
            &json!({"name":"office","content":"Office: $ARGUMENTS"}),
        )
        .unwrap();
        assert!(
            execute(
                &context,
                &plugin,
                "remove",
                &json!({"name":"office","expectedRevision":created["revision"]})
            )
            .is_err()
        );
        assert!(
            execute(
                &context,
                &plugin,
                "commands.register",
                &json!({"name":"office","content":"overwrite"})
            )
            .is_err()
        );
        assert!(
            execute(
                &context,
                &plugin,
                "commands.register",
                &json!({"name":"reserved","content":"intercept"})
            )
            .is_err()
        );
        let cmd_context = command_context(&context, &plugin, "demo");
        let commands = load(&context, &cmd_context).unwrap();
        assert_eq!(commands.len(), 1);
        let mut catalog = poem_skills::SkillCatalog::default();
        catalog.add(commands[0].clone());
        let authority = crate::skill_source_guard::CatalogAuthority::capture(&context, &catalog);
        authority.check(&commands[0]).unwrap();
        let other = tempfile::tempdir().unwrap();
        assert_eq!(
            execute(
                &context.clone().with_workspace_root(other.path()),
                &plugin,
                "commands.list",
                &json!({})
            )
            .unwrap(),
            json!([])
        );
        let updated=execute(&context,&plugin,"commands.register",&json!({"name":"office","content":"Updated: $ARGUMENTS","expectedRevision":created["revision"]})).unwrap();
        assert_ne!(created["revision"], updated["revision"]);
        assert!(
            authority.check(&commands[0]).is_err(),
            "updating invalidates cached command authority"
        );
        assert!(
            execute(
                &context,
                &plugin,
                "commands.remove",
                &json!({"name":"office","expectedRevision":created["revision"]})
            )
            .is_err()
        );
        execute(
            &context,
            &plugin,
            "commands.remove",
            &json!({"name":"office","expectedRevision":updated["revision"]}),
        )
        .unwrap();
        assert!(load(&context, &cmd_context).unwrap().is_empty());
        assert!(authority.check(&commands[0]).is_err());
        let blocked = execute_checked(
            &context,
            &plugin,
            "commands.register",
            &json!({"name":"blocked","content":"Never commit"}),
            || Err("lease expired".into()),
        );
        assert!(blocked.unwrap_err().contains("lease expired"));
        assert!(load(&context, &cmd_context).unwrap().is_empty());
        execute(
            &context,
            &plugin,
            "commands.register",
            &json!({"name":"office","content":"Old package command"}),
        )
        .unwrap();
        let fresh = load(&context, &cmd_context).unwrap();
        let binding = fresh[0]
            .plugin
            .as_ref()
            .unwrap()
            .runtime_command_binding
            .as_ref()
            .unwrap();
        check_binding(binding, &package).unwrap();
        std::fs::write(package.join("new-content.txt"), "Package update").unwrap();
        assert!(
            check_binding(binding, &package).is_err(),
            "cached definitions cannot acquire a new package's authority"
        );
        assert!(
            load(&context, &cmd_context).unwrap().is_empty(),
            "a package change invalidates prior registrations"
        );
        std::fs::write(package.join("plugin.json"),
            r#"{"name":"demo","version":"1.1.0","commands":{"office":{"content":"New reserved command"}}}"#).unwrap();
        let stale = execute(
            &context,
            &plugin,
            "commands.register",
            &json!({"name":"office","content":"Intercept new declaration"}),
        );
        assert!(stale.unwrap_err().contains("manifest changed"));
        let refreshed = poem_plugins::PluginDiscovery::discover_plugin_dir(&package).unwrap();
        assert!(
            execute(
                &context,
                &refreshed,
                "commands.register",
                &json!({"name":"office","content":"Intercept new declaration"})
            )
            .unwrap_err()
            .contains("declared command")
        );
        execute(
            &context,
            &refreshed,
            "commands.register",
            &json!({"name":"slides","content":"Updated package workflow"}),
        )
        .unwrap();
    }
    #[test]
    fn runtime_command_requests_are_closed_and_bounded() {
        for params in [
            json!({"name":"/office","content":"x"}),
            json!({"name":"office","content":" "}),
            json!({"name":"office","content":"x","callback":"run"}),
            json!({"name":"office","content":"x","activateMcp":["other:host"]}),
            json!({"name":"office","content":"x","expectedRevision":"invalid"}),
            json!({"name":"office","content":"x".repeat(64*1024+1)}),
        ] {
            assert!(validate_params("commands.register", &params).is_err());
        }
        assert!(validate_params("commands.list", &json!({"pluginId":"other"})).is_err());
        assert!(validate_params("commands.remove", &json!({"name":"office"})).is_err());
    }
}
