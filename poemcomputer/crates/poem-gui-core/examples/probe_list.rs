//! 只读诊断：在真实 GUI 数据目录上量出会话列表各阶段耗时。
//! 运行：cargo run -p poem-gui-core --example probe_list --release
use std::time::Instant;

fn main() {
    let data_dir =
        std::path::PathBuf::from(std::env::var("PROBE_GUI_SESSIONS").unwrap_or_else(|_| {
            std::path::PathBuf::from(std::env::var("APPDATA").unwrap())
                .join("poem-gui")
                .join("sessions")
                .to_string_lossy()
                .into_owned()
        }));
    // 复制到临时目录，避免探针写回真实的摘要缓存。
    let tmp = std::env::temp_dir().join(format!("probe-list-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    for name in ["session-roots.json", "session-summaries.json"] {
        let _ = std::fs::copy(data_dir.join(name), tmp.join(name));
    }
    let t = Instant::now();
    let handler = poem_gui_core::session::SessionHandler::new(tmp.clone());
    println!("new(): {:?}", t.elapsed());
    for round in 1..=4 {
        let t = Instant::now();
        let summaries = handler.list_summaries_across_workspaces();
        println!(
            "round {round}: summaries={} elapsed={:?}",
            summaries.len(),
            t.elapsed()
        );
    }
    let _ = std::fs::remove_dir_all(tmp);
}
