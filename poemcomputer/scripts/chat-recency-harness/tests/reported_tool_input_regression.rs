//! Execute the production MultiEdit schema and parser without the agent DLL.
use std::path::{Path,PathBuf};use poem_i18n::{t,t_with_params};
#[derive(Debug)] enum ToolError {InvalidInput{reason:String}}
struct MultiEditProtocolTool;
struct FileMultiEditItem{old_text:String,new_text:String,replace_all:bool}
struct FileMultiEditInput{path:PathBuf,edits:Vec<FileMultiEditItem>}
fn optional_semantic_bool_field(_: &serde_json::Map<String,serde_json::Value>,_:&str,_:&str)->Result<Option<bool>,ToolError>{panic!("empty edits must fail before item parsing")}
fn expand_tool_path(_:&str,_:&Path)->Result<PathBuf,ToolError>{panic!("empty edits must fail before path resolution")}
include!(concat!(env!("OUT_DIR"),"/reported_multiedit_production.rs"));
#[test] fn schema_and_parser_agree_on_empty_edits_without_modifying_the_file(){
 let temp=tempfile::tempdir().unwrap();let file=temp.path().join("tool-test.txt");std::fs::write(&file,"preserve original").unwrap();
 assert_eq!(MultiEditProtocolTool.input_schema()["properties"]["edits"]["minItems"],1);
 assert!(parse_file_multi_edit_input(r#"{"file_path":"tool-test.txt","edits":[]}"#,temp.path()).is_err());
 assert_eq!(std::fs::read_to_string(file).unwrap(),"preserve original");
}
