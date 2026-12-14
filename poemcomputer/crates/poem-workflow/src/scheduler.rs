//! 基于 DAG（有向无环图）的任务调度器。
//!
//! 提供带依赖解析的高效任务调度。

use crate::error::{WorkflowError, WorkflowResult};
use crate::primitives::*;
use petgraph::algo::{has_path_connecting, toposort};
use petgraph::graph::{DiGraph, NodeIndex};
use std::collections::{HashMap, HashSet, VecDeque};

/// 工作流任务的 DAG 调度器。
pub struct DagScheduler {
    /// 任务图。
    graph: DiGraph<TaskId, ()>,
    /// 任务 ID 到节点索引的映射。
    task_to_node: HashMap<TaskId, NodeIndex>,
    /// 任务定义。
    tasks: HashMap<TaskId, TaskDef>,
    /// 就绪队列（准备执行的任务）。
    ready_queue: VecDeque<TaskId>,
    /// 运行中的任务。
    running: HashSet<TaskId>,
    /// 已完成的任务。
    completed: HashSet<TaskId>,
    /// 失败的任务。
    failed: HashSet<TaskId>,
    /// 协作挂起的任务。
    suspended: HashSet<TaskId>,
    /// 运行中任务当前持有的独占资源。
    allocated_resources: HashMap<String, TaskId>,
}

impl DagScheduler {
    /// 创建新的 DAG 调度器。
    pub fn new() -> Self {
        Self {
            graph: DiGraph::new(),
            task_to_node: HashMap::new(),
            tasks: HashMap::new(),
            ready_queue: VecDeque::new(),
            running: HashSet::new(),
            completed: HashSet::new(),
            failed: HashSet::new(),
            suspended: HashSet::new(),
            allocated_resources: HashMap::new(),
        }
    }

    /// 根据工作流定义构建调度器。
    pub fn from_workflow(workflow: &WorkflowDef) -> WorkflowResult<Self> {
        Self::from_workflow_with_completed(workflow, std::iter::empty())
    }

    pub fn from_workflow_with_completed<I>(
        workflow: &WorkflowDef,
        completed: I,
    ) -> WorkflowResult<Self>
    where
        I: IntoIterator<Item = TaskId>,
    {
        let mut scheduler = Self::new();

        // 将所有任务添加为节点
        for (_task_id, task_def) in &workflow.tasks {
            scheduler.add_task(task_def.clone());
        }

        // 为依赖添加边
        for (task_id, task_def) in &workflow.tasks {
            for dep_id in &task_def.dependencies {
                scheduler.add_dependency(dep_id, task_id)?;
            }
        }

        // 验证 DAG（无环）
        scheduler.validate()?;

        for task_id in completed {
            if !scheduler.tasks.contains_key(&task_id) {
                return Err(WorkflowError::TaskNotFound(task_id.as_str().to_string()));
            }
            scheduler.completed.insert(task_id);
        }

        // 初始化就绪队列（无依赖的任务）
        scheduler.initialize_ready_queue();

        Ok(scheduler)
    }

    /// 向图中添加任务。
    pub fn add_task(&mut self, task: TaskDef) {
        let task_id = task.id.clone();
        let node_idx = self.graph.add_node(task_id.clone());
        self.task_to_node.insert(task_id.clone(), node_idx);
        self.tasks.insert(task_id, task);
    }

    /// 添加依赖边（dep_id -> task_id）。
    pub fn add_dependency(&mut self, dep_id: &TaskId, task_id: &TaskId) -> WorkflowResult<()> {
        let from = self
            .task_to_node
            .get(dep_id)
            .ok_or_else(|| WorkflowError::TaskNotFound(dep_id.as_str().to_string()))?;
        let to = self
            .task_to_node
            .get(task_id)
            .ok_or_else(|| WorkflowError::TaskNotFound(task_id.as_str().to_string()))?;

        self.graph.add_edge(*from, *to, ());

        // 检查环（自依赖或从任务到依赖已存在路径）。
        // 返回前移除试探性边，避免被拒绝的变更使调度器处于无效状态。
        if has_path_connecting(&self.graph, *to, *from, None) {
            if let Some(edge) = self.graph.find_edge(*from, *to) {
                self.graph.remove_edge(edge);
            }
            return Err(WorkflowError::CycleDetected(format!(
                "Dependency cycle: {} -> {}",
                task_id.as_str(),
                dep_id.as_str()
            )));
        }

        Ok(())
    }

    /// 验证 DAG（确保不存在循环）。
    pub fn validate(&self) -> WorkflowResult<()> {
        match toposort(&self.graph, None) {
            Ok(_) => Ok(()),
            Err(_) => Err(WorkflowError::CycleDetected(
                "Workflow contains cycles".to_string(),
            )),
        }
    }

