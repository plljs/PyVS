use crate::{Task, TaskError, TaskStatus};
use poem_i18n::{t, t_with_params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WorkNodeId(String);

impl WorkNodeId {
    pub fn new(value: impl Into<String>) -> Result<Self, TaskError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(TaskError::InvalidInput {
                reason: t("task.workGraph.emptyNodeId"),
            });
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn task(id: &str) -> Result<Self, TaskError> {
        Self::new(format!("task:{id}"))
    }

    pub fn todo(id: &str) -> Result<Self, TaskError> {
        Self::new(format!("todo:{id}"))
    }

    pub fn agent(id: &str) -> Result<Self, TaskError> {
        Self::new(format!("agent:{id}"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkNodeKind {
    Todo,
    Task,
    Agent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkStatus {
    Pending,
    Running,
    Completed,
    Failed,
    Cancelled,
    Paused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkNode {
    pub id: WorkNodeId,
    pub kind: WorkNodeKind,
    pub title: String,
    pub status: WorkStatus,
    pub owner: Option<WorkNodeId>,
    #[serde(default)]
    pub metadata: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkEdgeKind {
    DependsOn,
    Owns,
    Mirrors,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkEdge {
    pub from: WorkNodeId,
    pub to: WorkNodeId,
    pub kind: WorkEdgeKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkTodoProjection {
    pub id: String,
    pub content: String,
    pub status: String,
    pub owner_agent_id: Option<String>,
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkAgentProjection {
    pub id: String,
    pub role: String,
    pub status: String,
    pub current_task_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkGraph {
    nodes: BTreeMap<WorkNodeId, WorkNode>,
    edges: Vec<WorkEdge>,
}

impl WorkGraph {
    pub fn build(
        tasks: &[Task],
        todos: &[WorkTodoProjection],
        agents: &[WorkAgentProjection],
    ) -> Result<Self, TaskError> {
        let mut graph = Self::default();
        for agent in agents {
            let id = WorkNodeId::agent(&agent.id)?;
            graph.insert_node(WorkNode {
                id,
                kind: WorkNodeKind::Agent,
                title: agent.role.clone(),
                status: work_status_from_agent(&agent.status)?,
                owner: None,
                metadata: BTreeMap::new(),
            })?;
        }
        for task in tasks {
            let id = WorkNodeId::task(task.id.as_str())?;
            let owner = task.owner.as_deref().map(WorkNodeId::agent).transpose()?;
            graph.insert_node(WorkNode {
                id: id.clone(),
                kind: WorkNodeKind::Task,
                title: task.title.clone(),
                status: work_status_from_task(task.status),
                owner: owner.clone(),
                metadata: task
                    .metadata
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
            })?;
            if let Some(owner) = owner {
                graph.edges.push(WorkEdge {
                    from: owner,
                    to: id.clone(),
                    kind: WorkEdgeKind::Owns,
                });
            }
            for dependency in &task.depends_on {
                graph.edges.push(WorkEdge {
                    from: id.clone(),
                    to: WorkNodeId::task(dependency.as_str())?,
                    kind: WorkEdgeKind::DependsOn,
                });
            }
        }
        for todo in todos {
            let id = WorkNodeId::todo(&todo.id)?;
            let owner = todo
                .owner_agent_id
                .as_deref()
                .map(WorkNodeId::agent)
                .transpose()?;
            graph.insert_node(WorkNode {
                id: id.clone(),
                kind: WorkNodeKind::Todo,
                title: todo.content.clone(),
                status: work_status_from_todo(&todo.status)?,
                owner: owner.clone(),
                metadata: BTreeMap::new(),
            })?;
            if let Some(owner) = owner {
                graph.edges.push(WorkEdge {
                    from: owner,
                    to: id.clone(),
                    kind: WorkEdgeKind::Owns,
                });
            }
            if let Some(task_id) = todo.task_id.as_deref() {
                graph.edges.push(WorkEdge {
                    from: id,
                    to: WorkNodeId::task(task_id)?,
                    kind: WorkEdgeKind::Mirrors,
                });
            }
        }
        for agent in agents {
            if let Some(task_id) = agent.current_task_id.as_deref() {
                graph.edges.push(WorkEdge {
                    from: WorkNodeId::agent(&agent.id)?,
                    to: WorkNodeId::task(task_id)?,
                    kind: WorkEdgeKind::Owns,
                });
            }
        }
        graph.normalize_and_validate()?;
        Ok(graph)
    }

    pub fn nodes(&self) -> impl Iterator<Item = &WorkNode> {
        self.nodes.values()
    }

    pub fn edges(&self) -> &[WorkEdge] {
        &self.edges
    }

    pub fn get(&self, id: &WorkNodeId) -> Option<&WorkNode> {
        self.nodes.get(id)
    }

    pub fn executable(&self) -> Vec<&WorkNode> {
        self.nodes
            .values()
            .filter(|node| node.status == WorkStatus::Pending)
            .filter(|node| {
                self.edges
                    .iter()
                    .filter(|edge| edge.kind == WorkEdgeKind::DependsOn && edge.from == node.id)
                    .all(|edge| {
                        self.nodes
                            .get(&edge.to)
                            .is_some_and(|dependency| dependency.status == WorkStatus::Completed)
                    })
            })
            .collect()
    }

    pub fn topological_order(&self) -> Result<Vec<WorkNodeId>, TaskError> {
        // Kahn's algorithm on the DAG of DependsOn edges.
        //
        // Convention: for a DependsOn edge `from -> to`, `from` is the task
        // that *has* the dependency, and `to` is the *dependency* (the task
        // that must complete first).  "in_degree" therefore counts how many
        // unresolved dependencies each node still has — nodes with in_degree ==
        // 0 are the ones ready to run.
        let dependency_edges = self
            .edges
            .iter()
            .filter(|edge| edge.kind == WorkEdgeKind::DependsOn)
            .collect::<Vec<_>>();
        let mut in_degree = self
            .nodes
            .keys()
            .cloned()
            .map(|id| (id, 0usize))
            .collect::<BTreeMap<_, _>>();
        for edge in &dependency_edges {
            *in_degree.entry(edge.from.clone()).or_default() += 1;
        }
        let mut queue = in_degree
            .iter()
            .filter_map(|(id, degree)| (*degree == 0).then_some(id.clone()))
            .collect::<VecDeque<_>>();
        let mut result = Vec::new();
        while let Some(current) = queue.pop_front() {
            result.push(current.clone());
            for edge in dependency_edges.iter().filter(|edge| edge.to == current) {
                let degree =
                    in_degree
                        .get_mut(&edge.from)
                        .ok_or_else(|| TaskError::InvalidInput {
                            reason: t_with_params(
                                "task.workGraph.dependencyNotFound",
                                &[("node", &edge.from.as_str())],
                            ),
                        })?;
                *degree -= 1;
                if *degree == 0 {
                    queue.push_back(edge.from.clone());
                }
            }
        }
        if result.len() != self.nodes.len() {
            return Err(TaskError::InvalidInput {
                reason: t("task.workGraph.cycleDependency"),
            });
        }
        Ok(result)
    }

    fn insert_node(&mut self, node: WorkNode) -> Result<(), TaskError> {
        if self.nodes.insert(node.id.clone(), node.clone()).is_some() {
            return Err(TaskError::InvalidInput {
                reason: t_with_params(
                    "task.workGraph.duplicateNode",
                    &[("node", node.id.as_str())],
                ),
            });
        }
        Ok(())
    }

    fn normalize_and_validate(&mut self) -> Result<(), TaskError> {
        self.edges.sort_by(|left, right| {
            left.from
                .cmp(&right.from)
                .then_with(|| left.to.cmp(&right.to))
                .then_with(|| (left.kind as u8).cmp(&(right.kind as u8)))
        });
        self.edges.dedup();
        for edge in &self.edges {
            if !self.nodes.contains_key(&edge.from) || !self.nodes.contains_key(&edge.to) {
                return Err(TaskError::InvalidInput {
                    reason: t_with_params(
                        "task.workGraph.edgeReferencesMissingNode",
                        &[("from", edge.from.as_str()), ("to", edge.to.as_str())],
                    ),
                });
            }
            if edge.from == edge.to {
                return Err(TaskError::InvalidInput {
                    reason: t_with_params(
                        "task.workGraph.noSelfLoop",
                        &[("node", edge.from.as_str())],
                    ),
                });
            }
        }
        let owners = self
            .edges
            .iter()
            .filter(|edge| edge.kind == WorkEdgeKind::Owns)
            .fold(
                BTreeMap::<WorkNodeId, BTreeSet<WorkNodeId>>::new(),
                |mut map, edge| {
                    map.entry(edge.to.clone())
                        .or_default()
                        .insert(edge.from.clone());
                    map
                },
            );
        if let Some((node, owners)) = owners.iter().find(|(_, owners)| owners.len() > 1) {
            let owner_list = owners
                .iter()
                .map(WorkNodeId::as_str)
                .collect::<Vec<_>>()
                .join(",");
            return Err(TaskError::InvalidInput {
                reason: t_with_params(
                    "task.workGraph.multipleOwners",
                    &[("node", node.as_str()), ("owners", &owner_list)],
                ),
            });
        }
        self.topological_order()?;
        Ok(())
    }
}

fn work_status_from_task(status: TaskStatus) -> WorkStatus {
    match status {
        TaskStatus::Pending | TaskStatus::Scheduled => WorkStatus::Pending,
        TaskStatus::Running => WorkStatus::Running,
        TaskStatus::Finished => WorkStatus::Completed,
        TaskStatus::Failed => WorkStatus::Failed,
        TaskStatus::Stopped => WorkStatus::Cancelled,
        TaskStatus::Paused => WorkStatus::Paused,
    }
}

fn work_status_from_todo(status: &str) -> Result<WorkStatus, TaskError> {
    match status {
        "pending" => Ok(WorkStatus::Pending),
        "in_progress" => Ok(WorkStatus::Running),
        "completed" => Ok(WorkStatus::Completed),
        other => Err(TaskError::InvalidInput {
            reason: t_with_params("task.workGraph.unknownTodoStatus", &[("status", other)]),
        }),
    }
}

fn work_status_from_agent(status: &str) -> Result<WorkStatus, TaskError> {
    match status {
        "idle" | "pending" => Ok(WorkStatus::Pending),
        "running" | "waiting_for_message" => Ok(WorkStatus::Running),
        "finished" | "completed" => Ok(WorkStatus::Completed),
        "failed" => Ok(WorkStatus::Failed),
        "cancelled" | "stopped" | "killed" => Ok(WorkStatus::Cancelled),
        other => Err(TaskError::InvalidInput {
            reason: t_with_params("task.workGraph.unknownAgentStatus", &[("status", other)]),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TaskId, TaskKind, TaskManager};

    #[test]
    fn task_todo_agent_ownership_and_dependencies_share_one_graph() {
        let mut manager = TaskManager::default();
        let build = TaskId::new("build").expect("valid task id");
        let verify = TaskId::new("verify").expect("valid task id");
        manager
            .create_detailed(
                build.clone(),
                "Build",
                "compile",
                None,
                Some("agent-a".to_string()),
                TaskKind::Agent,
                false,
            )
            .expect("create build");
        manager
            .create_detailed(
                verify.clone(),
                "Verify",
                "test",
                None,
                Some("agent-b".to_string()),
                TaskKind::Agent,
                false,
            )
            .expect("create verify");
        manager.block_task(&build, &verify).expect("add dependency");
        let todos = vec![WorkTodoProjection {
            id: "todo-build".to_string(),
            content: "Build project".to_string(),
            status: "in_progress".to_string(),
            owner_agent_id: Some("agent-a".to_string()),
            task_id: Some("build".to_string()),
        }];
        let agents = vec![
            WorkAgentProjection {
                id: "agent-a".to_string(),
                role: "builder".to_string(),
                status: "running".to_string(),
                current_task_id: Some("build".to_string()),
            },
            WorkAgentProjection {
                id: "agent-b".to_string(),
                role: "verifier".to_string(),
                status: "idle".to_string(),
                current_task_id: Some("verify".to_string()),
            },
        ];

        let graph = WorkGraph::build(&manager.list(), &todos, &agents).expect("build work graph");
        assert_eq!(graph.nodes().count(), 5);
        assert!(graph.edges().iter().any(|edge| {
            edge.kind == WorkEdgeKind::Mirrors
                && edge.from.as_str() == "todo:todo-build"
                && edge.to.as_str() == "task:build"
        }));
        assert_eq!(
            graph
                .topological_order()
                .expect("topological order")
                .iter()
                .position(|id| id.as_str() == "task:build")
                .unwrap()
                < graph
                    .topological_order()
                    .expect("topological order")
                    .iter()
                    .position(|id| id.as_str() == "task:verify")
                    .unwrap(),
            true
        );
    }
}
