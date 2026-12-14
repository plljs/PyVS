//! Large read-only data files (prompt catalog, tokenizer vocabularies, word lists)
//! are shipped next to the executables instead of being embedded in them, so the
//! CLI and GUI share one copy and the executables stay small.
//!
//! Layout: `<resources>/data/<relative path>`. `<resources>` is searched in order:
//! 1. `POEMAI_BUNDLE_ROOT` (when set),
//! 2. the executable's directory and up to three ancestors: `<dir>` itself when it
//!    is named `resources`, otherwise `<dir>/resources`,
//! 3. the source tree (`crates/poem-gui/resources`) for `cargo run` / `cargo test`.

use std::path::{Path, PathBuf};

fn candidate_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(value) = std::env::var_os("POEMAI_BUNDLE_ROOT").filter(|value| !value.is_empty()) {
        roots.push(PathBuf::from(value));
    }
    if let Ok(executable) = std::env::current_exe() {
        let mut directory = executable.parent().map(Path::to_path_buf);
        for _ in 0..4 {
            let Some(current) = directory else { break };
            if current.file_name().is_some_and(|name| name == "resources") {
                roots.push(current.clone());
            }
            roots.push(current.join("resources"));
            directory = current.parent().map(Path::to_path_buf);
        }
    }
    roots.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("poem-gui")
            .join("resources"),
    );
    roots
}

/// Returns the first existing `<resources>/data/<relative>` path.
pub fn data_path(relative: &str) -> Result<PathBuf, String> {
    let roots = candidate_roots();
    for root in &roots {
        let path = root.join("data").join(relative);
        if path.is_file() {
            return Ok(path);
        }
    }
    let searched = roots
        .iter()
        .map(|root| root.join("data").join(relative).display().to_string())
        .collect::<Vec<_>>()
        .join("; ");
    Err(format!(
        "required data file `{relative}` was not found next to the executable (searched: {searched})"
    ))
}

/// Reads a data file as raw bytes.
pub fn read_data_bytes(relative: &str) -> Result<Vec<u8>, String> {
    let path = data_path(relative)?;
    std::fs::read(&path).map_err(|error| format!("cannot read {}: {error}", path.display()))
}

/// Reads a data file as UTF-8 text.
pub fn read_data_string(relative: &str) -> Result<String, String> {
    let path = data_path(relative)?;
    std::fs::read_to_string(&path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))
}

/// Reads a data file and leaks it so callers can hold `&'static str` slices.
/// Use only from one-time initialisers (`OnceLock`/`LazyLock`).
pub fn read_data_static(relative: &str) -> Result<&'static str, String> {
    read_data_string(relative).map(|text| &*Box::leak(text.into_boxed_str()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn missing_file_reports_searched_locations() {
        let error = super::data_path("does/not/exist.txt").unwrap_err();
        assert!(error.contains("does/not/exist.txt") && error.contains("searched"));
    }
}