    /// 使用无依赖任务初始化就绪队列。
    fn initialize_ready_queue(&mut self) {
        let mut initial = Vec::new();
        for task_id in self.task_to_node.keys() {
            if self.all_dependencies_completed(task_id)
                && !self.completed.contains(task_id)
                && !self.failed.contains(task_id)
            {
                initial.push(task_id.clone());
            }
        }
        for task_id in initial {
            self.enqueue_ready(task_id);
        }
    }

    /// 获取下一个就绪任务。
    pub fn next_ready(&mut self) -> Option<TaskId> {
        let index = self.ready_queue.iter().position(|task_id| {
            self.tasks.get(task_id).is_some_and(|task| {
                task.resources
                    .iter()
                    .all(|resource| !self.allocated_resources.contains_key(resource))
            })
        })?;
        self.ready_queue.remove(index)
    }

    /// 获取当前所有就绪任务。
    pub fn ready_tasks(&self) -> Vec<TaskId> {
        self.ready_queue.iter().cloned().collect()
    }

    /// 将任务标记为已开始。
    pub fn start_task(&mut self, task_id: &TaskId) {
        if let Some(task) = self.tasks.get(task_id) {
            for resource in &task.resources {
                self.allocated_resources
                    .insert(resource.clone(), task_id.clone());
            }
        }
        self.running.insert(task_id.clone());
    }

    /// 将任务标记为已完成。
    pub fn complete_task(&mut self, task_id: &TaskId) {
        self.running.remove(task_id);
        self.release_resources(task_id);
        self.completed.insert(task_id.clone());

        // 更新就绪队列：检查是否有依赖任务现在就绪
        self.update_ready_queue(task_id);
    }

    /// 将任务标记为失败。
    pub fn fail_task(&mut self, task_id: &TaskId) {
        self.running.remove(task_id);
        self.release_resources(task_id);
        self.failed.insert(task_id.clone());

        // 检查依赖任务是否应被跳过
        self.skip_dependent_tasks(task_id);
    }

    /// 任务完成后更新就绪队列。
    fn update_ready_queue(&mut self, completed_task_id: &TaskId) {
        let Some(node_idx) = self.task_to_node.get(completed_task_id).copied() else {
            return;
        };

        // 查找所有依赖已完成任务的任务
        let dependent_ids: Vec<_> = self
            .graph
            .neighbors_directed(node_idx, petgraph::Direction::Outgoing)
            .map(|dependent_node| self.graph[dependent_node].clone())
            .collect();
        for dependent_id in dependent_ids {
            // 检查该依赖任务的所有依赖是否完成
            if self.all_dependencies_completed(&dependent_id) {
                if !self.completed.contains(&dependent_id)
                    && !self.failed.contains(&dependent_id)
                    && !self.running.contains(&dependent_id)
                    && !self.ready_queue.contains(&dependent_id)
                {
                    self.enqueue_ready(dependent_id);
                }
            }
        }
    }

    /// 检查任务的所有依赖是否完成。
    fn all_dependencies_completed(&self, task_id: &TaskId) -> bool {
        let Some(node_idx) = self.task_to_node.get(task_id).copied() else {
            return false;
        };

        for dep_node in self
            .graph
            .neighbors_directed(node_idx, petgraph::Direction::Incoming)
        {
            let dep_id = self.graph[dep_node].clone();
            if !self.completed.contains(&dep_id) {
                return false;
            }
        }

        true
    }

    /// 跳过依赖失败任务的所有任务。
    fn skip_dependent_tasks(&mut self, failed_task_id: &TaskId) {
        let Some(node_idx) = self.task_to_node.get(failed_task_id).copied() else {
            return;
        };

        // 查找所有直接依赖项
        let mut to_skip: Vec<TaskId> = Vec::new();
        for dependent_node in self
            .graph
            .neighbors_directed(node_idx, petgraph::Direction::Outgoing)
        {
            to_skip.push(self.graph[dependent_node].clone());
        }

        // 将其标记为跳过（若未设置 continue_on_failure）
        for task_id in to_skip {
            if let Some(task_def) = self.tasks.get(&task_id) {
                if !task_def.continue_on_failure {
                    self.failed.insert(task_id.clone());
                    // 递归跳过它们的依赖项
                    self.skip_dependent_tasks(&task_id);
                }
            }
        }
    }

    /// 获取任务定义。
    pub fn get_task(&self, task_id: &TaskId) -> Option<&TaskDef> {
        self.tasks.get(task_id)
    }

