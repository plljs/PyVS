use crate::TaskError;
use poem_i18n::{t, t_with_params};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// 任务 ID。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TaskId(String);

impl TaskId {
    pub fn new(value: impl Into<String>) -> Result<Self, TaskError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(TaskError::InvalidInput {
                reason: t("task.error.idEmpty"),
            });
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn pending_record_id() -> Self {
        Self("pending".to_string())
    }
}

/// 任务类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskKind {
    Shell,
    Agent,
    RemoteAgent,
    InProcessTeammate,
    Workflow,
    MonitorMcp,
    Dream,
}

impl TaskKind {
    pub fn name(self) -> &'static str {
        match self {
            TaskKind::Shell => "shell",
            TaskKind::Agent => "agent",
            TaskKind::RemoteAgent => "remote_agent",
            TaskKind::InProcessTeammate => "in_process_teammate",
            TaskKind::Workflow => "workflow",
            TaskKind::MonitorMcp => "monitor_mcp",
            TaskKind::Dream => "dream",
        }
    }

    /// 返回 TS `TaskType` 文本。
    pub fn legacy_type(self) -> &'static str {
        match self {
            TaskKind::Shell => "local_bash",
            TaskKind::Agent => "local_agent",
            TaskKind::RemoteAgent => "remote_agent",
            TaskKind::InProcessTeammate => "in_process_teammate",
            TaskKind::Workflow => "local_workflow",
            TaskKind::MonitorMcp => "monitor_mcp",
            TaskKind::Dream => "dream",
        }
    }

    /// 返回 TS `TASK_ID_PREFIXES` 对应前缀。
    pub fn legacy_id_prefix(self) -> char {
        match self {
            TaskKind::Shell => 'b',
            TaskKind::Agent => 'a',
            TaskKind::RemoteAgent => 'r',
            TaskKind::InProcessTeammate => 't',
            TaskKind::Workflow => 'w',
            TaskKind::MonitorMcp => 'm',
            TaskKind::Dream => 'd',
        }
    }
}

const TASK_ID_ALPHABET: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";

/// 复刻 TS `generateTaskId(type)` 的 ID 格式：一位类型前缀加 8 位 base36 字符。
pub fn generate_task_id_like_ts(kind: TaskKind) -> Result<TaskId, TaskError> {
    let mut bytes = [0_u8; 8];
    getrandom::fill(&mut bytes).map_err(|error| TaskError::InvalidInput {
        reason: t_with_params(
            "task.error.generateIdRandomBytesFailed",
            &[("error", &error.to_string())],
        ),
    })?;
    generate_task_id_like_ts_with_bytes(kind, bytes)
}

/// 使用调用方提供的 8 字节复刻 TS `generateTaskId(type)`。
///
/// TS 对每个随机字节执行 `byte % 36`，再索引
/// `0123456789abcdefghijklmnopqrstuvwxyz`。
pub fn generate_task_id_like_ts_with_bytes(
    kind: TaskKind,
    bytes: [u8; 8],
) -> Result<TaskId, TaskError> {
    let mut id = String::with_capacity(9);
    id.push(kind.legacy_id_prefix());
    for byte in bytes {
        id.push(TASK_ID_ALPHABET[(byte as usize) % TASK_ID_ALPHABET.len()] as char);
    }
    TaskId::new(id)
}

/// 任务状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    Pending,
    Scheduled,
    Running,
    Finished,
    Failed,
    Stopped,
    Paused,
}

