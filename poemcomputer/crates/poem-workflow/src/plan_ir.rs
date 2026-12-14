use crate::{
    DagScheduler, TaskDef, TaskExecutionControl, TaskExecutionOutcome, TaskExecutor, TaskId,
    TaskResult, WorkflowDef, WorkflowEngine, WorkflowError, WorkflowResult, WorkflowState,
};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlanNodeKind {
    Tool {
        name: String,
        arguments: serde_json::Value,
    },
    Agent {
        agent_id: String,
        prompt: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanNode {
    pub id: TaskId,
    pub name: String,
    pub kind: PlanNodeKind,
    #[serde(default)]
    pub dependencies: Vec<TaskId>,
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub resources: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanIr {
    pub name: String,
    pub nodes: Vec<PlanNode>,
    #[serde(default)]
    pub input: serde_json::Value,
    #[serde(default = "default_parallelism")]
    pub max_parallel: usize,
}

fn default_parallelism() -> usize {
    16
}

impl PlanIr {
    pub fn to_workflow(&self) -> WorkflowResult<WorkflowDef> {
        const MAX_PLAN_NODES: usize = 1_024;
        const MAX_PLAN_PARALLELISM: usize = 64;
        if self.name.trim().is_empty() {
            return Err(WorkflowError::InvalidWorkflow(
                "plan name must not be empty".to_string(),
            ));
        }
        if self.max_parallel == 0 {
            return Err(WorkflowError::InvalidWorkflow(
                "max_parallel must be greater than zero".to_string(),
            ));
        }
        if self.max_parallel > MAX_PLAN_PARALLELISM {
            return Err(WorkflowError::InvalidWorkflow(format!(
                "max_parallel must not exceed {MAX_PLAN_PARALLELISM}"
            )));
        }
        if self.nodes.is_empty() {
            return Err(WorkflowError::InvalidWorkflow(
                "plan must contain at least one node".to_string(),
            ));
        }
        if self.nodes.len() > MAX_PLAN_NODES {
            return Err(WorkflowError::InvalidWorkflow(format!(
                "plan node count must not exceed {MAX_PLAN_NODES}"
            )));
        }
        let mut ids = std::collections::HashSet::with_capacity(self.nodes.len());
        for node in &self.nodes {
            if node.id.as_str().trim().is_empty() {
                return Err(WorkflowError::InvalidWorkflow(
                    "plan node id must not be empty".to_string(),
                ));
            }
            if !ids.insert(node.id.clone()) {
                return Err(WorkflowError::InvalidWorkflow(format!(
                    "duplicate plan node id: {}",
                    node.id.as_str()
                )));
            }
            if node.name.trim().is_empty() {
                return Err(WorkflowError::InvalidWorkflow(format!(
                    "plan node {} has an empty name",
                    node.id.as_str()
                )));
            }
            if node
                .resources
                .iter()
                .any(|resource| resource.trim().is_empty())
            {
                return Err(WorkflowError::InvalidWorkflow(format!(
                    "plan node {} has an empty resource claim",
                    node.id.as_str()
                )));
            }
            match &node.kind {
                PlanNodeKind::Tool { name, .. } if name.trim().is_empty() => {
                    return Err(WorkflowError::InvalidWorkflow(format!(
                        "tool node {} has an empty tool name",
                        node.id.as_str()
                    )));
                }
                PlanNodeKind::Agent { agent_id, prompt }
                    if agent_id.trim().is_empty() || prompt.trim().is_empty() =>
                {
                    return Err(WorkflowError::InvalidWorkflow(format!(
                        "agent node {} requires non-empty agent_id and prompt",
                        node.id.as_str()
                    )));
                }
                _ => {}
            }
        }
        let mut workflow = WorkflowDef::new(&self.name)
            .with_input(self.input.clone())
            .with_max_parallel(self.max_parallel);
        for node in &self.nodes {
            let (task_type, input) = match &node.kind {
                PlanNodeKind::Tool { name, arguments } => (
                    "tool",
                    serde_json::json!({"name": name, "arguments": arguments}),
                ),
                PlanNodeKind::Agent { agent_id, prompt } => (
                    "agent",
                    serde_json::json!({"agent_id": agent_id, "prompt": prompt}),
                ),
            };
            let mut task = TaskDef::new(node.id.as_str(), &node.name, task_type)
                .with_input(input)
                .with_priority(node.priority)
                .with_resources(node.resources.clone());
            task.dependencies = node.dependencies.clone();
            workflow = workflow.with_task(task);
        }
        DagScheduler::from_workflow(&workflow)?;
        Ok(workflow)
    }
}

#[async_trait]
pub trait TypedPlanExecutor: Send + Sync {
    async fn execute_tool(
        &self,
        name: &str,
        arguments: serde_json::Value,
    ) -> WorkflowResult<serde_json::Value>;

    async fn execute_agent(
        &self,
        agent_id: &str,
        prompt: &str,
    ) -> WorkflowResult<serde_json::Value>;

    async fn execute_tool_with_control(
        &self,
        task: &TaskDef,
        name: &str,
        arguments: serde_json::Value,
        _control: TaskExecutionControl,
    ) -> WorkflowResult<TaskExecutionOutcome> {
        self.execute_tool(name, arguments).await.map(|output| {
            TaskExecutionOutcome::Completed(TaskResult::success(task.id.clone(), output, 0.0))
        })
    }

    async fn execute_agent_with_control(
        &self,
        task: &TaskDef,
        agent_id: &str,
        prompt: &str,
        _control: TaskExecutionControl,
    ) -> WorkflowResult<TaskExecutionOutcome> {
        self.execute_agent(agent_id, prompt).await.map(|output| {
            TaskExecutionOutcome::Completed(TaskResult::success(task.id.clone(), output, 0.0))
        })
    }

    fn supports_cooperative_preemption(&self, _task: &TaskDef) -> bool {
        false
    }

    fn cancel(&self) {}
}

struct DispatchExecutor {
    executor: Arc<dyn TypedPlanExecutor>,
}

#[async_trait]
impl TaskExecutor for DispatchExecutor {
    async fn execute(
        &self,
        task: &TaskDef,
        _workflow_input: serde_json::Value,
    ) -> WorkflowResult<TaskResult> {
        let output = match task.task_type.as_str() {
            "tool" => {
                let name = task
                    .input
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| {
                        WorkflowError::InvalidWorkflow("tool node missing name".to_string())
                    })?;
                let arguments = task.input.get("arguments").cloned().unwrap_or_default();
                self.executor.execute_tool(name, arguments).await?
            }
            "agent" => {
                let agent_id = task
                    .input
                    .get("agent_id")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| {
                        WorkflowError::InvalidWorkflow("agent node missing agent_id".to_string())
                    })?;
                let prompt = task
                    .input
                    .get("prompt")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| {
                        WorkflowError::InvalidWorkflow("agent node missing prompt".to_string())
                    })?;
                self.executor.execute_agent(agent_id, prompt).await?
            }
            other => {
                return Err(WorkflowError::InvalidWorkflow(format!(
                    "unsupported typed plan node: {other}"
                )));
            }
        };
        Ok(TaskResult::success(task.id.clone(), output, 0.0))
    }

    async fn execute_with_control(
        &self,
        task: &TaskDef,
        _input: serde_json::Value,
        control: TaskExecutionControl,
    ) -> WorkflowResult<TaskExecutionOutcome> {
        match task.task_type.as_str() {
            "tool" => {
                let name = task
                    .input
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| {
                        WorkflowError::InvalidWorkflow("tool node missing name".to_string())
                    })?;
                let arguments = task.input.get("arguments").cloned().unwrap_or_default();
                self.executor
                    .execute_tool_with_control(task, name, arguments, control)
                    .await
            }
            "agent" => {
                let agent_id = task
                    .input
                    .get("agent_id")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| {
                        WorkflowError::InvalidWorkflow("agent node missing agent_id".to_string())
                    })?;
                let prompt = task
                    .input
                    .get("prompt")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| {
                        WorkflowError::InvalidWorkflow("agent node missing prompt".to_string())
                    })?;
                self.executor
                    .execute_agent_with_control(task, agent_id, prompt, control)
                    .await
            }
            other => Err(WorkflowError::InvalidWorkflow(format!(
                "unsupported typed plan node: {other}"
            ))),
        }
    }

    fn supports_cooperative_preemption(&self, task: &TaskDef) -> bool {
        self.executor.supports_cooperative_preemption(task)
    }

    fn cancel(&self) {
        self.executor.cancel();
    }
}

