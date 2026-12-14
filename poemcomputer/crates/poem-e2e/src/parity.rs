use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceSnapshot {
    pub system_prompt: Value,
    pub tool_schema: Value,
    pub capability_manifest: Value,
    pub capability_summary: Vec<String>,
    pub skills: Vec<String>,
    pub agents: Vec<String>,
    pub mcp: Value,
    pub permissions: Value,
    pub transcript: Value,
}

impl SurfaceSnapshot {
    pub fn normalized(mut self) -> Self {
        self.capability_summary.sort();
        self.skills.sort();
        self.skills.dedup();
        self.agents.sort();
        self.agents.dedup();
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParityCheck {
    pub name: &'static str,
    pub matched: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParityReport {
    pub checks: Vec<ParityCheck>,
}

impl ParityReport {
    pub fn passed(&self) -> bool {
        self.checks.iter().all(|check| check.matched)
    }

    pub fn failures(&self) -> Vec<&'static str> {
        self.checks
            .iter()
            .filter(|check| !check.matched)
            .map(|check| check.name)
            .collect()
    }

    pub fn assert_passed(&self) -> Result<(), String> {
        if self.passed() {
            Ok(())
        } else {
            Err(format!(
                "GUI/TUI scenario parity failed for: {}",
                self.failures().join(", ")
            ))
        }
    }
}

pub fn run_gui_tui_scenario(gui: SurfaceSnapshot, tui: SurfaceSnapshot) -> ParityReport {
    let gui = gui.normalized();
    let tui = tui.normalized();
    let checks = vec![
        ParityCheck {
            name: "system_prompt",
            matched: gui.system_prompt == tui.system_prompt,
        },
        ParityCheck {
            name: "tool_schema",
            matched: gui.tool_schema == tui.tool_schema,
        },
        ParityCheck {
            name: "capability_manifest",
            matched: gui.capability_manifest == tui.capability_manifest,
        },
        ParityCheck {
            name: "capability_summary",
            matched: gui.capability_summary == tui.capability_summary,
        },
        ParityCheck {
            name: "skills",
            matched: gui.skills == tui.skills,
        },
        ParityCheck {
            name: "agents",
            matched: gui.agents == tui.agents,
        },
        ParityCheck {
            name: "mcp",
            matched: gui.mcp == tui.mcp,
        },
        ParityCheck {
            name: "permissions",
            matched: gui.permissions == tui.permissions,
        },
        ParityCheck {
            name: "transcript",
            matched: gui.transcript == tui.transcript,
        },
    ];
    ParityReport { checks }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> SurfaceSnapshot {
        SurfaceSnapshot {
            system_prompt: json!({"digest": "prompt"}),
            tool_schema: json!({"digest": "tools"}),
            capability_manifest: json!({"schema": 1}),
            capability_summary: vec!["tools=1".to_string()],
            skills: vec!["review".to_string()],
            agents: vec!["assistant".to_string()],
            mcp: json!({"configured": ["local"]}),
            permissions: json!({"allow": ["Read"]}),
            transcript: json!({"messages": ["hello"]}),
        }
    }

    #[test]
    fn scenario_runner_compares_all_required_surfaces() {
        let report = run_gui_tui_scenario(fixture(), fixture());
        assert!(report.passed());
        assert_eq!(report.checks.len(), 9);
    }

    #[test]
    fn scenario_runner_reports_precise_mismatch() {
        let mut tui = fixture();
        tui.transcript = json!({"messages": ["different"]});
        let report = run_gui_tui_scenario(fixture(), tui);
        assert_eq!(report.failures(), vec!["transcript"]);
    }
}
