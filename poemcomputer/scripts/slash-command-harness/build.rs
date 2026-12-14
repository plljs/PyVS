use std::{env, fs, path::PathBuf};
fn function(source: &str, name: &str) -> String {
    let start = source.find(name).expect(name);
    let open = start + source[start..].find('{').unwrap();
    let mut depth = 0;
    for (offset, byte) in source.as_bytes()[open..].iter().enumerate() {
        if *byte == b'{' { depth += 1; }
        if *byte == b'}' { depth -= 1; if depth == 0 { return source[start..=open+offset].into(); } }
    }
    panic!("unclosed {name}")
}
fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("../..");
    let runtime = root.join("crates/poem-gui-core/src/runtime.rs");
    println!("cargo:rerun-if-changed={}",runtime.display());
    let cancel = function(&fs::read_to_string(runtime).unwrap(), "pub fn cancel_query_for_session(");
    fs::write(PathBuf::from(env::var("OUT_DIR").unwrap()).join("cancel.rs"),format!("impl SessionCancellation {{ {cancel} }}")).unwrap();
    for (file, names) in [
        ("plan", vec!["pub fn render_plan_for_tui(", "pub fn refresh_session_permission_mode(", "fn is_plan_mode(", "fn current_plan_file_path(", "fn explicit_current_session_id("]),
        ("goal", vec!["pub struct GoalCommandResult {", "fn invalid(", "pub fn execute("]),
    ] {
        let path = root.join(format!("crates/poem-cli/src/{file}.rs"));
        println!("cargo:rerun-if-changed={}", path.display());
        let source = fs::read_to_string(path).unwrap();
        let output = names.iter().map(|name| function(&source,name)).collect::<Vec<_>>().join("\n");
        fs::write(PathBuf::from(env::var("OUT_DIR").unwrap()).join(format!("{file}.rs")),output).unwrap();
    }
}
