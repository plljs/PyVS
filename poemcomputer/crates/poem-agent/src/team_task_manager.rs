//! Team Manager 和 Task Manager 实现。
//!
//! Team Manager: 管理多Agent团队的持久化配置和协作。
//! Task Manager: 管理后台任务的生命周期和状态。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use tokio::sync::{RwLock, mpsc};
use uuid::Uuid;

/// 平台配置目录。Windows 上先看 `APPDATA`，再回退到系统已知文件夹。
///
/// `dirs::config_dir()` 在 Windows 走系统 API，忽略环境变量，测试无法把它重定向到临时目录。
/// 正常情况下 `APPDATA` 与已知文件夹一致，所以生产行为不变。
pub fn platform_config_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    if let Some(appdata) = std::env::var_os("APPDATA").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(appdata));
    }
    dirs::config_dir()
}

// ============================================================================
// 团队管理器
// ============================================================================

/// 团队ID。
///
/// 使用字符串以便直接用于持久化文件名、API参数和团队注册表的键。
pub type TeamId = String;

/// Agent配置。
///
/// 描述成员的类型、提示词、工具、权限和可选模型；`disabled` 可用于保留配置但暂时停用成员。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentConfig {
    /// Agent名称
    pub name: String,
    /// Agent类型
    pub agent_type: AgentType,
    /// 系统提示
    pub system_prompt: Option<String>,
    /// 允许的工具列表
    pub tools: Vec<String>,
    /// 权限模式
    pub permission_mode: PermissionMode,
    /// 模型配置（可选，覆盖团队默认）
    pub model: Option<String>,
    /// 温度参数
    pub temperature: Option<f64>,
    /// 是否禁用
    pub disabled: bool,
}

/// Agent类型。
///
/// 用于选择团队成员的职责；`Custom` 表示从自定义定义文件加载的成员。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub enum AgentType {
    /// 代码探索器
    CodeExplorer,
    /// 计划制定器
    Planner,
    /// 通用Agent
    General,
    /// 构建Agent
    Build,
    /// 验证Agent
    Verification,
    /// 自定义Agent
    Custom,
}

/// 权限模式。
///
/// 从完全自主到所有操作确认逐级收紧，供Agent执行工具时选择审批策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub enum PermissionMode {
    /// 完全自主
    FullAutonomy,
    /// 破坏性操作需确认
    ConfirmDestructive,
    /// 所有操作需确认
    ConfirmAll,
}

/// 团队配置。
///
/// 团队是持久化的协作单元，包含成员、默认模型以及可选工作流定义。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Team {
    /// 团队ID
    pub id: TeamId,
    /// 团队名称
    pub name: String,
    /// 团队描述
    pub description: String,
    /// 团队成员
    pub members: Vec<AgentConfig>,
    /// 默认模型
    pub default_model: String,
    /// 创建时间
    pub created_at: chrono::DateTime<chrono::Utc>,
    /// 更新时间
    pub updated_at: chrono::DateTime<chrono::Utc>,
    /// 团队工作流
    pub workflow: Option<WorkflowDefinition>,
}

/// 工作流定义。
///
/// 通过步骤依赖和并行策略决定团队任务的编排方式。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowDefinition {
    /// 工作流步骤
    pub steps: Vec<WorkflowStep>,
    /// 并行执行策略
    pub parallel_strategy: ParallelStrategy,
}

/// 工作流步骤。
///
/// `depends_on` 列出必须先完成的步骤；`optional` 用于标记可跳过的步骤。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowStep {
    /// 步骤名称
    pub name: String,
    /// 执行该步骤的Agent
    pub agent: String,
    /// 依赖的前置步骤
    pub depends_on: Vec<String>,
    /// 是否可选
    pub optional: bool,
}

/// 并行执行策略。
///
/// 决定工作流是尽量并行、严格顺序，还是仅按依赖关系调度。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ParallelStrategy {
    /// 尽可能并行
    MaximizeParallel,
    /// 顺序执行
    Sequential,
    /// 按依赖执行
    DependencyBased,
}