    /// 检查所有任务是否完成。
    pub fn is_finished(&self) -> bool {
        let terminal = self.completed.len() + self.failed.len();
        terminal == self.tasks.len()
            && self.ready_queue.is_empty()
            && self.running.is_empty()
            && self.suspended.is_empty()
    }

    /// 协作挂起运行中的任务，释放资源并保留以便恢复。
    pub fn suspend_task(&mut self, task_id: &TaskId) -> WorkflowResult<()> {
        if !self.running.remove(task_id) {
            return Err(WorkflowError::InvalidWorkflow(format!(
                "task {} is not running",
                task_id.as_str()
            )));
        }
        self.release_resources(task_id);
        self.suspended.insert(task_id.clone());
        Ok(())
    }

    /// 当依赖仍满足时恢复协作式挂起的任务。
    pub fn resume_task(&mut self, task_id: &TaskId) -> WorkflowResult<()> {
        if !self.suspended.remove(task_id) {
            return Err(WorkflowError::InvalidWorkflow(format!(
                "task {} is not suspended",
                task_id.as_str()
            )));
        }
        if !self.all_dependencies_completed(task_id) {
            return Err(WorkflowError::InvalidWorkflow(format!(
                "dependencies are not complete for {}",
                task_id.as_str()
            )));
        }
        self.enqueue_ready(task_id.clone());
        Ok(())
    }

    /// 选择并协作式挂起正在运行的低优先级任务，以执行抢占。
    pub fn preempt_below(&mut self, incoming_priority: i32) -> WorkflowResult<Option<TaskId>> {
        let candidate = self
            .running
            .iter()
            .filter_map(|task_id| {
                self.tasks
                    .get(task_id)
                    .map(|task| (task.priority, task_id.clone()))
            })
            .filter(|(priority, _)| *priority < incoming_priority)
            .min_by(|left, right| {
                left.0
                    .cmp(&right.0)
                    .then_with(|| left.1.as_str().cmp(right.1.as_str()))
            })
            .map(|(_, task_id)| task_id);
        if let Some(task_id) = &candidate {
            self.suspend_task(task_id)?;
        }
        Ok(candidate)
    }

    pub fn resource_owner(&self, resource: &str) -> Option<&TaskId> {
        self.allocated_resources.get(resource)
    }

    /// 查找因独占资源阻塞最高优先级就绪任务的低优先级运行任务。调用方必须在调用
    /// `suspend_task` 前请求协作式检查点；此方法不会修改调度器状态。
    pub fn preemption_candidate_for_ready(&self) -> Option<TaskId> {
        self.ready_queue.iter().find_map(|ready_id| {
            let ready = self.tasks.get(ready_id)?;
            ready.resources.iter().find_map(|resource| {
                let owner_id = self.allocated_resources.get(resource)?;
                let owner = self.tasks.get(owner_id)?;
                (owner.priority < ready.priority).then(|| owner_id.clone())
            })
        })
    }

    fn enqueue_ready(&mut self, task_id: TaskId) {
        if self.ready_queue.contains(&task_id) {
            return;
        }
        self.ready_queue.push_back(task_id);
        let mut ready: Vec<_> = self.ready_queue.drain(..).collect();
        ready.sort_by(|left, right| {
            let left_priority = self.tasks.get(left).map_or(0, |task| task.priority);
            let right_priority = self.tasks.get(right).map_or(0, |task| task.priority);
            right_priority
                .cmp(&left_priority)
                .then_with(|| left.as_str().cmp(right.as_str()))
        });
        self.ready_queue.extend(ready);
    }

    fn release_resources(&mut self, task_id: &TaskId) {
        self.allocated_resources.retain(|_, owner| owner != task_id);
    }

    /// 获取执行统计信息。
    pub fn stats(&self) -> SchedulerStats {
        SchedulerStats {
            total_tasks: self.tasks.len(),
            ready: self.ready_queue.len(),
            running: self.running.len(),
            completed: self.completed.len(),
            failed: self.failed.len(),
        }
    }

    /// 获取执行顺序（拓扑排序）。
    pub fn execution_order(&self) -> WorkflowResult<Vec<TaskId>> {
        let sorted = toposort(&self.graph, None).map_err(|_| {
            WorkflowError::CycleDetected("Cannot compute execution order".to_string())
        })?;

        Ok(sorted
            .into_iter()
            .map(|idx| self.graph[idx].clone())
            .collect())
    }
}

impl Default for DagScheduler {
    fn default() -> Self {
        Self::new()
    }
}

/// 调度器统计信息。
#[derive(Debug, Clone)]
pub struct SchedulerStats {
    pub total_tasks: usize,
    pub ready: usize,
    pub running: usize,
    pub completed: usize,
    pub failed: usize,
}

