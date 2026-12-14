use std::{collections::BTreeMap, path::PathBuf};
#[derive(Debug)]
pub enum CliError { InvalidInput {reason: String}, Config {reason: String}, PermissionDenied }
impl std::fmt::Display for CliError {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {write!(f,"{self:?}")}
}
#[derive(Default)]
pub struct Project { pub permission_mode: String }
#[derive(Default)]
pub struct RuntimeConfig { pub permission_mode: String, pub project: Project }
pub struct CliContext {pub workspace_root: PathBuf,pub config:BTreeMap<String,String>,pub runtime_config:RuntimeConfig,pub allow_write:bool}
#[derive(Default)]
pub struct Token(std::sync::atomic::AtomicBool);
impl Token {fn cancel(&self) {self.0.store(true,std::sync::atomic::Ordering::Relaxed);}}
pub struct Active {session_id:String}
pub struct SessionCancellation {
    active_query_id:parking_lot::Mutex<Option<u64>>,
    active_query:parking_lot::Mutex<Option<Active>>,
    cancel_token:parking_lot::Mutex<Option<Token>>,
}
include!(concat!(env!("OUT_DIR"),"/cancel.rs"));
pub mod editor { pub fn open_in_editor(_: &std::path::Path)->Result<(),crate::CliError> {panic!("test must not launch an editor")} }
pub mod runtime {
    pub fn session_plan_file_path_for_runtime(c:&crate::CliContext,id:&poem_protocol::SessionId)->Result<std::path::PathBuf,crate::CliError> {Ok(c.workspace_root.join(format!("{}.md",id.as_str())))}
    pub struct Catalog;
    impl Catalog {pub fn find(&self,_:&str)->Option<()> {None}}
    pub struct Definition {pub agent_type:String}
    pub fn load_skill_catalog_for_runtime_with_live_mcp(_:&crate::CliContext)->Catalog {Catalog}
    pub fn load_agent_definitions_for_runtime(_:&crate::CliContext)->Vec<Definition> {vec![]}
}
pub mod plan {
    use crate::{CliContext,CliError,editor::open_in_editor};
    use poem_protocol::SessionId;
    use poem_i18n::t_with_params;
    use std::fs;
    const CURRENT_SESSION_ID_KEYS:&[&str]=&["currentSessionId","current_session_id","sessionId"];
    include!(concat!(env!("OUT_DIR"),"/plan.rs"));
}
pub mod goal {
    use crate::{CliContext,CliError};
    use poem_protocol::SessionId;
    use poem_session::goal::{GoalState,GoalStatus,GoalStore,session_goal_path};
    include!(concat!(env!("OUT_DIR"),"/goal.rs"));
}
#[cfg(test)] mod tests {
    use super::*;
    fn context(root:&std::path::Path,mode:&str)->CliContext {
        CliContext {workspace_root:root.into(),config:BTreeMap::from([("currentSessionId".into(),"fixture-session".into())]),runtime_config:RuntimeConfig {permission_mode:mode.into(),project:Project {permission_mode:mode.into()}},allow_write:true}
    }
    #[test] fn goal_controls_only_cancel_their_own_session() {
        let runtime=SessionCancellation {active_query_id:parking_lot::Mutex::new(Some(1)),active_query:parking_lot::Mutex::new(Some(Active{session_id:"a".into()})),cancel_token:parking_lot::Mutex::new(Some(Token::default()))};
        assert!(!runtime.cancel_query_for_session("b"));
        assert!(!runtime.cancel_token.lock().as_ref().unwrap().0.load(std::sync::atomic::Ordering::Relaxed));
        assert!(runtime.cancel_query_for_session("a"));
        assert!(runtime.cancel_token.lock().as_ref().unwrap().0.load(std::sync::atomic::Ordering::Relaxed));
    }
    #[test] fn plan_commands_survive_refresh_and_restore_previous_mode() {
        let root=tempfile::tempdir().unwrap();
        let mut c=context(root.path(),"allow");
        assert!(!plan::render_plan_for_tui(&mut c,Some("on")).unwrap().contains("should_query"));
        assert!(plan::render_plan_for_tui(&mut c,Some("investigate first task")).unwrap().contains("should_query=true"));
        assert!(plan::render_plan_for_tui(&mut c,Some("investigate another task")).unwrap().contains("should_query=true"));
        let mut refreshed=context(root.path(),"allow");
        plan::refresh_session_permission_mode(&c,&mut refreshed);
        assert_eq!(refreshed.runtime_config.permission_mode,"plan");
        plan::render_plan_for_tui(&mut refreshed,Some("off")).unwrap();
        assert_eq!(refreshed.runtime_config.permission_mode,"allow");
        let mut next=context(root.path(),"allow");
        plan::refresh_session_permission_mode(&refreshed,&mut next);
        assert_eq!(next.runtime_config.permission_mode,"allow");
        let mut changed=context(root.path(),"deny");
        plan::refresh_session_permission_mode(&c,&mut changed);
        assert_eq!(changed.runtime_config.permission_mode,"deny");
    }
    #[test] fn plan_off_without_plan_is_noop() {
        let root=tempfile::tempdir().unwrap();let mut c=context(root.path(),"allow");
        plan::render_plan_for_tui(&mut c,Some("off")).unwrap();assert_eq!(c.runtime_config.permission_mode,"allow");
    }
    #[test] fn plan_read_failure_is_not_reported_as_empty_plan() {
        let root=tempfile::tempdir().unwrap();let mut c=context(root.path(),"ask");
        plan::render_plan_for_tui(&mut c,Some("on")).unwrap();
        std::fs::create_dir(root.path().join("fixture-session.md")).unwrap();
        assert!(plan::render_plan_for_tui(&mut c,None).unwrap_err().to_string().contains("cannot read plan"));
    }
    #[test] fn goals_keep_session_isolation_and_validate_lifecycle() {
        let root=tempfile::tempdir().unwrap();let mut c=context(root.path(),"ask");
        let args=|s:&str|s.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert!(goal::execute(&mut c,&args("start inspect --max-turns 2"),false).unwrap().follow_up_prompt.is_some());
        assert!(goal::execute(&mut c,&[],false).unwrap().follow_up_prompt.is_none());
        goal::execute(&mut c,&args("pause"),false).unwrap();
        assert!(goal::execute(&mut c,&args("resume"),false).unwrap().follow_up_prompt.is_some());
        assert!(goal::execute(&mut c,&args("complete"),false).is_err());
        c.config.insert("currentSessionId".into(),"another-session".into());
        assert!(goal::execute(&mut c,&[],false).unwrap().output.contains("No goal"));
        assert!(goal::execute(&mut c,&args("resume"),false).is_err());
    }
}