/// Team Manager。
///
/// 维护内存中的团队注册表，并将团队配置和自定义Agent定义与磁盘同步。
pub struct TeamManager {
    /// 团队注册表
    teams: RwLock<HashMap<TeamId, Team>>,
    /// 持久化存储路径
    storage_path: PathBuf,
    /// 自定义Agent定义目录
    agents_dir: PathBuf,
}

impl TeamManager {
    /// 创建新的Team Manager。
    ///
    /// `storage_path` 是团队JSON和自定义Agent目录的根路径。
    pub fn new(storage_path: PathBuf) -> Self {
        let agents_dir = storage_path.join("agents");
        Self {
            teams: RwLock::new(HashMap::new()),
            storage_path,
            agents_dir,
        }
    }

    /// 创建默认Team Manager。
    ///
    /// 使用平台配置目录下的 `poemai` 作为持久化根目录。
    pub fn default_manager() -> Self {
        let storage_path = platform_config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("poemai");

        Self::new(storage_path)
    }

    /// 初始化，加载已有的团队和自定义Agent。
    ///
    /// 任一步骤的文件系统或解析错误都会通过 `TeamManagerError` 返回。
    pub async fn initialize(&self) -> Result<(), TeamManagerError> {
        // 加载团队配置
        self.load_teams().await?;

        // 加载自定义Agent
        self.load_custom_agents().await?;

        Ok(())
    }

    /// 创建新团队。
    ///
    /// 新团队从空成员和无工作流开始，创建成功后立即持久化。
    pub async fn create_team(
        &self,
        name: String,
        description: String,
        default_model: String,
    ) -> Result<Team, TeamManagerError> {
        let team = Team {
            id: Uuid::new_v4().to_string(),
            name,
            description,
            members: Vec::new(),
            default_model,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
            workflow: None,
        };

        self.save_team(&team).await?;

        Ok(team)
    }

    /// 添加Agent到团队。
    ///
    /// 团队不存在时返回 `TeamNotFound`；更新内存注册表后同步写入JSON文件。
    pub async fn add_agent_to_team(
        &self,
        team_id: &TeamId,
        agent: AgentConfig,
    ) -> Result<(), TeamManagerError> {
        let updated_team = {
            let mut teams = self.teams.write().await;
            let team = teams
                .get_mut(team_id)
                .ok_or_else(|| TeamManagerError::TeamNotFound(team_id.clone()))?;
            team.members.push(agent);
            team.updated_at = chrono::Utc::now();
            team.clone()
        };

        self.save_team(&updated_team).await?;

        Ok(())
    }

    /// 移除Agent。
    ///
    /// 按名称移除团队中的匹配成员；团队不存在时返回 `TeamNotFound`。
    pub async fn remove_agent_from_team(
        &self,
        team_id: &TeamId,
        agent_name: &str,
    ) -> Result<(), TeamManagerError> {
        let updated_team = {
            let mut teams = self.teams.write().await;
            let team = teams
                .get_mut(team_id)
                .ok_or_else(|| TeamManagerError::TeamNotFound(team_id.clone()))?;
            team.members.retain(|member| member.name != agent_name);
            team.updated_at = chrono::Utc::now();
            team.clone()
        };

        self.save_team(&updated_team).await?;

        Ok(())
    }

    /// 获取团队。
    ///
    /// 返回团队快照；找不到指定ID时返回 `None`。
    pub async fn get_team(&self, team_id: &TeamId) -> Option<Team> {
        self.teams.read().await.get(team_id).cloned()
    }

    /// 列出所有团队。
    ///
    /// 返回注册表中的团队快照，不保证顺序。
    pub async fn list_teams(&self) -> Vec<Team> {
        self.teams.read().await.values().cloned().collect()
    }