pub struct TypedPlanEngine {
    executor: Arc<dyn TypedPlanExecutor>,
}

impl TypedPlanEngine {
    pub fn new(executor: Arc<dyn TypedPlanExecutor>) -> Self {
        Self { executor }
    }

    pub async fn execute(&self, plan: &PlanIr) -> WorkflowResult<WorkflowState> {
        self.execute_with_cancellation(plan, crate::WorkflowCancellationToken::new())
            .await
    }

    pub async fn execute_with_cancellation(
        &self,
        plan: &PlanIr,
        cancellation: crate::WorkflowCancellationToken,
    ) -> WorkflowResult<WorkflowState> {
        self.execute_with_controls(plan, cancellation, None).await
    }

    pub async fn execute_with_controls(
        &self,
        plan: &PlanIr,
        cancellation: crate::WorkflowCancellationToken,
        checkpoint_sink: Option<Arc<dyn crate::WorkflowCheckpointSink>>,
    ) -> WorkflowResult<WorkflowState> {
        let workflow = plan.to_workflow()?;
        let mut engine = WorkflowEngine::new(DispatchExecutor {
            executor: self.executor.clone(),
        })
        .with_max_parallel(plan.max_parallel)
        .with_cancellation(cancellation);
        if let Some(checkpoint_sink) = checkpoint_sink {
            engine = engine.with_checkpoint_sink(checkpoint_sink);
        }
        engine.execute(&workflow).await
    }

