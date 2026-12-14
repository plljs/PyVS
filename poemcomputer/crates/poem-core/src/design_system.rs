//! Design system resource loader.
//!
//! Loads DESIGN.md files from a resource directory and formats them for
//! injection into the system prompt. Mirrors the TS daemon's design-system
//! loading: when a project has an active design system, its DESIGN.md is
//! stacked into the prompt as authoritative color, typography, and spacing
//! tokens.
//!
//! 文件名称：design_system.rs

use std::path::PathBuf;

/// A loaded design system with its DESIGN.md content ready for prompt injection.
#[derive(Debug, Clone)]
pub struct DesignSystem {
    /// Brand name (directory name).
    pub name: String,
    /// DESIGN.md content, trimmed and ready for injection.
    pub design_md: String,
    /// Path to the design system directory.
    pub source_dir: PathBuf,
}

impl DesignSystem {
    /// Render this design system as a prompt section.
    ///
    /// The output is a markdown block that the model treats as authoritative
    /// design tokens for the current project.
    pub fn render_prompt_section(&self) -> String {
        format!(
            "## Active Design System: {name}\n\n            The following DESIGN.md defines the authoritative design tokens for this project.             Treat its color palette, typography, spacing, and component rules as constraints,             not suggestions. When the user\u{2019}s request conflicts with these tokens, ask before             deviating.\n\n---\n\n{content}",
            name = self.name,
            content = self.design_md
        )
    }
}

/// Design system resource loader.
///
/// Scans a directory of brand-named subdirectories, each containing a DESIGN.md.
pub struct DesignSystemLoader {
    /// Root directory containing design system subdirectories.
    root: PathBuf,
}

impl DesignSystemLoader {
    /// Create a loader rooted at the given directory.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Create a loader from an environment variable or fallback path.
    pub fn from_env_or_default() -> Option<Self> {
        let root = std::env::var("OD_DESIGN_SYSTEMS_DIR")
            .ok()
            .map(PathBuf::from)
            .or_else(|| {
                // Check common resource locations
                let candidates = [
                    PathBuf::from("resources/design-systems"),
                    PathBuf::from("design-systems"),
                ];
                candidates.into_iter().find(|p| p.exists())
            })?;
        if root.exists() {
            Some(Self::new(root))
        } else {
            None
        }
    }

    /// List all available design system names.
    pub fn list_available(&self) -> Vec<String> {
        let mut names = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&self.root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() && path.join("DESIGN.md").exists() {
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        names.push(name.to_string());
                    }
                }
            }
        }
        names.sort();
        names
    }

    /// Load a specific design system by name.
    pub fn load(&self, name: &str) -> Option<DesignSystem> {
        let dir = self.root.join(name);
        let design_md_path = dir.join("DESIGN.md");
        if !design_md_path.exists() {
            return None;
        }
        let design_md = std::fs::read_to_string(&design_md_path).ok()?;
        let trimmed = design_md.trim();
        if trimmed.is_empty() {
            return None;
        }
        Some(DesignSystem {
            name: name.to_string(),
            design_md: trimmed.to_string(),
            source_dir: dir,
        })
    }

    /// Load all available design systems.
    pub fn load_all(&self) -> Vec<DesignSystem> {
        self.list_available()
            .iter()
            .filter_map(|name| self.load(name))
            .collect()
    }

    /// Render a summary of all available design systems for the prompt.
    ///
    /// This is injected when no specific design system is active, so the model
    /// knows what design systems are available to switch to.
    pub fn render_available_summary(&self) -> Option<String> {
        let names = self.list_available();
        if names.is_empty() {
            return None;
        }
        let list = names
            .iter()
            .map(|n| format!("- {}", n))
            .collect::<Vec<_>>()
            .join("\n");
        Some(format!(
            "## Available Design Systems\n\n            The following design systems are available. When the user references a brand or             asks to switch design systems, load the corresponding DESIGN.md and treat it as             authoritative:\n\n{list}",
            list = list
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn make_temp_design_system(name: &str, content: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let brand_dir = dir.path().join(name);
        std::fs::create_dir_all(&brand_dir).unwrap();
        let mut file = std::fs::File::create(brand_dir.join("DESIGN.md")).unwrap();
        write!(file, "{}", content).unwrap();
        dir
    }

    #[test]
    fn loads_design_md_by_name() {
        let tmp = make_temp_design_system("testbrand", "# Test Brand\n\nColor: #ff0000");
        let loader = DesignSystemLoader::new(tmp.path());
        let ds = loader.load("testbrand").unwrap();
        assert_eq!(ds.name, "testbrand");
        assert!(ds.design_md.contains("# Test Brand"));
        assert!(ds.design_md.contains("#ff0000"));
    }

    #[test]
    fn returns_none_for_missing_brand() {
        let tmp = make_temp_design_system("testbrand", "# Test");
        let loader = DesignSystemLoader::new(tmp.path());
        assert!(loader.load("nonexistent").is_none());
    }

    #[test]
    fn returns_none_for_empty_design_md() {
        let tmp = tempfile::tempdir().unwrap();
        let brand_dir = tmp.path().join("empty");
        std::fs::create_dir_all(&brand_dir).unwrap();
        std::fs::write(brand_dir.join("DESIGN.md"), "   ").unwrap();
        let loader = DesignSystemLoader::new(tmp.path());
        assert!(loader.load("empty").is_none());
    }

    #[test]
    fn lists_available_brands() {
        let tmp = tempfile::tempdir().unwrap();
        for name in &["alpha", "beta", "gamma"] {
            let dir = tmp.path().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("DESIGN.md"), format!("# {}", name)).unwrap();
        }
        // Directory without DESIGN.md should be skipped
        std::fs::create_dir_all(tmp.path().join("no-md")).unwrap();
        let loader = DesignSystemLoader::new(tmp.path());
        let names = loader.list_available();
        assert_eq!(names, vec!["alpha", "beta", "gamma"]);
    }

    #[test]
    fn render_prompt_section_includes_name_and_content() {
        let ds = DesignSystem {
            name: "acme".to_string(),
            design_md: "# Acme\n\nPrimary: #0066ff".to_string(),
            source_dir: PathBuf::from("/tmp/acme"),
        };
        let section = ds.render_prompt_section();
        assert!(section.contains("acme"));
        assert!(section.contains("#0066ff"));
        assert!(section.contains("authoritative"));
    }

    #[test]
    fn render_available_summary_lists_all() {
        let tmp = tempfile::tempdir().unwrap();
        for name in &["alpha", "beta"] {
            let dir = tmp.path().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("DESIGN.md"), format!("# {}", name)).unwrap();
        }
        let loader = DesignSystemLoader::new(tmp.path());
        let summary = loader.render_available_summary().unwrap();
        assert!(summary.contains("alpha"));
        assert!(summary.contains("beta"));
        assert!(summary.contains("Available Design Systems"));
    }

    #[test]
    fn render_available_summary_returns_none_when_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let loader = DesignSystemLoader::new(tmp.path());
        assert!(loader.render_available_summary().is_none());
    }
}