    /// 删除团队。
    ///
    /// 团队不存在返回 `TeamNotFound`；存在时同时移除对应持久化文件。
    pub async fn delete_team(&self, team_id: &TeamId) -> Result<(), TeamManagerError> {
        let mut teams = self.teams.write().await;

        if teams.remove(team_id).is_none() {
            return Err(TeamManagerError::TeamNotFound(team_id.clone()));
        }

        // 删除持久化文件
        let team_file = self
            .storage_path
            .join("teams")
            .join(format!("{}.json", team_id));
        if team_file.exists() {
            std::fs::remove_file(team_file)?;
        }

        Ok(())
    }

    /// 保存团队。
    ///
    /// 先更新内存注册表，再创建 `teams` 目录并序列化为JSON；IO或序列化失败会返回错误。
    async fn save_team(&self, team: &Team) -> Result<(), TeamManagerError> {
        let mut teams = self.teams.write().await;
        teams.insert(team.id.clone(), team.clone());

        // 持久化到文件
        let teams_dir = self.storage_path.join("teams");
        std::fs::create_dir_all(&teams_dir)?;

        let team_file = teams_dir.join(format!("{}.json", team.id));
        let content = serde_json::to_string_pretty(team)?;
        std::fs::write(team_file, content)?;

        Ok(())
    }

    /// 加载所有团队。
    ///
    /// 缺少团队目录视为空配置；单个文件读取或解析失败时跳过该文件，继续加载其他团队。
    async fn load_teams(&self) -> Result<(), TeamManagerError> {
        let teams_dir = self.storage_path.join("teams");

        if !teams_dir.exists() {
            return Ok(());
        }

        let mut teams = self.teams.write().await;

        for entry in std::fs::read_dir(teams_dir)? {
            let entry = entry?;
            let path = entry.path();

            if path.extension().map(|e| e == "json").unwrap_or(false) {
                if let Ok(content) = std::fs::read_to_string(&path) {
                    if let Ok(team) = serde_json::from_str::<Team>(&content) {
                        teams.insert(team.id.clone(), team);
                    }
                }
            }
        }

        Ok(())
    }

    /// 加载自定义Agent定义。
    ///
    /// 扫描 `agents` 下的Markdown定义；缺少目录时创建目录，单个定义解析失败仅记录警告并继续。
    async fn load_custom_agents(&self) -> Result<(), TeamManagerError> {
        if !self.agents_dir.exists() {
            std::fs::create_dir_all(&self.agents_dir)?;
            return Ok(());
        }

        // 从 .md 文件加载自定义Agent定义
        use crate::definition::{
            AgentDefinitionParseOptions, AgentDefinitionSource,
            parse_agent_definition_from_markdown,
        };

        let entries = std::fs::read_dir(&self.agents_dir)?;
        for entry in entries {
            let entry = entry?;
            let path = entry.path();

            if path.extension().map(|e| e == "md").unwrap_or(false) {
                if let Ok(content) = std::fs::read_to_string(&path) {
                    let result = parse_agent_definition_from_markdown(
                        &path,
                        self.agents_dir.to_string_lossy().to_string(),
                        AgentDefinitionSource::ProjectSettings,
                        &content,
                        AgentDefinitionParseOptions::default(),
                    );

                    match result {
                        Ok(Some(definition)) => {
                            // 将Agent定义转换为AgentConfig
                            let _agent_config = AgentConfig {
                                name: definition.agent_type.clone(),
                                agent_type: AgentType::Custom,
                                system_prompt: Some(definition.system_prompt.clone()),
                                tools: definition.tools.clone().unwrap_or_default(),
                                permission_mode: PermissionMode::ConfirmDestructive,
                                model: definition.model.clone(),
                                temperature: None,
                                disabled: false,
                            };

                            tracing::info!(
                                "Loaded custom agent '{}' from {}",
                                definition.agent_type,
                                path.display()
                            );
                            // 可以存储到某个全局Agent注册表中
                        }
                        Ok(None) => {
                            tracing::debug!(
                                "Skipped agent definition in {} (missing required fields)",
                                path.display()
                            );
                        }
                        Err(parse_failure) => {
                            tracing::warn!(
                                "Failed to parse agent definition in {}: {:?}",
                                path.display(),
                                parse_failure.kind
                            );
                        }
                    }
                }
            }
        }

        Ok(())
    }
}