    pub async fn resume_from_checkpoint(
        &self,
        checkpoint: &crate::WorkflowCheckpoint,
        cancellation: crate::WorkflowCancellationToken,
        checkpoint_sink: Option<Arc<dyn crate::WorkflowCheckpointSink>>,
    ) -> WorkflowResult<WorkflowState> {
        let mut engine = WorkflowEngine::new(DispatchExecutor {
            executor: self.executor.clone(),
        })
        .with_max_parallel(checkpoint.workflow.max_parallel)
        .with_cancellation(cancellation);
        if let Some(checkpoint_sink) = checkpoint_sink {
            engine = engine.with_checkpoint_sink(checkpoint_sink);
        }
        engine.execute_from_checkpoint(checkpoint).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct RecordingExecutor(Mutex<Vec<String>>);

    #[async_trait]
    impl TypedPlanExecutor for RecordingExecutor {
        async fn execute_tool(
            &self,
            name: &str,
            _arguments: serde_json::Value,
        ) -> WorkflowResult<serde_json::Value> {
            self.0.lock().unwrap().push(format!("tool:{name}"));
            Ok(serde_json::json!({"tool": name}))
        }

        async fn execute_agent(
            &self,
            agent_id: &str,
            _prompt: &str,
        ) -> WorkflowResult<serde_json::Value> {
            self.0.lock().unwrap().push(format!("agent:{agent_id}"));
            Ok(serde_json::json!({"agent": agent_id}))
        }
    }

    #[tokio::test]
    async fn typed_plan_dispatches_tool_and_agent_nodes_through_dag() {
        let executor = Arc::new(RecordingExecutor(Mutex::new(Vec::new())));
        let plan = PlanIr {
            name: "typed".to_string(),
            nodes: vec![
                PlanNode {
                    id: TaskId::from_string("tool"),
                    name: "tool".to_string(),
                    kind: PlanNodeKind::Tool {
                        name: "read".to_string(),
                        arguments: serde_json::json!({"path": "a"}),
                    },
                    dependencies: Vec::new(),
                    priority: 10,
                    resources: vec!["workspace".to_string()],
                },
                PlanNode {
                    id: TaskId::from_string("agent"),
                    name: "agent".to_string(),
                    kind: PlanNodeKind::Agent {
                        agent_id: "reviewer".to_string(),
                        prompt: "review".to_string(),
                    },
                    dependencies: vec![TaskId::from_string("tool")],
                    priority: 20,
                    resources: Vec::new(),
                },
            ],
            input: serde_json::Value::Null,
            max_parallel: 2,
        };
        TypedPlanEngine::new(executor.clone())
            .execute(&plan)
            .await
            .unwrap();
        assert_eq!(
            executor.0.lock().unwrap().as_slice(),
            ["tool:read", "agent:reviewer"]
        );
    }

    #[test]
    fn typed_plan_rejects_cycles() {
        let plan = PlanIr {
            name: "cycle".to_string(),
            nodes: vec![
                PlanNode {
                    id: TaskId::from_string("a"),
                    name: "a".to_string(),
                    kind: PlanNodeKind::Tool {
                        name: "a".to_string(),
                        arguments: serde_json::Value::Null,
                    },
                    dependencies: vec![TaskId::from_string("b")],
                    priority: 0,
                    resources: Vec::new(),
                },
                PlanNode {
                    id: TaskId::from_string("b"),
                    name: "b".to_string(),
                    kind: PlanNodeKind::Agent {
                        agent_id: "b".to_string(),
                        prompt: "b".to_string(),
                    },
                    dependencies: vec![TaskId::from_string("a")],
                    priority: 0,
                    resources: Vec::new(),
                },
            ],
            input: serde_json::Value::Null,
            max_parallel: 1,
        };
        assert!(plan.to_workflow().is_err());
    }

    #[test]
    fn typed_plan_rejects_duplicate_ids_before_hashmap_projection() {
        let plan = PlanIr {
            name: "duplicates".to_string(),
            nodes: vec![
                PlanNode {
                    id: TaskId::from_string("same"),
                    name: "first".to_string(),
                    kind: PlanNodeKind::Tool {
                        name: "Echo".to_string(),
                        arguments: serde_json::Value::Null,
                    },
                    dependencies: Vec::new(),
                    priority: 0,
                    resources: Vec::new(),
                },
                PlanNode {
                    id: TaskId::from_string("same"),
                    name: "second".to_string(),
                    kind: PlanNodeKind::Tool {
                        name: "Echo".to_string(),
                        arguments: serde_json::Value::Null,
                    },
                    dependencies: Vec::new(),
                    priority: 0,
                    resources: Vec::new(),
                },
            ],
            input: serde_json::Value::Null,
            max_parallel: 1,
        };
        assert!(
            plan.to_workflow()
                .unwrap_err()
                .to_string()
                .contains("duplicate")
        );
    }
}
