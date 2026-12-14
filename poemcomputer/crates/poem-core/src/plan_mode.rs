//! PoemAI Plan Mode实现模块。
//!
//! Plan mode允许agent在执行任何更改之前探索代码库并设计实现方案。
//! 用户可以先审批计划，然后再执行。
//!
//! 文件名称：plan_mode.rs
//! 作者：JensenLi
//! 时间：2026/6

use poem_protocol::PermissionRequest;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{RwLock, mpsc, oneshot};

/// Plan mode状态枚举。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum PlanModeState {
    /// 未进入plan mode。
    Inactive,
    /// 在plan mode中，正在探索。
    Exploring,
    /// 在plan mode中，正在编写计划。
    Planning,
    /// 计划已编写，等待审批。
    AwaitingApproval,
    /// 计划已审批，准备实施。
    Approved,
    /// 计划被拒绝。
    Rejected,
}

impl Default for PlanModeState {
    /// 获取默认值（Inactive）。
    fn default() -> Self {
        PlanModeState::Inactive
    }
}

/// Plan文件内容结构体。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Plan {
    /// 计划标题。
    pub title: String,
    /// 计划描述。
    pub description: String,
    /// 实施步骤列表。
    pub steps: Vec<PlanStep>,
    /// 需要读取的文件（在探索阶段收集）。
    pub files_to_read: Vec<PathBuf>,
    /// 需要修改的文件列表。
    pub files_to_modify: Vec<PathBuf>,
    /// 需要创建的文件列表。
    pub files_to_create: Vec<PathBuf>,
    /// 估计复杂度（1-5）。
    pub complexity: u8,
    /// 风险评估列表。
    pub risks: Vec<RiskAssessment>,
    /// 考虑的替代方案列表。
    pub alternatives: Vec<String>,
}

impl Default for Plan {
    /// 获取默认值。
    fn default() -> Self {
        Self {
            title: String::new(),
            description: String::new(),
            steps: Vec::new(),
            files_to_read: Vec::new(),
            files_to_modify: Vec::new(),
            files_to_create: Vec::new(),
            complexity: 3, // 默认中等复杂度
            risks: Vec::new(),
            alternatives: Vec::new(),
        }
    }
}

/// Plan步骤结构体。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanStep {
    /// 步骤编号。
    pub number: usize,
    /// 步骤标题。
    pub title: String,
    /// Step description.
    pub description: String,
    /// Files affected.
    pub files: Vec<PathBuf>,
    /// Estimated time (minutes).
    pub estimated_minutes: u32,
    /// Dependencies (step numbers).
    pub depends_on: Vec<usize>,
}

/// Risk assessment.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RiskAssessment {
    /// Risk description.
    pub description: String,
    /// 风险等级（低、中、高）。
    pub level: RiskLevel,
    /// Mitigation strategy.
    pub mitigation: String,
}

/// Risk level.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", deny_unknown_fields)]
pub enum RiskLevel {
    Low,
    Medium,
    High,
}

/// Plan mode context.
pub struct PlanModeContext {
    /// Current state.
    state: RwLock<PlanModeState>,
    /// Current plan.
    plan: RwLock<Option<Plan>>,
    /// Plan file path.
    plan_file: PathBuf,
    /// Files read during exploration.
    explored_files: RwLock<Vec<PathBuf>>,
    /// Whether plan needs approval.
    needs_approval: bool,
    /// Approval callback.
    approval_tx: Option<mpsc::Sender<PlanApproval>>,
}

/// Plan approval request.
pub struct PlanApproval {
    /// Plan to approve.
    pub plan: Plan,
    /// Response channel.
    pub response_tx: oneshot::Sender<bool>,
}

impl PlanModeContext {
    /// Create a new plan mode context.
    pub fn new(project_dir: PathBuf) -> Self {
        Self {
            state: RwLock::new(PlanModeState::Inactive),
            plan: RwLock::new(None),
            plan_file: project_dir.join(".poem").join("plan.md"),
            explored_files: RwLock::new(Vec::new()),
            needs_approval: true,
            approval_tx: None,
        }
    }

    /// Set approval callback.
    pub fn with_approval_channel(mut self, tx: mpsc::Sender<PlanApproval>) -> Self {
        self.approval_tx = Some(tx);
        self
    }

