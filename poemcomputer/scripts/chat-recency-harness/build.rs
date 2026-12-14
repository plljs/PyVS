use std::{env, fs, path::PathBuf};
fn function(source: &str, name: &str) -> String {
    let start = source
        .find(name)
        .unwrap_or_else(|| panic!("missing production function {name}"));
    let open = start + source[start..].find('{').unwrap();
    let mut depth = 0;
    for (offset, byte) in source.as_bytes()[open..].iter().enumerate() {
        if *byte == b'{' {
            depth += 1;
        }
        if *byte == b'}' {
            depth -= 1;
            if depth == 0 {
                return source[start..=open + offset].to_string();
            }
        }
    }
    panic!("unclosed function {name}")
}
fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("../..");
    let path = root.join("crates/poem-cli/src/memory.rs");
    println!("cargo:rerun-if-changed={}", path.display());
    let source = fs::read_to_string(&path).unwrap();
    let names = [
        "pub(crate) fn is_legacy_native_projection(",
        "fn memory_async_runtime(",
        "pub(crate) fn run_memory_async<",
        "pub fn memory_mode(",
        "pub fn persistent_memory_database_path(",
        "pub fn memory_workspace_id(",
        "pub(crate) fn memory_access_context(",
        "pub fn list_persistent_memories(",
        "pub fn save_persistent_memory(",
        "pub fn save_persistent_memory_with_metadata(",
        "pub fn delete_persistent_memory(",
        "pub fn export_persistent_memories(",
        "pub fn import_persistent_memories(",
        "pub fn load_persistent_memory_section(",
    ];
    let mut output = names
        .iter()
        .map(|name| function(&source, name))
        .collect::<Vec<_>>()
        .join("\n");
    let cli = root.join("crates/poem-cli/src/config.rs");
    println!("cargo:rerun-if-changed={}", cli.display());
    output.push_str(&function(
        &fs::read_to_string(cli).unwrap(),
        "fn writable_user_settings_path(",
    ));
    fs::write(
        PathBuf::from(env::var("OUT_DIR").unwrap()).join("native_memory_production.rs"),
        output,
    )
    .unwrap();
    let settings = root.join("crates/poem-cli/src/settings_path.rs");
    println!("cargo:rerun-if-changed={}", settings.display());
    let source = fs::read_to_string(settings).unwrap();
    let path_names = [
        "pub fn writable_config_file_for_set(",
        "pub fn writable_user_settings_path(",
        "fn default_user_settings_path(",
        "pub fn map_config_error(",
        "pub fn reload_context_after_settings_commit(",
    ];
    let path_functions = path_names
        .iter()
        .map(|name| function(&source, name))
        .collect::<Vec<_>>()
        .join("\n");
    let source = fs::read_to_string(root.join("crates/poem-cli/src/config.rs")).unwrap();
    let names = [
        "fn format_command_output(",
        "pub fn render_config_get(",
        "pub fn set_config_with_source(",
        "pub fn reset_config_with_source(",
        "pub(crate) fn get_config_path_for_source(",
        "fn writable_user_settings_path(",
        "fn writable_project_settings_path(",
        "fn writable_local_settings_path(",
    ];
    let functions = names
        .iter()
        .map(|name| function(&source, name))
        .collect::<Vec<_>>()
        .join("\n");
    let output = format!(
        "mod settings_path {{ use super::*; use poem_config::discover_project_config; {path_functions} }}\nmod cli_config {{ use super::*; use settings_path::*; use poem_config::commands::{{CommandOutput,config_get,config_set,config_reset}}; {functions} }}"
    );
    fs::write(
        PathBuf::from(env::var("OUT_DIR").unwrap()).join("round3_cli_production.rs"),
        output,
    )
    .unwrap();

    let prompt = root.join("crates/poem-gui/src/commands/prompts.rs");
    println!("cargo:rerun-if-changed={}", prompt.display());
    let source = fs::read_to_string(prompt).unwrap();
    let defaults = function(&source, "pub fn defaults() -> Vec<PromptTemplate>");
    let functions = [
        "pub fn list_prompt_templates(",
        "pub fn save_prompt_template(",
        "pub fn delete_prompt_template(",
    ]
    .iter()
    .map(|name| function(&source, name))
    .collect::<Vec<_>>()
    .join("\n");
    fs::write(
        PathBuf::from(env::var("OUT_DIR").unwrap()).join("round3_prompt_production.rs"),
        format!("impl PromptTemplate {{ {defaults} }}\n{functions}"),
    )
    .unwrap();
    let permission = root.join("crates/poem-gui/src/commands/permission.rs");
    println!("cargo:rerun-if-changed={}", permission.display());
    let source = fs::read_to_string(permission).unwrap();
    let functions = [
        "pub fn handle_permission_response(",
        "fn same_terminal_command_request(",
        "fn permission_request_command(",
        "fn webfetch_domain_permission_pattern(",
        "pub fn validate_permission_response(",
        "fn validate_edited_shell_rule(",
        "fn persist_always_allow_rule_for_request(",
    ]
    .iter()
    .map(|name| function(&source, name))
    .collect::<Vec<_>>()
    .join("\n");
    fs::write(
        PathBuf::from(env::var("OUT_DIR").unwrap()).join("round3_permission_production.rs"),
        functions,
    )
    .unwrap();
    let core = root.join("crates/poem-gui/src/commands/core.rs");
    println!("cargo:rerun-if-changed={}", core.display());
    fs::write(
        PathBuf::from(env::var("OUT_DIR").unwrap()).join("round3_query_overrides_production.rs"),
        function(
            &fs::read_to_string(core).unwrap(),
            "pub(crate) fn query_config_overrides(",
        ),
    )
    .unwrap();
    let config = root.join("crates/poem-gui/src/commands/config.rs");
    println!("cargo:rerun-if-changed={}", config.display());
    let source = fs::read_to_string(config).unwrap();
    let functions = [
        "fn gui_collection_defaults(",
        "pub(crate) fn read_gui_items<",
        "pub(crate) fn mutate_gui_items<",
    ]
    .iter()
    .map(|name| function(&source, name))
    .collect::<Vec<_>>()
    .join("\n");
    fs::write(
        PathBuf::from(env::var("OUT_DIR").unwrap()).join("round3_collections_production.rs"),
        functions,
    )
    .unwrap();
    let path = root.join("crates/poem-gui/src/commands/permissions_config.rs");
    println!("cargo:rerun-if-changed={}", path.display());
    let source = fs::read_to_string(path).unwrap();
    let names = [
        "pub struct PermissionRule {",
        "pub struct EditablePermissionRule {",
        "pub fn apply_standard_permissions(",
        "fn push_permission_rule_from_standard(",
        "pub fn parse_standard_permission_rule(",
        "fn terminal_name_for_tool(",
        "pub fn dedupe_permission_rules(",
        "pub fn normalize_permission_behavior(",
        "fn editable_permission_rules_for_workspace(",
    ];
    let output = names
        .iter()
        .map(|name| {
            let body = function(&source, name);
            if name.starts_with("pub struct") {
                format!("#[derive(Debug,Clone,serde::Serialize,serde::Deserialize)]\n{body}")
            } else {
                body
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(
        PathBuf::from(env::var("OUT_DIR").unwrap()).join("round3_rule_sources_production.rs"),
        output,
    )
    .unwrap();
    let source = fs::read_to_string(root.join("crates/poem-gui/src/commands/config.rs")).unwrap();
    let names = [
        "pub struct ApiProfile {",
        "pub struct ApiModelSettings {",
        "fn default_api_provider(",
        "fn default_api_kind(",
        "fn default_profile_max_tokens(",
        "fn clamp_max_tokens(",
        "pub fn save_api_profile(",
        "fn read_api_profiles(",
        "fn write_api_profiles(",
    ];
    let output = names
        .iter()
        .map(|name| {
            let body = function(&source, name);
            if name.starts_with("pub struct") {
                format!("#[derive(Debug,Clone,Default,Serialize,Deserialize)]\n{body}")
            } else {
                body
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(
        PathBuf::from(env::var("OUT_DIR").unwrap()).join("round4_profiles_production.rs"),
        output,
    )
    .unwrap();

    let path = root.join("crates/poem-gui/src/commands/plugin_catalog.rs");
    println!("cargo:rerun-if-changed={}", path.display());
    fs::write(
        PathBuf::from(env::var("OUT_DIR").unwrap()).join("round4_mcp_desired_production.rs"),
        function(
            &fs::read_to_string(path).unwrap(),
            "pub async fn set_plugin_enabled(",
        ),
    )
    .unwrap();
    let path = root.join("crates/poem-cli/src/session.rs");
    println!("cargo:rerun-if-changed={}", path.display());
    let source = fs::read_to_string(path).unwrap();
    let output = [
        "fn recover_legacy_resume_plan_file_if_remote(",
        "fn is_remote_file_persistence_environment(",
    ]
    .iter()
    .map(|name| function(&source, name))
    .collect::<Vec<_>>()
    .join("\n");
    fs::write(
        PathBuf::from(env::var("OUT_DIR").unwrap()).join("round5_plan_production.rs"),
        output,
    )
    .unwrap();
    let path = root.join("crates/poem-gui/src/commands/cache.rs");
    println!("cargo:rerun-if-changed={}", path.display());
    fs::write(
        PathBuf::from(env::var("OUT_DIR").unwrap()).join("round5_cache_production.rs"),
        function(
            &fs::read_to_string(path).unwrap(),
            "pub fn inspect_poemai_cache(",
        ),
    )
    .unwrap();
    let path=root.join("crates/poem-tools/src/lib.rs");
    println!("cargo:rerun-if-changed={}",path.display());
    let source=fs::read_to_string(path).unwrap();
    let schema=function(&source[source.find("impl Tool for MultiEditProtocolTool").unwrap()..],"fn input_schema(&self)");
    let functions=["fn parse_file_multi_edit_input(","fn parse_strict_object(","fn required_string_field<"].iter().map(|name|function(&source,name)).collect::<Vec<_>>().join("\n");
    fs::write(PathBuf::from(env::var("OUT_DIR").unwrap()).join("reported_multiedit_production.rs"),format!("impl MultiEditProtocolTool {{ {schema} }}\n{functions}")).unwrap();

    let path=root.join("crates/poem-cli/src/agent_runtime.rs");
    println!("cargo:rerun-if-changed={}",path.display());
    let agent_source=fs::read_to_string(path).unwrap();
    let helper=format!("{}\n{}", function(&agent_source,"fn inherited_agent_api_format("),function(&agent_source,"fn inherit_agent_api("));
    let path=root.join("crates/poem-api/src/formats/mod.rs");
    println!("cargo:rerun-if-changed={}",path.display());
    let source=fs::read_to_string(path).unwrap();
    let mut format_source=String::new();
    for name in ["pub enum ApiFormat {","impl ApiFormat {","pub struct ResolvedFormat {","impl ResolvedFormat {"] {
        if name.starts_with("pub "){format_source.push_str("#[derive(Debug,Clone,Copy,PartialEq,Eq)]\n");}
        format_source.push_str(&function(&source,name));format_source.push('\n');
    }
    fs::write(PathBuf::from(env::var("OUT_DIR").unwrap()).join("reported_agent_api_inheritance_production.rs"),format!("mod poem_api {{ pub mod formats {{ {format_source} }} }}\n{helper}")).unwrap();

    let path=root.join("crates/poem-cli/src/theme.rs");
    println!("cargo:rerun-if-changed={}",path.display());
    let source=fs::read_to_string(path).unwrap();
    fs::write(PathBuf::from(env::var("OUT_DIR").unwrap()).join("round6_theme_production.rs"),format!("{}\n{}",function(&source,"pub fn render_theme("),function(&source,"fn available_theme_names("))).unwrap();

    let path=root.join("crates/poem-gui/src/commands/config.rs");
    println!("cargo:rerun-if-changed={}",path.display());
    let source=fs::read_to_string(path).unwrap();
    fs::write(PathBuf::from(env::var("OUT_DIR").unwrap()).join("workspace_default_production.rs"),format!("{}\n{}",function(&source,"fn default_work_directory("),function(&source,"pub(crate) fn read_default_work_directory("))).unwrap();

}
