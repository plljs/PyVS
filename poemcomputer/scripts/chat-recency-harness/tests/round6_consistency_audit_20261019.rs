//! Actual parent protocol resolver and CLI inheritance helper; no live gateway.
struct CliContext {runtime_config:poem_config::ResolvedConfig}
mod runtime {pub(crate) fn effective_model_id_for_context(_:&super::CliContext,model:&str)->String{model.into()}}
mod poem_utils {pub mod model_registry {pub fn default_model_id()->&'static str{"gpt-5"}}}
include!(concat!(env!("OUT_DIR"),"/reported_agent_api_inheritance_production.rs"));

#[test]
fn v01_freezing_format_preserves_legacy_azure_provider_identity(){
 let mut parent=poem_config::ProjectConfig::default();parent.api.format="azure".into();parent.api.provider=None;parent.api.model=Some("gpt-5".into());parent.api.base_url=Some("https://azure-fixture.invalid/v1".into());
 let context=CliContext{runtime_config:poem_config::ResolvedConfig::new(parent,vec![])};
 assert_eq!(context.runtime_config.project.api.effective_provider_name(),Some("azure"));
 let mut child=context.runtime_config.project.api.clone();inherit_agent_api(&context, &mut child);
 assert_eq!(child.effective_provider_name(),Some("azure"));assert_eq!(child.format,"responses");
}
#[path="../../../crates/poem-search/src/pattern.rs"]mod production_pattern;
#[test]
fn v04_case_insensitive_literal_offsets_are_original_utf8_boundaries(){
 let text="İ中";let pattern=production_pattern::SearchPattern::case_insensitive("中");let index=pattern.match_starts(text)[0];assert_eq!(index,2);assert!(text.is_char_boundary(index));assert_eq!(&text[index..],"中");
}
#[test]
fn v05_truncated_search_response_is_transport_error(){
 use std::io::{Read,Write};use poem_web::{SearchProvider,HttpSearchProvider,WebError};
 let listener=std::net::TcpListener::bind("127.0.0.1:0").unwrap();let address=listener.local_addr().unwrap();
 let server=std::thread::spawn(move||{let(mut stream,_)=listener.accept().unwrap();stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();let mut request=[0u8;4096];let _=stream.read(&mut request).unwrap();stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 1000\r\nConnection: close\r\n\r\n{\"results\":[]}").unwrap();});
 let result=HttpSearchProvider::new(format!("http://{address}/search")).search("query",1);server.join().unwrap();assert!(matches!(result,Err(WebError::Io{..})));
}

#[test]
fn v06_explicit_session_mutations_preserve_other_session_and_selection() {
 use chat_recency_regression::session::{SessionHandler,MessageData};
 let temp=tempfile::tempdir().unwrap();let work=temp.path().join("workspace");std::fs::create_dir_all(&work).unwrap();
 let h=SessionHandler::new(temp.path().join("gui"));h.set_poemai_working_directory(&work);
 let a=h.create_session(Some("A".into()),Some(work.display().to_string())).unwrap();
 let b=h.create_session(Some("B".into()),Some(work.display().to_string())).unwrap();
 let message=|id:&str| MessageData{id:id.into(),role:"user".into(),content:id.into(),content_blocks:vec![],timestamp:1,status:"complete".into(),thinking:None,process_items:vec![],tool_use:None,tool_uses:vec![]};
 h.add_message_to_session(&a.id,message("a1")).unwrap();h.add_message_to_session(&a.id,message("a2")).unwrap();h.add_message_to_session(&b.id,message("b1")).unwrap();
 assert!(h.truncate_session_before_message(&a.id,"b1").is_err());
 assert_eq!(h.get_session(&b.id).unwrap().messages.len(),1);
 assert_eq!(h.truncate_session_before_message(&a.id,"a2").unwrap(),1);
 assert_eq!(h.get_session(&a.id).unwrap().messages.len(),1);
 h.clear_session_messages(&a.id).unwrap();
 assert_eq!(h.get_session(&a.id).unwrap().messages.len(),0);
 assert_eq!(h.get_session(&b.id).unwrap().messages.len(),1);
 assert_eq!(h.get_current_session().unwrap().id,b.id);
 let fresh=SessionHandler::new(temp.path().join("fresh"));fresh.set_poemai_working_directory(&work);
 assert!(fresh.get_session(&a.id).unwrap().messages.is_empty());
 assert_eq!(fresh.get_session(&b.id).unwrap().messages.len(),1);
}