impl TaskStatus {
    /// 返回与旧 TS 持久化边界兼容的状态文本。
    ///
    /// `utils/tasks.ts` 的任务文件使用 `pending` / `in_progress` / `completed`；
    /// `Task.ts` 的后台任务状态使用 `pending` / `running` / `completed` /
    /// `failed` / `killed`。Rust 快照写出后台状态文本，同时读取两套旧值。
    pub fn as_legacy_str(self) -> &'static str {
        match self {
            TaskStatus::Pending => "pending",
            TaskStatus::Scheduled => "scheduled",
            TaskStatus::Running => "running",
            TaskStatus::Finished => "completed",
            TaskStatus::Failed => "failed",
            TaskStatus::Stopped => "killed",
            TaskStatus::Paused => "paused",
        }
    }

    /// 从旧 TS/Rust 快照状态文本解析任务状态。
    ///
    /// 该函数同时接受旧协作任务的 `in_progress`、旧后台任务的 `running`、
    /// 以及早期 Rust derive serde 可能写出的 PascalCase 变体。
    pub fn from_legacy_str(value: &str) -> Option<Self> {
        match value {
            "pending" | "Pending" => Some(TaskStatus::Pending),
            "scheduled" | "Scheduled" => Some(TaskStatus::Scheduled),
            "running" | "in_progress" | "Running" => Some(TaskStatus::Running),
            "completed" | "Finished" => Some(TaskStatus::Finished),
            "failed" | "Failed" => Some(TaskStatus::Failed),
            "killed" | "stopped" | "Stopped" => Some(TaskStatus::Stopped),
            "paused" | "Paused" => Some(TaskStatus::Paused),
            _ => None,
        }
    }
}

impl Serialize for TaskStatus {
    /// 序列化为旧 TS 兼容的小写状态文本。
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.as_legacy_str())
    }
}

impl<'de> Deserialize<'de> for TaskStatus {
    /// 反序列化旧 TS/Rust 状态文本。
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::from_legacy_str(&value).ok_or_else(|| {
            serde::de::Error::custom(t_with_params(
                "task.error.unknownStatus",
                &[("value", &value)],
            ))
        })
    }
}

/// 任务状态图标语义。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskStatusIcon {
    Cross,
    Question,
    Warning,
    Ellipsis,
    Play,
    Tick,
    Bullet,
}

impl TaskStatusIcon {
    /// 返回与前端 figures 字段对应的稳定名称。
    pub fn name(self) -> &'static str {
        match self {
            TaskStatusIcon::Cross => "cross",
            TaskStatusIcon::Question => "question",
            TaskStatusIcon::Warning => "warning",
            TaskStatusIcon::Ellipsis => "ellipsis",
            TaskStatusIcon::Play => "play",
            TaskStatusIcon::Tick => "tick",
            TaskStatusIcon::Bullet => "bullet",
        }
    }
}

/// 任务状态颜色语义。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskStatusColor {
    Success,
    Error,
    Warning,
    Background,
}

impl TaskStatusColor {
    /// 返回前端语义色名称。
    pub fn name(self) -> &'static str {
        match self {
            TaskStatusColor::Success => "success",
            TaskStatusColor::Error => "error",
            TaskStatusColor::Warning => "warning",
            TaskStatusColor::Background => "background",
        }
    }
}

/// 任务状态展示选项。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskStatusDisplayOptions {
    pub is_idle: bool,
    pub awaiting_approval: bool,
    pub has_error: bool,
    pub shutdown_requested: bool,
}

/// 队友任务活动展示上下文。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeammateActivityContext {
    pub shutdown_requested: bool,
    pub awaiting_plan_approval: bool,
    pub is_idle: bool,
    pub recent_activity_summary: Option<String>,
    pub last_activity_description: Option<String>,
}

/// 背景任务页脚可见性输入。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundTaskFooterItem {
    pub is_background: bool,
    pub is_in_process_teammate: bool,
    pub is_panel_agent: bool,
}

/// 判断状态是否是前端 TaskStatus 的终态。
pub fn is_terminal_status(status: TaskStatus) -> bool {
    matches!(
        status,
        TaskStatus::Finished | TaskStatus::Failed | TaskStatus::Stopped
    )
}

/// 获取任务状态图标语义，优先级与 TS `getTaskStatusIcon` 保持一致。
pub fn task_status_icon(status: TaskStatus, options: TaskStatusDisplayOptions) -> TaskStatusIcon {
    if options.has_error {
        return TaskStatusIcon::Cross;
    }
    if options.awaiting_approval {
        return TaskStatusIcon::Question;
    }
    if options.shutdown_requested {
        return TaskStatusIcon::Warning;
    }
    if status == TaskStatus::Running {
        if options.is_idle {
            return TaskStatusIcon::Ellipsis;
        }
        return TaskStatusIcon::Play;
    }
    if status == TaskStatus::Finished {
        return TaskStatusIcon::Tick;
    }
    if matches!(status, TaskStatus::Failed | TaskStatus::Stopped) {
        return TaskStatusIcon::Cross;
    }
    TaskStatusIcon::Bullet
}

