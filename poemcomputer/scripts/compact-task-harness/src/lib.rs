// Compile the real compaction modules without unrelated agent DLL exports.
#[path = "../../../crates/poem-core/src/compact.rs"]
pub mod compact;
#[path = "../../../crates/poem-core/src/compact_summarize.rs"]
pub mod compact_summarize;
