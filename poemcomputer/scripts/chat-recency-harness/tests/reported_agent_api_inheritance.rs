//! Actual parent protocol resolver and CLI inheritance helper; no live gateway.
struct CliContext {runtime_config:poem_config::ResolvedConfig}
mod runtime {pub(crate) fn effective_model_id_for_context(_:&super::CliContext,model:&str)->String{model.into()}}
mod poem_utils {pub mod model_registry {pub fn default_model_id()->&'static str{"gpt-5"}}}
include!(concat!(env!("OUT_DIR"),"/reported_agent_api_inheritance_production.rs"));
#[test] fn auto_parent_protocol_is_frozen_before_child_model_override(){
 let mut parent=poem_config::ProjectConfig::default();parent.api.format="auto".into();parent.api.provider=Some("openai".into());parent.api.model=Some("gpt-5".into());parent.api.base_url=Some("https://gateway.invalid/v1".into());
 let context=CliContext{runtime_config:poem_config::ResolvedConfig::new(parent,vec![])};
 let inherited=inherited_agent_api_format(&context);assert_eq!(inherited,"responses");
 let child=poem_api::formats::ResolvedFormat::detect(Some(&inherited),"https://gateway.invalid/v1","openai","alternate-child-model");
 assert_eq!(child.format,poem_api::formats::ApiFormat::OpenAiResponses);
}
#[test] fn explicit_parent_protocol_is_preserved(){
 let mut parent=poem_config::ProjectConfig::default();parent.api.format="anthropic".into();parent.api.model=Some("gpt-5".into());
 let context=CliContext{runtime_config:poem_config::ResolvedConfig::new(parent,vec![])};assert_eq!(inherited_agent_api_format(&context),"anthropic");
}