// ============================================================================
// 任务管理器
// ============================================================================

/// 任务ID。
///
/// 使用字符串以便事件、注册表和外部API共享同一标识。
pub type TaskId = String;

/// 任务状态。
///
/// 状态通常沿着 Pending → Running → Completed/Failed/Cancelled 流转；重试会回到 Pending。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskState {
    /// 等待执行
    Pending,
    /// 正在执行
    Running,
    /// 已完成
    Completed,
    /// 失败
    Failed,
    /// 已取消
    Cancelled,
}

/// 任务优先级。
///
/// 枚举按优先级从低到高排序，可用于调度队列的比较。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum TaskPriority {
    /// 低优先级
    Low,
    /// 普通优先级
    Normal,
    /// 高优先级
    High,
    /// 关键任务优先级
    Critical,
}

/// 任务信息。
///
/// 保存任务生命周期、层级关系、进度、重试次数以及最终结果或错误。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskInfo {
    /// 任务ID
    pub id: TaskId,
    /// 任务名称
    pub name: String,
    /// 任务描述
    pub description: String,
    /// 任务状态
    pub state: TaskState,
    /// 任务优先级
    pub priority: TaskPriority,
    /// 创建时间
    pub created_at: chrono::DateTime<chrono::Utc>,
    /// 开始时间
    pub started_at: Option<chrono::DateTime<chrono::Utc>>,
    /// 完成时间
    pub completed_at: Option<chrono::DateTime<chrono::Utc>>,
    /// 执行结果
    pub result: Option<TaskResult>,
    /// 错误信息
    pub error: Option<String>,
    /// 父任务ID（用于任务层次）
    pub parent_id: Option<TaskId>,
    /// 子任务ID列表
    pub children: Vec<TaskId>,
    /// 进度百分比 (0-100)
    pub progress: u8,
    /// 重试次数
    pub retry_count: u8,
    /// 最大重试次数
    pub max_retries: u8,
}

/// 任务执行结果。
///
/// 除业务结果外记录耗时、token用量和估算成本，供展示或计量使用。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskResult {
    /// 结果数据
    pub data: serde_json::Value,
    /// 执行时长（秒）
    pub duration_secs: u64,
    /// 使用的token数
    pub tokens_used: Option<u64>,
    /// 估算成本
    pub cost: Option<f64>,
}

/// 任务管理器。
///
/// 维护任务注册表、执行并发上限并通过事件通道广播状态变化。
pub struct TaskManager {
    /// 任务注册表
    tasks: RwLock<HashMap<TaskId, TaskInfo>>,
    /// 任务状态变更事件发送器
    event_tx: mpsc::Sender<TaskEvent>,
    /// 最大并发任务数
    max_concurrent: usize,
}

/// 任务事件。
///
/// 发送给订阅者以反映创建、启动、进度、完成、失败和取消等生命周期变化。
#[derive(Debug, Clone)]
pub enum TaskEvent {
    /// 任务创建
    Created(TaskId),
    /// 任务开始
    Started(TaskId),
    /// 任务进度更新
    Progress(TaskId, u8),
    /// 任务完成
    Completed(TaskId, TaskResult),
    /// 任务失败
    Failed(TaskId, String),
    /// 任务取消
    Cancelled(TaskId),
}

impl TaskManager {
    /// 创建新的Task Manager。
    ///
    /// `max_concurrent` 至少为 1，`event_tx` 用于广播任务生命周期事件。
    pub fn new(max_concurrent: usize, event_tx: mpsc::Sender<TaskEvent>) -> Self {
        Self {
            tasks: RwLock::new(HashMap::new()),
            event_tx,
            max_concurrent: max_concurrent.max(1),
        }
    }

