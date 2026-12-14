//! LSP 异步诊断注册表。

use crate::{Diagnostic, DiagnosticSeverity};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub const MAX_DIAGNOSTICS_PER_FILE: usize = 10;
pub const MAX_TOTAL_DIAGNOSTICS: usize = 30;
pub const MAX_DELIVERED_FILES: usize = 500;

/// 带 URI 的诊断文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticFile {
    pub uri: String,
    pub diagnostics: Vec<Diagnostic>,
}

/// 待交付诊断。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingLspDiagnostic {
    pub server_name: String,
    pub files: Vec<DiagnosticFile>,
    pub timestamp_ms: u64,
    pub attachment_sent: bool,
}

/// 交付结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspDiagnosticDelivery {
    pub server_name: String,
    pub files: Vec<DiagnosticFile>,
}

#[derive(Debug, Clone, Default)]
pub struct LspDiagnosticRegistry {
    pending: BTreeMap<String, PendingLspDiagnostic>,
    delivered: BTreeMap<String, BTreeSet<String>>,
    delivered_order: VecDeque<String>,
    next_id: u64,
}

impl LspDiagnosticRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(
        &mut self,
        server_name: impl Into<String>,
        files: Vec<DiagnosticFile>,
        timestamp_ms: u64,
    ) -> String {
        self.next_id += 1;
        let id = format!("diag-{}", self.next_id);
        self.pending.insert(
            id.clone(),
            PendingLspDiagnostic {
                server_name: server_name.into(),
                files,
                timestamp_ms,
                attachment_sent: false,
            },
        );
        id
    }

    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    pub fn check(&mut self) -> Vec<LspDiagnosticDelivery> {
        let mut all_files = Vec::new();
        let mut server_names = BTreeSet::new();
        for diagnostic in self.pending.values_mut() {
            if !diagnostic.attachment_sent {
                all_files.extend(diagnostic.files.clone());
                server_names.insert(diagnostic.server_name.clone());
                diagnostic.attachment_sent = true;
            }
        }
        self.pending
            .retain(|_, diagnostic| !diagnostic.attachment_sent);
        if all_files.is_empty() {
            return Vec::new();
        }

        let mut files = self.deduplicate_files(all_files);
        limit_diagnostic_volume(&mut files);
        files.retain(|file| !file.diagnostics.is_empty());
        if files.is_empty() {
            return Vec::new();
        }

        for file in &files {
            for diagnostic in &file.diagnostics {
                let key = diagnostic_key(diagnostic);
                self.remember_delivered(&file.uri, key);
            }
        }

        vec![LspDiagnosticDelivery {
            server_name: server_names.into_iter().collect::<Vec<_>>().join(", "),
            files,
        }]
    }

    /// A publishDiagnostics notification replaces this file's previous snapshot.
    /// Forget resolved entries so a later recurrence is genuinely new again.
    pub fn publish(&mut self, server: &str, file: DiagnosticFile, timestamp_ms: u64) {
        for pending in self.pending.values_mut() {
            pending.files.retain(|previous| previous.uri != file.uri);
        }
        self.pending.retain(|_, pending| !pending.files.is_empty());
        let current = file
            .diagnostics
            .iter()
            .map(diagnostic_key)
            .collect::<BTreeSet<_>>();
        if current.is_empty() {
            self.clear_delivered_for_file(&file.uri);
        } else if let Some(previous) = self.delivered.get_mut(&file.uri) {
            previous.retain(|key| current.contains(key));
        }
        self.register(server, vec![file], timestamp_ms);
    }

    pub fn clear_pending(&mut self) {
        self.pending.clear();
    }

    pub fn reset(&mut self) {
        self.pending.clear();
        self.delivered.clear();
        self.delivered_order.clear();
    }

    pub fn clear_delivered_for_file(&mut self, uri: &str) {
        self.delivered.remove(uri);
        self.delivered_order.retain(|item| item != uri);
    }

    fn deduplicate_files(&self, files: Vec<DiagnosticFile>) -> Vec<DiagnosticFile> {
        let mut by_uri: BTreeMap<String, DiagnosticFile> = BTreeMap::new();
        let mut seen_in_batch: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

        for file in files {
            let output = by_uri
                .entry(file.uri.clone())
                .or_insert_with(|| DiagnosticFile {
                    uri: file.uri.clone(),
                    diagnostics: Vec::new(),
                });
            let seen = seen_in_batch.entry(file.uri.clone()).or_default();
            let previously = self.delivered.get(&file.uri);
            for diagnostic in file.diagnostics {
                let key = diagnostic_key(&diagnostic);
                if seen.contains(&key) || previously.is_some_and(|set| set.contains(&key)) {
                    continue;
                }
                seen.insert(key);
                output.diagnostics.push(diagnostic);
            }
        }

        by_uri
            .into_values()
            .filter(|file| !file.diagnostics.is_empty())
            .collect()
    }

    fn remember_delivered(&mut self, uri: &str, key: String) {
        if !self.delivered.contains_key(uri) {
            self.delivered_order.push_back(uri.to_string());
            while self.delivered_order.len() > MAX_DELIVERED_FILES {
                if let Some(oldest) = self.delivered_order.pop_front() {
                    self.delivered.remove(&oldest);
                }
            }
        }
        self.delivered
            .entry(uri.to_string())
            .or_default()
            .insert(key);
    }
}