/// 获取任务状态颜色语义，优先级与 TS `getTaskStatusColor` 保持一致。
pub fn task_status_color(status: TaskStatus, options: TaskStatusDisplayOptions) -> TaskStatusColor {
    if options.has_error {
        return TaskStatusColor::Error;
    }
    if options.awaiting_approval || options.shutdown_requested {
        return TaskStatusColor::Warning;
    }
    if options.is_idle {
        return TaskStatusColor::Background;
    }
    match status {
        TaskStatus::Finished => TaskStatusColor::Success,
        TaskStatus::Failed => TaskStatusColor::Error,
        TaskStatus::Stopped => TaskStatusColor::Warning,
        _ => TaskStatusColor::Background,
    }
}

/// 描述进行中队友活动。
pub fn describe_teammate_activity(context: &TeammateActivityContext) -> String {
    if context.shutdown_requested {
        return "stopping".to_string();
    }
    if context.awaiting_plan_approval {
        return "awaiting approval".to_string();
    }
    if context.is_idle {
        return "idle".to_string();
    }
    context
        .recent_activity_summary
        .as_deref()
        .filter(|value| !value.is_empty())
        .or_else(|| {
            context
                .last_activity_description
                .as_deref()
                .filter(|value| !value.is_empty())
        })
        .unwrap_or("working")
        .to_string()
}

/// 判断背景任务页脚是否应被 spinner tree 完全接管。
pub fn should_hide_tasks_footer(
    tasks: &[BackgroundTaskFooterItem],
    show_spinner_tree: bool,
    exclude_panel_agents: bool,
) -> bool {
    if !show_spinner_tree {
        return false;
    }
    let mut has_visible_task = false;
    for task in tasks {
        if !task.is_background || (exclude_panel_agents && task.is_panel_agent) {
            continue;
        }
        has_visible_task = true;
        if !task.is_in_process_teammate {
            return false;
        }
    }
    has_visible_task
}

/// 任务优先级。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum TaskPriority {
    /// 低优先级。
    Low,
    /// 普通优先级。
    Normal,
    /// 高优先级。
    High,
    /// 紧急。
    Critical,
}

impl TaskPriority {
    /// 返回优先级数值（越大越优先）。
    pub fn value(self) -> u32 {
        match self {
            TaskPriority::Low => 1,
            TaskPriority::Normal => 5,
            TaskPriority::High => 10,
            TaskPriority::Critical => 100,
        }
    }
}

/// 单段任务输出。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskOutputChunk {
    /// 输出流名称。
    pub stream: TaskOutputStream,
    /// 输出内容。
    pub data: String,
}

/// 任务输出流。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskOutputStream {
    Stdout,
    Stderr,
}

/// 任务输出。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskOutput {
    /// 旧字段：完整 stdout 内容。
    pub stdout: String,
    /// 旧字段：完整 stderr 内容。
    pub stderr: String,
    /// 按追加顺序保存的输出片段。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chunks: Vec<TaskOutputChunk>,
}

impl TaskOutput {
    /// 追加标准输出。
    pub fn push_stdout(&mut self, data: &str) {
        if !data.is_empty() {
            self.chunks.push(TaskOutputChunk {
                stream: TaskOutputStream::Stdout,
                data: data.to_string(),
            });
        }
        self.stdout.push_str(data);
    }

    /// 追加标准错误。
    pub fn push_stderr(&mut self, data: &str) {
        if !data.is_empty() {
            self.chunks.push(TaskOutputChunk {
                stream: TaskOutputStream::Stderr,
                data: data.to_string(),
            });
        }
        self.stderr.push_str(data);
    }