    pub fn default_manager() -> (Self, mpsc::Receiver<TaskEvent>) {
        let (tx, rx) = mpsc::channel(100);
        (Self::new(10, tx), rx)
    }

    pub async fn create_task(
        &self,
        name: String,
        description: String,
        priority: TaskPriority,
    ) -> Result<TaskId, TaskManagerError> {
        let task_id = Uuid::new_v4().to_string();

        let task = TaskInfo {
            id: task_id.clone(),
            name,
            description,
            state: TaskState::Pending,
            priority,
            created_at: chrono::Utc::now(),
            started_at: None,
            completed_at: None,
            result: None,
            error: None,
            parent_id: None,
            children: Vec::new(),
            progress: 0,
            retry_count: 0,
            max_retries: 3,
        };

        self.tasks.write().await.insert(task_id.clone(), task);

        self.event_tx
            .send(TaskEvent::Created(task_id.clone()))
            .await
            .ok();

        Ok(task_id)
    }

    pub async fn create_subtask(
        &self,
        parent_id: &TaskId,
        name: String,
        description: String,
        priority: TaskPriority,
    ) -> Result<TaskId, TaskManagerError> {
        let mut tasks = self.tasks.write().await;
        if !tasks.contains_key(parent_id) {
            return Err(TaskManagerError::TaskNotFound(parent_id.clone()));
        }
        let task_id = Uuid::new_v4().to_string();
        let task = TaskInfo {
            id: task_id.clone(),
            name,
            description,
            state: TaskState::Pending,
            priority,
            created_at: chrono::Utc::now(),
            started_at: None,
            completed_at: None,
            result: None,
            error: None,
            parent_id: Some(parent_id.clone()),
            children: Vec::new(),
            progress: 0,
            retry_count: 0,
            max_retries: 3,
        };
        tasks.insert(task_id.clone(), task);
        tasks
            .get_mut(parent_id)
            .ok_or_else(|| TaskManagerError::TaskNotFound(parent_id.clone()))?
            .children
            .push(task_id.clone());
        drop(tasks);
        let _ = self
            .event_tx
            .send(TaskEvent::Created(task_id.clone()))
            .await;

        Ok(task_id)
    }

    pub async fn start_task(&self, task_id: &TaskId) -> Result<(), TaskManagerError> {
        let mut tasks = self.tasks.write().await;
        let state = tasks
            .get(task_id)
            .map(|task| task.state.clone())
            .ok_or_else(|| TaskManagerError::TaskNotFound(task_id.clone()))?;
        if state == TaskState::Running {
            return Err(TaskManagerError::AlreadyRunning(task_id.clone()));
        }
        if state != TaskState::Pending {
            return Err(TaskManagerError::InvalidState(format!(
                "cannot start task {task_id} from {state:?}"
            )));
        }
        let running = tasks
            .values()
            .filter(|task| task.state == TaskState::Running)
            .count();
        if running >= self.max_concurrent {
            return Err(TaskManagerError::ConcurrencyLimitExceeded {
                limit: self.max_concurrent,
            });
        }
        let task = tasks
            .get_mut(task_id)
            .ok_or_else(|| TaskManagerError::TaskNotFound(task_id.clone()))?;
        task.state = TaskState::Running;
        task.started_at = Some(chrono::Utc::now());
        drop(tasks);
        let _ = self
            .event_tx
            .send(TaskEvent::Started(task_id.clone()))
            .await;

        Ok(())
    }