impl SchedulerStats {
    pub fn progress(&self) -> f64 {
        if self.total_tasks == 0 {
            return 0.0;
        }
        (self.completed + self.failed) as f64 / self.total_tasks as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_scheduler_creation() {
        let mut wf = WorkflowDef::new("test");
        let task1 = TaskDef::new("t1", "Task 1", "tool");
        let task2 = TaskDef::new("t2", "Task 2", "tool").with_dependency(TaskId::from_string("t1"));

        wf = wf.with_task(task1).with_task(task2);

        let scheduler = DagScheduler::from_workflow(&wf).unwrap();
        let stats = scheduler.stats();
        assert_eq!(stats.total_tasks, 2);
    }

    #[test]
    fn test_cycle_detection() {
        let mut wf = WorkflowDef::new("test");
        let task1 = TaskDef::new("t1", "Task 1", "tool").with_dependency(TaskId::from_string("t2"));
        let task2 = TaskDef::new("t2", "Task 2", "tool").with_dependency(TaskId::from_string("t1"));

        wf = wf.with_task(task1).with_task(task2);

        let result = DagScheduler::from_workflow(&wf);
        assert!(result.is_err());
    }

    #[test]
    fn test_execution_order() {
        let mut wf = WorkflowDef::new("test");
        let task1 = TaskDef::new("t1", "Task 1", "tool");
        let task2 = TaskDef::new("t2", "Task 2", "tool").with_dependency(TaskId::from_string("t1"));
        let task3 = TaskDef::new("t3", "Task 3", "tool").with_dependency(TaskId::from_string("t2"));

        wf = wf.with_task(task1).with_task(task2).with_task(task3);

        let scheduler = DagScheduler::from_workflow(&wf).unwrap();
        let order = scheduler.execution_order().unwrap();

        // t1 必须在 t2 之前，t2 必须在 t3 之前
        let t1_pos = order.iter().position(|t| t.as_str() == "t1").unwrap();
        let t2_pos = order.iter().position(|t| t.as_str() == "t2").unwrap();
        let t3_pos = order.iter().position(|t| t.as_str() == "t3").unwrap();

        assert!(t1_pos < t2_pos);
        assert!(t2_pos < t3_pos);
    }

    #[test]
    fn test_ready_queue() {
        let mut wf = WorkflowDef::new("test");
        let task1 = TaskDef::new("t1", "Task 1", "tool");
        let task2 = TaskDef::new("t2", "Task 2", "tool").with_dependency(TaskId::from_string("t1"));

        wf = wf.with_task(task1).with_task(task2);

        let scheduler = DagScheduler::from_workflow(&wf).unwrap();
        let ready = scheduler.ready_tasks();

        // 初始时只有 t1 应处于就绪状态
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].as_str(), "t1");
    }

    #[test]
    fn prioritizes_ready_tasks_and_serializes_conflicting_resources() {
        let mut workflow = WorkflowDef::new("priority");
        workflow = workflow
            .with_task(TaskDef::new("low", "low", "tool").with_priority(1))
            .with_task(TaskDef::new("high", "high", "tool").with_priority(10))
            .with_task(
                TaskDef::new("shared-a", "shared-a", "tool")
                    .with_priority(5)
                    .with_resources(["workspace".to_string()]),
            )
            .with_task(
                TaskDef::new("shared-b", "shared-b", "tool")
                    .with_priority(4)
                    .with_resources(["workspace".to_string()]),
            );
        let mut scheduler = DagScheduler::from_workflow(&workflow).unwrap();
        assert_eq!(scheduler.next_ready().unwrap().as_str(), "high");
        let first_shared = scheduler.next_ready().unwrap();
        scheduler.start_task(&first_shared);
        assert_eq!(scheduler.resource_owner("workspace"), Some(&first_shared));
        assert_eq!(scheduler.next_ready().unwrap().as_str(), "low");
        assert!(scheduler.next_ready().is_none());
        scheduler.complete_task(&first_shared);
        assert!(scheduler.next_ready().is_some());
    }

    #[test]
    fn cooperative_preemption_releases_resources_and_resumes() {
        let mut workflow = WorkflowDef::new("preempt");
        workflow = workflow.with_task(
            TaskDef::new("background", "background", "agent")
                .with_priority(1)
                .with_resources(["gpu".to_string()]),
        );
        let mut scheduler = DagScheduler::from_workflow(&workflow).unwrap();
        let background = scheduler.next_ready().unwrap();
        scheduler.start_task(&background);
        assert_eq!(
            scheduler.preempt_below(10).unwrap(),
            Some(background.clone())
        );
        assert!(scheduler.resource_owner("gpu").is_none());
        scheduler.resume_task(&background).unwrap();
        assert_eq!(scheduler.next_ready().unwrap(), background);
    }
}