    /// Configure whether a written plan must wait for an external approval response.
    pub fn with_approval_required(mut self, needs_approval: bool) -> Self {
        self.needs_approval = needs_approval;
        self
    }

    /// Get current state.
    pub async fn state(&self) -> PlanModeState {
        *self.state.read().await
    }

    /// Check if in plan mode.
    pub async fn is_active(&self) -> bool {
        *self.state.read().await != PlanModeState::Inactive
    }

    /// Enter plan mode.
    pub async fn enter(&self) -> bool {
        let mut state = self.state.write().await;
        if *state != PlanModeState::Inactive {
            return false;
        }
        *state = PlanModeState::Exploring;
        tracing::info!("Entered plan mode");
        true
    }

    /// Exit plan mode.
    pub async fn exit(&self) {
        let mut state = self.state.write().await;
        *state = PlanModeState::Inactive;
        *self.plan.write().await = None;
        *self.explored_files.write().await = Vec::new();
        tracing::info!("Exited plan mode");
    }

    /// Record file read during exploration.
    pub async fn record_read(&self, file: PathBuf) {
        self.explored_files.write().await.push(file);
    }

    /// Get explored files.
    pub async fn explored_files(&self) -> Vec<PathBuf> {
        self.explored_files.read().await.clone()
    }

    /// Write plan to file.
    pub async fn write_plan(&self, plan: Plan) -> std::io::Result<()> {
        let current_state = *self.state.read().await;
        if !matches!(
            current_state,
            PlanModeState::Exploring | PlanModeState::Planning
        ) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "cannot write a plan before entering plan mode",
            ));
        }
        validate_plan(&plan)?;
        let content = plan_to_markdown(&plan);
        if let Some(parent) = self.plan_file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&self.plan_file, content)?;

        *self.plan.write().await = Some(plan);
        *self.state.write().await = if self.needs_approval {
            PlanModeState::AwaitingApproval
        } else {
            PlanModeState::Approved
        };

        Ok(())
    }

    /// Request plan approval.
    pub async fn request_approval(&self) -> Option<bool> {
        let plan = self.plan.read().await.clone()?;
        if !self.needs_approval {
            *self.state.write().await = PlanModeState::Approved;
            return Some(true);
        }
        if self.state().await != PlanModeState::AwaitingApproval {
            return None;
        }
        let tx = self.approval_tx.as_ref()?;

        let (response_tx, response_rx) = oneshot::channel();

        tx.send(PlanApproval { plan, response_tx }).await.ok()?;

        let approved = response_rx.await.ok()?;

        let mut state = self.state.write().await;
        *state = if approved {
            PlanModeState::Approved
        } else {
            PlanModeState::Rejected
        };

        Some(approved)
    }

    /// Get current plan.
    pub async fn current_plan(&self) -> Option<Plan> {
        self.plan.read().await.clone()
    }

    /// 检查是否应阻止权限请求。
    /// 在计划模式下会阻止写入操作。
    pub async fn check_permission(&self, request: &PermissionRequest) -> PermissionDecision {
        let state = self.state.read().await;

        if *state == PlanModeState::Inactive {
            return PermissionDecision::Allow;
        }

        let tool_name = &request.tool_name;

        // 在计划模式下阻止写操作
        match tool_name.as_str() {
            "Write" | "Edit" | "Bash" => {
                // Bash 可能是只读操作，检查上下文
                if tool_name == "Bash" {
                    if let Some(ref input_json) = request.tool_input_json {
                        if let Ok(json) = serde_json::from_str::<serde_json::Value>(input_json) {
                            if let Some(cmd) = json.get("command").and_then(|c| c.as_str()) {
                                if is_read_only_command(cmd) {
                                    return PermissionDecision::Allow;
                                }
                            }
                        }
                    }
                }
                PermissionDecision::Deny {
                    reason: Some(
                        "Write operations are blocked in plan mode. Use ExitPlanMode to implement."
                            .to_string(),
                    ),
                }
            }
            _ => PermissionDecision::Allow,
        }
    }
}

/// Permission decision.
#[derive(Debug, Clone)]
pub enum PermissionDecision {
    Allow,
    Deny { reason: Option<String> },
}