    /// 更新任务进度。
    ///
    /// 进度会限制在0到100，并发布实际写入值；未知任务返回 `TaskNotFound`。
    pub async fn update_progress(
        &self,
        task_id: &TaskId,
        progress: u8,
    ) -> Result<(), TaskManagerError> {
        let mut tasks = self.tasks.write().await;
        let task = tasks
            .get_mut(task_id)
            .ok_or_else(|| TaskManagerError::TaskNotFound(task_id.clone()))?;

        task.progress = progress.min(100);
        let actual_progress = task.progress;
        drop(tasks);
        let _ = self
            .event_tx
            .send(TaskEvent::Progress(task_id.clone(), actual_progress))
            .await;

        Ok(())
    }

    /// 完成任务。
    ///
    /// 写入结果、完成时间并将进度设为100；未知任务返回 `TaskNotFound`。
    pub async fn complete_task(
        &self,
        task_id: &TaskId,
        result: TaskResult,
    ) -> Result<(), TaskManagerError> {
        let mut tasks = self.tasks.write().await;
        let task = tasks
            .get_mut(task_id)
            .ok_or_else(|| TaskManagerError::TaskNotFound(task_id.clone()))?;
        if task.state != TaskState::Running {
            return Err(TaskManagerError::InvalidState(format!(
                "cannot complete task {task_id} from {:?}",
                task.state
            )));
        }
        task.state = TaskState::Completed;
        task.completed_at = Some(chrono::Utc::now());
        task.result = Some(result.clone());
        task.progress = 100;

        drop(tasks);
        let _ = self
            .event_tx
            .send(TaskEvent::Completed(task_id.clone(), result))
            .await;

        Ok(())
    }

    /// 任务失败。
    ///
    /// 记录错误和完成时间并发布失败事件；未知任务返回 `TaskNotFound`。
    pub async fn fail_task(&self, task_id: &TaskId, error: String) -> Result<(), TaskManagerError> {
        let mut tasks = self.tasks.write().await;
        let task = tasks
            .get_mut(task_id)
            .ok_or_else(|| TaskManagerError::TaskNotFound(task_id.clone()))?;
        if task.state != TaskState::Running {
            return Err(TaskManagerError::InvalidState(format!(
                "cannot fail task {task_id} from {:?}",
                task.state
            )));
        }
        task.state = TaskState::Failed;
        task.completed_at = Some(chrono::Utc::now());
        task.error = Some(error.clone());

        drop(tasks);
        let _ = self
            .event_tx
            .send(TaskEvent::Failed(task_id.clone(), error))
            .await;

        Ok(())
    }

    /// 取消任务。
    ///
    /// 将任务标记为 `Cancelled` 并记录完成时间；未知任务返回 `TaskNotFound`。
    pub async fn cancel_task(&self, task_id: &TaskId) -> Result<(), TaskManagerError> {
        let mut tasks = self.tasks.write().await;
        let task = tasks
            .get_mut(task_id)
            .ok_or_else(|| TaskManagerError::TaskNotFound(task_id.clone()))?;
        if matches!(
            task.state,
            TaskState::Completed | TaskState::Failed | TaskState::Cancelled
        ) {
            return Err(TaskManagerError::InvalidState(format!(
                "cannot cancel task {task_id} from {:?}",
                task.state
            )));
        }
        task.state = TaskState::Cancelled;
        task.completed_at = Some(chrono::Utc::now());

        drop(tasks);
        let _ = self
            .event_tx
            .send(TaskEvent::Cancelled(task_id.clone()))
            .await;

        Ok(())
    }

    /// 获取任务信息。
    ///
    /// 返回任务快照；找不到指定ID时返回 `None`。
    pub async fn get_task(&self, task_id: &TaskId) -> Option<TaskInfo> {
        self.tasks.read().await.get(task_id).cloned()
    }

    /// 列出所有任务。
    ///
    /// 返回注册表快照，不保证任务顺序。
    pub async fn list_tasks(&self) -> Vec<TaskInfo> {
        self.tasks.read().await.values().cloned().collect()
    }

    /// 列出指定状态的任务。
    ///
    /// 按 `TaskState` 过滤并返回匹配任务快照。
    pub async fn list_tasks_by_state(&self, state: TaskState) -> Vec<TaskInfo> {
        self.tasks
            .read()
            .await
            .values()
            .filter(|t| t.state == state)
            .cloned()
            .collect()
    }