    /// 合并输出为单个字符串。
    pub fn combined(&self) -> String {
        if !self.chunks.is_empty() {
            return self
                .chunks
                .iter()
                .map(|chunk| chunk.data.as_str())
                .collect::<String>();
        }
        if self.stderr.is_empty() {
            self.stdout.clone()
        } else if self.stdout.is_empty() {
            self.stderr.clone()
        } else {
            format!("{}\n{}", self.stdout, self.stderr)
        }
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.stdout.is_empty() && self.stderr.is_empty()
    }

    /// 总字节数。
    pub fn total_bytes(&self) -> usize {
        self.stdout.len() + self.stderr.len()
    }
}

/// 任务进度。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskProgress {
    /// 当前步骤。
    pub current: usize,
    /// 总步骤数。
    pub total: usize,
    /// 当前步骤描述。
    pub description: String,
}

impl TaskProgress {
    /// 进度百分比 (0-100)。
    pub fn percent(&self) -> u8 {
        if self.total == 0 {
            return 0;
        }
        ((self.current as f64 / self.total as f64) * 100.0).min(100.0) as u8
    }

    /// 是否已完成。
    pub fn is_complete(&self) -> bool {
        self.total > 0 && self.current >= self.total
    }
}

/// 任务标签。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TaskTag(pub String);

/// 任务。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub id: TaskId,
    pub title: String,
    /// 任务详细描述。
    pub description: String,
    /// 进行中状态展示文本。
    pub active_form: Option<String>,
    /// 任务所有者。
    pub owner: Option<String>,
    pub kind: TaskKind,
    pub status: TaskStatus,
    pub is_background: bool,
    pub depends_on: Vec<TaskId>,
    /// 此任务会阻塞的任务 ID。
    pub blocks: Vec<TaskId>,
    pub output: TaskOutput,
    pub log: Vec<String>,
    /// 优先级。
    pub priority: TaskPriority,
    /// 进度。
    pub progress: Option<TaskProgress>,
    /// 标签。
    pub tags: Vec<TaskTag>,
    /// 元数据。
    pub metadata: HashMap<String, Value>,
    /// 重试次数。
    pub retry_count: u32,
    /// 最大重试次数。
    pub max_retries: u32,
    /// 创建时间（毫秒）。
    pub created_at_ms: u64,
    /// 开始时间（毫秒）。
    pub started_at_ms: Option<u64>,
    /// 完成时间（毫秒）。
    pub finished_at_ms: Option<u64>,
}

impl Task {
    /// 检查任务是否可以启动（所有依赖已完成）。
    pub fn can_start(&self, completed_ids: &[TaskId]) -> bool {
        self.depends_on
            .iter()
            .all(|dep| completed_ids.contains(dep))
    }

    /// 检查任务是否在后台运行。
    pub fn is_background_running(&self) -> bool {
        self.is_background
            && matches!(
                self.status,
                TaskStatus::Running | TaskStatus::Pending | TaskStatus::Scheduled
            )
    }

    /// 获取紧凑的 pill 标签。
    pub fn pill_label(&self) -> String {
        let status_icon = match self.status {
            TaskStatus::Pending => "○",
            TaskStatus::Scheduled => "◐",
            TaskStatus::Running => "●",
            TaskStatus::Finished => "✓",
            TaskStatus::Failed => "✗",
            TaskStatus::Stopped => "■",
            TaskStatus::Paused => "❚❚",
        };
        let kind_name = self.kind.name();
        format!("{status_icon} {kind_name}: {}", self.title)
    }

    /// 运行时长（毫秒）。
    pub fn runtime_ms(&self) -> Option<u64> {
        let start = self.started_at_ms?;
        let end = self.finished_at_ms.unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64
        });
        Some(end.saturating_sub(start))
    }

    /// 是否可以重试。
    pub fn can_retry(&self) -> bool {
        self.status == TaskStatus::Failed && self.retry_count < self.max_retries
    }

    /// 是否是终态。
    pub fn is_terminal(&self) -> bool {
        matches!(
            self.status,
            TaskStatus::Finished | TaskStatus::Failed | TaskStatus::Stopped
        )
    }

    /// 是否有标签。
    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.iter().any(|t| t.0 == tag)
    }
}