/// Check if a bash command is read-only.
fn is_read_only_command(cmd: &str) -> bool {
    let cmd_lower = cmd.to_lowercase();
    let cmd_trimmed = cmd_lower.trim();

    // Common read-only commands
    matches!(
        cmd_trimmed,
        "ls" | "pwd" | "whoami" | "env" | "git status" | "git branch" | "git log"
    ) || cmd_trimmed.starts_with("ls ")
        || cmd_trimmed.starts_with("cat ")
        || cmd_trimmed.starts_with("head ")
        || cmd_trimmed.starts_with("tail ")
        || cmd_trimmed.starts_with("grep ")
        || cmd_trimmed.starts_with("git show")
        || cmd_trimmed.starts_with("git diff")
        || cmd_trimmed.starts_with("git status")
        || cmd_trimmed.starts_with("git branch")
        || cmd_trimmed.starts_with("git log")
        || cmd_trimmed.starts_with("git rev-parse")
        || cmd_trimmed.starts_with("fd ")
        || cmd_trimmed.starts_with("rg ")
        || cmd_trimmed.starts_with("find ")
}

fn validate_plan(plan: &Plan) -> std::io::Result<()> {
    use std::collections::{HashMap, HashSet, VecDeque};

    let invalid = |message: String| std::io::Error::new(std::io::ErrorKind::InvalidInput, message);
    if plan.title.trim().is_empty() {
        return Err(invalid("plan title must not be empty".to_string()));
    }
    if !(1..=5).contains(&plan.complexity) {
        return Err(invalid(
            "plan complexity must be between 1 and 5".to_string(),
        ));
    }

    let mut step_numbers = HashSet::new();
    for step in &plan.steps {
        if step.number == 0 || !step_numbers.insert(step.number) {
            return Err(invalid(format!(
                "plan step numbers must be unique positive integers: {}",
                step.number
            )));
        }
    }

    let mut indegree = step_numbers
        .iter()
        .map(|number| (*number, 0_usize))
        .collect::<HashMap<_, _>>();
    let mut dependents: HashMap<usize, Vec<usize>> = HashMap::new();
    for step in &plan.steps {
        let mut unique_dependencies = HashSet::new();
        for dependency in &step.depends_on {
            if !step_numbers.contains(dependency) {
                return Err(invalid(format!(
                    "plan step {} depends on missing step {}",
                    step.number, dependency
                )));
            }
            if *dependency == step.number {
                return Err(invalid(format!(
                    "plan step {} cannot depend on itself",
                    step.number
                )));
            }
            if unique_dependencies.insert(*dependency) {
                let Some(degree) = indegree.get_mut(&step.number) else {
                    return Err(invalid("plan step index became inconsistent".to_string()));
                };
                *degree += 1;
                dependents.entry(*dependency).or_default().push(step.number);
            }
        }
    }

    let mut ready = indegree
        .iter()
        .filter_map(|(number, degree)| (*degree == 0).then_some(*number))
        .collect::<VecDeque<_>>();
    let mut visited = 0_usize;
    while let Some(number) = ready.pop_front() {
        visited += 1;
        for dependent in dependents.get(&number).into_iter().flatten() {
            let Some(degree) = indegree.get_mut(dependent) else {
                return Err(invalid(
                    "plan dependency index became inconsistent".to_string(),
                ));
            };
            *degree -= 1;
            if *degree == 0 {
                ready.push_back(*dependent);
            }
        }
    }
    if visited != step_numbers.len() {
        return Err(invalid(
            "plan step dependencies contain a cycle".to_string(),
        ));
    }
    Ok(())
}