    /// 重试失败的任务。
    ///
    /// 超过最大重试次数返回 `MaxRetriesExceeded`；否则清除本轮执行数据并回到 `Pending`。
    pub async fn retry_task(&self, task_id: &TaskId) -> Result<(), TaskManagerError> {
        let mut tasks = self.tasks.write().await;
        let task = tasks
            .get_mut(task_id)
            .ok_or_else(|| TaskManagerError::TaskNotFound(task_id.clone()))?;
        if task.state != TaskState::Failed {
            return Err(TaskManagerError::InvalidState(format!(
                "cannot retry task {task_id} from {:?}",
                task.state
            )));
        }
        if task.retry_count >= task.max_retries {
            return Err(TaskManagerError::MaxRetriesExceeded(task_id.clone()));
        }

        task.state = TaskState::Pending;
        task.retry_count += 1;
        task.error = None;
        task.started_at = None;
        task.completed_at = None;
        task.progress = 0;

        Ok(())
    }

    /// 清理已完成的任务。
    ///
    /// 移除已完成、失败或取消的任务，并返回实际清理数量。
    pub async fn cleanup_completed(&self) -> usize {
        let mut tasks = self.tasks.write().await;
        let initial_count = tasks.len();

        tasks.retain(|_, task| {
            task.state != TaskState::Completed
                && task.state != TaskState::Failed
                && task.state != TaskState::Cancelled
        });

        initial_count - tasks.len()
    }
}

// ============================================================================
// 错误定义
// ============================================================================

/// Team Manager错误。
///
/// 覆盖团队不存在、Agent不存在以及持久化过程中的IO和JSON序列化失败。
///
/// 错误码占用 poem-agent Team Manager 子范围 0xP000C101–0xP000C104，
/// 与主 `AgentError`（0xP000C001–C008）区分；`error_code()` 返回稳定字符串。
#[derive(Debug, thiserror::Error)]
pub enum TeamManagerError {
    #[error("[0xP000C101] Team not found: {0}")]
    TeamNotFound(String),

    #[error("[0xP000C102] Agent not found: {0}")]
    AgentNotFound(String),

    #[error("[0xP000C103] IO error: {0}")]
    IoError(#[from] std::io::Error),

    #[error("[0xP000C104] Serialization error: {0}")]
    SerializationError(#[from] serde_json::Error),
}

impl TeamManagerError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::TeamNotFound(_) => "0xP000C101",
            Self::AgentNotFound(_) => "0xP000C102",
            Self::IoError(_) => "0xP000C103",
            Self::SerializationError(_) => "0xP000C104",
        }
    }
}

/// 任务管理器错误。
///
/// 区分任务不存在、重试耗尽和非法状态等生命周期错误。
///
/// 错误码占用 poem-agent Task Manager 子范围 0xP000C111–0xP000C114；
/// `error_code()` 返回稳定字符串。
#[derive(Debug, thiserror::Error)]
pub enum TaskManagerError {
    #[error("[0xP000C111] Task not found: {0}")]
    TaskNotFound(String),

    #[error("[0xP000C112] Max retries exceeded: {0}")]
    MaxRetriesExceeded(String),

    #[error("[0xP000C113] Task already running: {0}")]
    AlreadyRunning(String),

    #[error("[0xP000C114] Invalid task state: {0}")]
    InvalidState(String),

    #[error("[0xP000C115] Task concurrency limit reached: {limit}")]
    ConcurrencyLimitExceeded { limit: usize },
}