/// 任务图（DAG）。
///
/// 用于可视化任务依赖关系。
#[derive(Debug, Clone, Default)]
pub struct TaskGraph {
    /// 节点：任务 ID。
    nodes: Vec<TaskId>,
    /// 边：(from, to) 表示 from 依赖 to。
    edges: Vec<(TaskId, TaskId)>,
}

impl TaskGraph {
    /// 创建空图。
    pub fn new() -> Self {
        Self::default()
    }

    /// 添加节点。
    pub fn add_node(&mut self, id: TaskId) {
        if !self.nodes.contains(&id) {
            self.nodes.push(id);
        }
    }

    /// 添加边（from 依赖 to）。
    pub fn add_edge(&mut self, from: TaskId, to: TaskId) {
        self.edges.push((from, to));
    }

    /// 从任务列表构建图。
    pub fn from_tasks(tasks: &[Task]) -> Self {
        let mut graph = Self::new();
        for task in tasks {
            graph.add_node(task.id.clone());
            for dep in &task.depends_on {
                graph.add_edge(task.id.clone(), dep.clone());
            }
        }
        graph
    }

    /// 获取节点数。
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// 获取边数。
    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }

    /// 获取没有依赖的任务（根节点）。
    pub fn root_tasks(&self) -> Vec<&TaskId> {
        self.nodes
            .iter()
            .filter(|id| !self.edges.iter().any(|(from, _)| from == *id))
            .collect()
    }

    /// 获取被依赖的任务（叶节点）。
    pub fn leaf_tasks(&self) -> Vec<&TaskId> {
        self.nodes
            .iter()
            .filter(|id| !self.edges.iter().any(|(_, to)| to == *id))
            .collect()
    }

    /// 检测是否存在循环依赖。
    pub fn has_cycle(&self) -> bool {
        let mut visited = std::collections::HashSet::new();
        let mut in_stack = std::collections::HashSet::new();

        for node in &self.nodes {
            if self.dfs_cycle(node, &mut visited, &mut in_stack) {
                return true;
            }
        }
        false
    }

    fn dfs_cycle(
        &self,
        node: &TaskId,
        visited: &mut std::collections::HashSet<TaskId>,
        in_stack: &mut std::collections::HashSet<TaskId>,
    ) -> bool {
        if in_stack.contains(node) {
            return true;
        }
        if visited.contains(node) {
            return false;
        }
        visited.insert(node.clone());
        in_stack.insert(node.clone());

        for (from, to) in &self.edges {
            if from == node && self.dfs_cycle(to, visited, in_stack) {
                return true;
            }
        }

        in_stack.remove(node);
        false
    }

    /// 拓扑排序（返回执行顺序）。
    pub fn topological_sort(&self) -> Result<Vec<TaskId>, TaskError> {
        // 使用有序容器保证同一个 DAG 在不同进程/哈希种子下产生相同的
        // 执行顺序。原先的 HashMap + Vec 会让多个就绪节点随机竞争，
        // 破坏检查点恢复和审计日志的可复现性。
        let mut in_degree: BTreeMap<TaskId, u32> = BTreeMap::new();
        for node in &self.nodes {
            in_degree.insert(node.clone(), 0);
        }
        for (from, _to) in &self.edges {
            *in_degree.entry(from.clone()).or_insert(0) += 1;
        }

        let mut queue: BTreeSet<TaskId> = in_degree
            .iter()
            .filter(|(_, deg)| **deg == 0)
            .map(|(id, _)| id.clone())
            .collect();

        let mut result = Vec::new();
        while let Some(current) = queue.pop_first() {
            result.push(current.clone());
            for (_from, to) in &self.edges {
                if *to == current
                    && let Some(deg) = in_degree.get_mut(_from)
                {
                    *deg -= 1;
                    if *deg == 0 {
                        queue.insert(_from.clone());
                    }
                }
            }
        }

        if result.len() != self.nodes.len() {
            return Err(TaskError::InvalidInput {
                reason: t("task.error.cycleDetected"),
            });
        }
        Ok(result)
    }
}