/// Convert plan to markdown.
fn plan_to_markdown(plan: &Plan) -> String {
    let mut md = String::new();

    md.push_str(&format!("# {}\n\n", plan.title));
    md.push_str(&plan.description);
    md.push_str("\n\n");

    md.push_str("## Implementation Steps\n\n");
    for step in &plan.steps {
        md.push_str(&format!("### Step {}: {}\n\n", step.number, step.title));
        md.push_str(&step.description);
        md.push_str("\n\n");

        if !step.files.is_empty() {
            md.push_str("**Files:**\n");
            for file in &step.files {
                md.push_str(&format!("- `{}`\n", file.display()));
            }
            md.push_str("\n");
        }

        if !step.depends_on.is_empty() {
            md.push_str(&format!(
                "**Depends on:** Steps {}\n\n",
                step.depends_on
                    .iter()
                    .map(|n| n.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }

        md.push_str(&format!(
            "**Estimated time:** {} minutes\n\n",
            step.estimated_minutes
        ));
    }

    if !plan.risks.is_empty() {
        md.push_str("## Risks\n\n");
        for risk in &plan.risks {
            md.push_str(&format!("- **{:?}:** {}\n", risk.level, risk.description));
            md.push_str(&format!("  *Mitigation:* {}\n\n", risk.mitigation));
        }
    }

    if !plan.alternatives.is_empty() {
        md.push_str("## Alternatives Considered\n\n");
        for alt in &plan.alternatives {
            md.push_str(&format!("- {}\n", alt));
        }
        md.push_str("\n");
    }

    md.push_str(&format!("**Complexity:** {}/5\n", plan.complexity));

    md
}

/// Enter plan mode tool.
pub async fn enter_plan_mode(context: Arc<PlanModeContext>) -> Result<(), String> {
    context
        .enter()
        .await
        .then_some(())
        .ok_or_else(|| "Already in plan mode".to_string())
}

/// Exit plan mode tool.
pub async fn exit_plan_mode(context: Arc<PlanModeContext>, approved: bool) -> Result<(), String> {
    let state = context.state().await;

    match state {
        PlanModeState::Inactive => Err("Not in plan mode".to_string()),
        PlanModeState::AwaitingApproval if !approved => {
            context.exit().await;
            Ok(())
        }
        PlanModeState::AwaitingApproval => {
            // 已批准，继续实施
            context.exit().await;
            Ok(())
        }
        _ => {
            context.exit().await;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_plan() -> Plan {
        Plan {
            title: "Implement feature".to_string(),
            description: "Validated plan".to_string(),
            steps: vec![
                PlanStep {
                    number: 1,
                    title: "Inspect".to_string(),
                    description: "Inspect code".to_string(),
                    files: Vec::new(),
                    estimated_minutes: 5,
                    depends_on: Vec::new(),
                },
                PlanStep {
                    number: 2,
                    title: "Implement".to_string(),
                    description: "Implement code".to_string(),
                    files: Vec::new(),
                    estimated_minutes: 10,
                    depends_on: vec![1],
                },
            ],
            complexity: 2,
            ..Plan::default()
        }
    }

    #[test]
    fn test_is_read_only_command() {
        assert!(is_read_only_command("ls"));
        assert!(is_read_only_command("ls -la"));
        assert!(is_read_only_command("git status"));
        assert!(is_read_only_command("cat file.txt"));

        assert!(!is_read_only_command("rm file.txt"));
        assert!(!is_read_only_command("git commit"));
        assert!(!is_read_only_command("npm install"));
    }

    #[tokio::test]
    async fn test_plan_mode_context() {
        let context = Arc::new(PlanModeContext::new(PathBuf::from("/tmp")));

        assert!(!context.is_active().await);

        assert!(context.enter().await);
        assert!(context.is_active().await);

        context.exit().await;
        assert!(!context.is_active().await);
    }

    #[test]
    fn plan_validation_rejects_missing_and_cyclic_dependencies() {
        let mut missing = test_plan();
        missing.steps[1].depends_on = vec![99];
        assert!(validate_plan(&missing).is_err());

        let mut cyclic = test_plan();
        cyclic.steps[0].depends_on = vec![2];
        assert!(validate_plan(&cyclic).is_err());
    }

    #[tokio::test]
    async fn plan_write_requires_active_mode_and_can_skip_external_approval() {
        let root = std::env::temp_dir().join(format!(
            "poem-plan-mode-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let context = PlanModeContext::new(root.clone()).with_approval_required(false);
        assert!(context.write_plan(test_plan()).await.is_err());
        assert!(context.enter().await);
        context.write_plan(test_plan()).await.unwrap();
        assert_eq!(context.state().await, PlanModeState::Approved);
        assert_eq!(context.request_approval().await, Some(true));
        assert!(context.plan_file.is_file());
        std::fs::remove_dir_all(root).unwrap();
    }
}