impl TaskManagerError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::TaskNotFound(_) => "0xP000C111",
            Self::MaxRetriesExceeded(_) => "0xP000C112",
            Self::AlreadyRunning(_) => "0xP000C113",
            Self::InvalidState(_) => "0xP000C114",
            Self::ConcurrencyLimitExceeded { .. } => "0xP000C115",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_team_manager() {
        let storage_path = std::env::temp_dir().join(format!(
            "poem-agent-team-manager-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let manager = TeamManager::new(storage_path.clone());

        // 创建团队
        let team = manager
            .create_team(
                "Test Team".to_string(),
                "A test team".to_string(),
                "claude-sonnet-4".to_string(),
            )
            .await
            .unwrap();

        assert_eq!(team.name, "Test Team");
        assert!(team.members.is_empty());

        // 添加Agent
        let agent = AgentConfig {
            name: "explorer".to_string(),
            agent_type: AgentType::CodeExplorer,
            system_prompt: None,
            tools: vec!["Read".to_string(), "Glob".to_string()],
            permission_mode: PermissionMode::FullAutonomy,
            model: None,
            temperature: None,
            disabled: false,
        };

        manager.add_agent_to_team(&team.id, agent).await.unwrap();

        let updated_team = manager.get_team(&team.id).await.unwrap();
        assert_eq!(updated_team.members.len(), 1);

        let _ = std::fs::remove_dir_all(storage_path);
    }

    #[tokio::test]
    async fn test_task_manager() {
        let (manager, mut rx) = TaskManager::default_manager();

        // 创建任务
        let task_id = manager
            .create_task(
                "Test Task".to_string(),
                "A test task".to_string(),
                TaskPriority::Normal,
            )
            .await
            .unwrap();

        // 检查创建事件
        if let Some(TaskEvent::Created(id)) = rx.recv().await {
            assert_eq!(id, task_id);
        }

        // 开始任务
        manager.start_task(&task_id).await.unwrap();

        let task = manager.get_task(&task_id).await.unwrap();
        assert_eq!(task.state, TaskState::Running);

        // 完成任务
        let result = TaskResult {
            data: serde_json::json!({"output": "success"}),
            duration_secs: 10,
            tokens_used: Some(1000),
            cost: Some(0.01),
        };

        manager.complete_task(&task_id, result).await.unwrap();

        let task = manager.get_task(&task_id).await.unwrap();
        assert_eq!(task.state, TaskState::Completed);
        assert!(task.result.is_some());
    }

    #[tokio::test]
    async fn task_manager_enforces_concurrency_and_lifecycle_atomically() {
        let (tx, _rx) = mpsc::channel(20);
        let manager = TaskManager::new(1, tx);
        let first = manager
            .create_task("first".into(), "first".into(), TaskPriority::Normal)
            .await
            .unwrap();
        let second = manager
            .create_task("second".into(), "second".into(), TaskPriority::Normal)
            .await
            .unwrap();

        manager.start_task(&first).await.unwrap();
        assert!(matches!(
            manager.start_task(&second).await,
            Err(TaskManagerError::ConcurrencyLimitExceeded { limit: 1 })
        ));
        assert!(matches!(
            manager.retry_task(&first).await,
            Err(TaskManagerError::InvalidState(_))
        ));
        manager.fail_task(&first, "retryable".into()).await.unwrap();
        manager.retry_task(&first).await.unwrap();
        manager.start_task(&second).await.unwrap();
        assert!(matches!(
            manager.start_task(&second).await,
            Err(TaskManagerError::AlreadyRunning(_))
        ));
        manager.cancel_task(&second).await.unwrap();
        assert!(matches!(
            manager.cancel_task(&second).await,
            Err(TaskManagerError::InvalidState(_))
        ));
    }

    #[tokio::test]
    async fn subtask_creation_rejects_missing_parent_without_leaving_orphan() {
        let (manager, _rx) = TaskManager::default_manager();
        let error = manager
            .create_subtask(
                &"missing".to_string(),
                "child".into(),
                "child".into(),
                TaskPriority::Normal,
            )
            .await
            .unwrap_err();
        assert!(matches!(error, TaskManagerError::TaskNotFound(_)));
        assert!(manager.list_tasks().await.is_empty());
    }
}