fn limit_diagnostic_volume(files: &mut [DiagnosticFile]) {
    let mut total = 0usize;
    for file in files {
        file.diagnostics
            .sort_by_key(|diag| severity_rank(diag.severity));
        if file.diagnostics.len() > MAX_DIAGNOSTICS_PER_FILE {
            file.diagnostics.truncate(MAX_DIAGNOSTICS_PER_FILE);
        }
        let remaining = MAX_TOTAL_DIAGNOSTICS.saturating_sub(total);
        if file.diagnostics.len() > remaining {
            file.diagnostics.truncate(remaining);
        }
        total += file.diagnostics.len();
    }
}

fn severity_rank(severity: DiagnosticSeverity) -> u8 {
    match severity {
        DiagnosticSeverity::Unspecified => 5,
        DiagnosticSeverity::Error => 1,
        DiagnosticSeverity::Warning => 2,
        DiagnosticSeverity::Information => 3,
        DiagnosticSeverity::Hint => 4,
    }
}

fn diagnostic_key(diagnostic: &Diagnostic) -> String {
    format!(
        "{}|{}|{}:{}-{}:{}",
        diagnostic.message,
        severity_rank(diagnostic.severity),
        diagnostic.range.start.line,
        diagnostic.range.start.character,
        diagnostic.range.end.line,
        diagnostic.range.end.character
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Position, Range};

    fn diag(message: &str, severity: DiagnosticSeverity, line: u32) -> Diagnostic {
        Diagnostic {
            range: Range {
                start: Position { line, character: 0 },
                end: Position { line, character: 1 },
            },
            severity,
            message: message.to_string(),
        }
    }

    #[test]
    fn registry_deduplicates_across_batch_and_turns() {
        let mut registry = LspDiagnosticRegistry::new();
        let file = DiagnosticFile {
            uri: "file:///a.rs".to_string(),
            diagnostics: vec![
                diag("same", DiagnosticSeverity::Warning, 1),
                diag("same", DiagnosticSeverity::Warning, 1),
            ],
        };
        registry.register("rust", vec![file.clone()], 1);
        let first = registry.check();
        assert_eq!(first[0].files[0].diagnostics.len(), 1);

        registry.register("rust", vec![file], 2);
        assert!(registry.check().is_empty());

        registry.clear_delivered_for_file("file:///a.rs");
        registry.register(
            "rust",
            vec![DiagnosticFile {
                uri: "file:///a.rs".to_string(),
                diagnostics: vec![diag("same", DiagnosticSeverity::Warning, 1)],
            }],
            3,
        );
        assert_eq!(registry.check()[0].files[0].diagnostics.len(), 1);
    }

    #[test]
    fn registry_sorts_and_limits_volume() {
        let mut registry = LspDiagnosticRegistry::new();
        let mut diagnostics = Vec::new();
        for i in 0..20 {
            diagnostics.push(diag(&format!("warn-{i}"), DiagnosticSeverity::Warning, i));
        }
        diagnostics.push(diag("error", DiagnosticSeverity::Error, 99));
        registry.register(
            "ts",
            vec![DiagnosticFile {
                uri: "file:///b.ts".to_string(),
                diagnostics,
            }],
            1,
        );
        let delivery = registry.check();
        assert_eq!(
            delivery[0].files[0].diagnostics.len(),
            MAX_DIAGNOSTICS_PER_FILE
        );
        assert_eq!(delivery[0].files[0].diagnostics[0].message, "error");
    }
}
