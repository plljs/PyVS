//! Subagent Manager 实现。
//!
//! 学习 OpenDev 的 subagent manager，提供完整的 subagent 注册和生命周期管理。

use crate::subagents::spec::*;
use crate::subagents::task_manager::TaskManager;
use std::collections::HashMap;
use std::sync::Arc;

/// Subagent Manager。
///
/// 负责：
/// - SubAgentSpec 注册和管理
/// - 内置 subagent 类型加载
/// - 自定义 subagent 发现
/// - 任务执行（通过 TaskManager）
pub struct SubagentManager {
    /// Subagent 规范注册表。
    specs: HashMap<String, SubAgentSpec>,
    /// Task Manager。
    task_manager: Arc<TaskManager>,
}

impl SubagentManager {
    /// 创建空的管理器。
    pub fn new() -> Self {
        Self {
            specs: HashMap::new(),
            task_manager: Arc::new(TaskManager::default_concurrent()),
        }
    }

    /// 创建带内置 subagent 的管理器。
    pub fn with_builtins(system_prompts: &HashMap<String, String>) -> Self {
        let mut mgr = Self::new();

        // 注册内置 subagent：只有提供了对应系统提示词的类型才会进入注册表。
        if let Some(prompt) = system_prompts.get("Explore") {
            mgr.register(code_explorer_spec(prompt));
        }
        if let Some(prompt) = system_prompts.get("Planner") {
            mgr.register(planner_spec(prompt));
        }
        if let Some(prompt) = system_prompts.get("General") {
            mgr.register(general_spec(prompt));
        }
        if let Some(prompt) = system_prompts.get("Build") {
            mgr.register(build_spec(prompt));
        }
        if let Some(prompt) = system_prompts.get("Verification") {
            mgr.register(verification_spec(prompt));
        }
        if let Some(prompt) = system_prompts.get("ProjectInit") {
            mgr.register(project_init_spec(prompt));
        }

        mgr
    }

    /// 创建带内置和自定义 subagent 的管理器。
    ///
    /// 优先级：全局 ~/.poem/agents/ < 项目 .poem/agents/
    pub fn with_builtins_and_custom(
        system_prompts: &HashMap<String, String>,
        working_dir: &std::path::Path,
    ) -> Self {
        let mut mgr = Self::with_builtins(system_prompts);

        // 加载自定义 subagent（项目优先级更高）：后加载的同名定义覆盖全局定义。
        mgr.load_custom_agents(working_dir);

        mgr
    }

    /// 加载自定义 subagent 定义。
    fn load_custom_agents(&mut self, working_dir: &std::path::Path) {
        // 1. 全局 agents 目录：作为所有项目共享的默认定义来源。
        let global_agents_dir = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .map(|home| std::path::PathBuf::from(home).join(".poem").join("agents"))
            .unwrap_or_else(|_| std::path::PathBuf::from(".poem/agents"));

        self.load_agents_from_dir(&global_agents_dir);

        // 2. 项目 agents 目录（优先级更高）：项目定义可覆盖同名全局定义。
        let project_agents_dir = working_dir.join(".poem").join("agents");
        self.load_agents_from_dir(&project_agents_dir);
    }

    /// 从目录加载 subagent 定义。
    fn load_agents_from_dir(&mut self, dir: &std::path::Path) {
        if !dir.exists() {
            return;
        }

        // 遍历目录中的 .md 和 .json 文件；无法读取或解析的条目会被跳过。
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.filter_map(Result::ok) {
                let path = entry.path();
                let ext = path.extension().and_then(|e| e.to_str());

                if ext == Some("md") {
                    if let Ok(content) = std::fs::read_to_string(&path) {
                        let result = crate::definition::parse_agent_definition_from_markdown(
                            &path,
                            path.parent()
                                .map(|p| p.to_string_lossy().to_string())
                                .unwrap_or_default(),
                            crate::definition::AgentDefinitionSource::ProjectSettings,
                            &content,
                            crate::definition::AgentDefinitionParseOptions::default(),
                        );
                        if let Ok(Some(spec)) = result {
                            self.register(SubAgentSpec::from_definition(spec));
                        }
                    }
                } else if ext == Some("json") {
                    if let Ok(content) = std::fs::read_to_string(&path) {
                        let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("agent");
                        let result = crate::definition::parse_agent_definition_from_json(
                            name,
                            &serde_json::from_str(&content).unwrap_or(serde_json::Value::Null),
                            crate::definition::AgentDefinitionSource::ProjectSettings,
                            crate::definition::AgentDefinitionParseOptions::default(),
                        );
                        if let Some(spec) = result {
                            self.register(SubAgentSpec::from_definition(spec));
                        }
                    }
                }
            }
        }
    }

    /// 注册 subagent 规范。
    pub fn register(&mut self, spec: SubAgentSpec) {
        self.specs.insert(spec.name.clone(), spec); // 同名注册会覆盖旧规范，便于项目配置覆盖内置定义。
    }

    /// 获取 subagent 规范。
    pub fn get(&self, name: &str) -> Option<&SubAgentSpec> {
        self.specs.get(name)
    }

    /// 检查 subagent 是否存在。
    pub fn has(&self, name: &str) -> bool {
        self.specs.contains_key(name)
    }

    /// 获取所有 subagent 名称。
    pub fn names(&self) -> Vec<String> {
        self.specs.keys().cloned().collect() // 名称来自当前注册表，顺序由 HashMap 决定。
    }

    /// 获取所有可见的 subagent（非 hidden）。
    pub fn visible_names(&self) -> Vec<String> {
        self.specs
            .iter()
            .filter(|(_, spec)| !spec.hidden && !spec.disable)
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// 获取 Task Manager。
    pub fn task_manager(&self) -> Arc<TaskManager> {
        Arc::clone(&self.task_manager)
    }

    /// 检查是否可以启动新任务。
    pub fn can_spawn(&self) -> bool {
        self.task_manager.can_accept()
    }

    /// 获取运行中的任务数。
    pub fn running_count(&self) -> usize {
        self.task_manager.running_count()
    }

    /// 移除 subagent 规范。
    pub fn remove(&mut self, name: &str) -> Option<SubAgentSpec> {
        self.specs.remove(name)
    }

    /// 清空所有规范。
    pub fn clear(&mut self) {
        self.specs.clear();
    }

    /// 规范数量。
    pub fn len(&self) -> usize {
        self.specs.len()
    }

    /// 检查是否为空。
    pub fn is_empty(&self) -> bool {
        self.specs.is_empty()
    }
}

impl Default for SubagentManager {
    fn default() -> Self {
        Self::new()
    }
}

impl SubAgentSpec {
    /// 从 AgentDefinition 转换。
    pub fn from_definition(def: crate::definition::AgentDefinition) -> Self {
        // 从定义对象复制运行时字段，并为缺省选项填充 subagent 安全默认值。
        Self {
            name: def.agent_type,
            description: def.when_to_use.clone(),
            system_prompt: def.system_prompt.clone(),
            tools: def.tools.unwrap_or_default(),
            model: def.model,
            max_steps: def.max_turns.map(|t| t as u32),
            hidden: false,
            temperature: None,
            mode: AgentMode::Subagent,
            permission: HashMap::new(),
            disable: false,
            permission_mode: AgentPermissionMode::Inherit,
            isolation: if def.isolation.as_deref() == Some("worktree") {
                IsolationMode::Worktree
            } else {
                IsolationMode::None
            },
            background: def.background.unwrap_or(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manager_new() {
        let mgr = SubagentManager::new();
        assert!(mgr.is_empty());
    }

    #[test]
    fn manager_register_and_get() {
        let mut mgr = SubagentManager::new();
        let spec = SubAgentSpec::new("Test", "Test agent", "test prompt");
        mgr.register(spec);

        assert!(mgr.has("Test"));
        assert_eq!(mgr.len(), 1);

        let got = mgr.get("Test").unwrap();
        assert_eq!(got.name, "Test");
    }

    #[test]
    fn manager_with_builtins() {
        let prompts: HashMap<String, String> = [
            ("Explore".to_string(), "Explore system prompt".to_string()),
            ("Planner".to_string(), "Planner system prompt".to_string()),
            ("General".to_string(), "General system prompt".to_string()),
        ]
        .into_iter()
        .collect();

        let mgr = SubagentManager::with_builtins(&prompts);
        assert!(mgr.has("Explore"));
        assert!(mgr.has("Planner"));
        assert!(mgr.has("General"));
    }

    #[test]
    fn manager_visible_names() {
        let mut mgr = SubagentManager::new();

        let visible = SubAgentSpec::new("Visible", "Visible agent", "prompt");
        let hidden = SubAgentSpec::new("Hidden", "Hidden agent", "prompt").with_hidden(true);

        mgr.register(visible);
        mgr.register(hidden);

        let names = mgr.visible_names();
        assert_eq!(names.len(), 1);
        assert!(names.contains(&"Visible".to_string()));
    }

    #[test]
    fn manager_remove() {
        let mut mgr = SubagentManager::new();
        mgr.register(SubAgentSpec::new("Test", "Test", "prompt"));

        let removed = mgr.remove("Test");
        assert!(removed.is_some());
        assert!(mgr.is_empty());
    }

    #[test]
    fn spec_from_definition() {
        let def = crate::definition::AgentDefinition {
            agent_type: "CustomAgent".to_string(),
            when_to_use: "Custom agent for specific tasks".to_string(),
            tools: Some(vec!["Read".to_string(), "Write".to_string()]),
            disallowed_tools: Some(vec!["Bash".to_string()]),
            skills: vec!["custom_skill".to_string()],
            mcp_servers: vec![serde_json::json!({"name": "custom_mcp"})],
            required_mcp_servers: vec!["required_mcp".to_string()],
            hooks: None,
            source: crate::definition::AgentDefinitionSource::BuiltIn,
            filename: None,
            base_dir: None,
            color: None,
            model: Some("claude-sonnet-4".to_string()),
            effort: Some(crate::definition::AgentEffort::Level("high".to_string())),
            permission_mode: None,
            max_turns: Some(10),
            background: Some(false),
            memory: None,
            isolation: Some("worktree".to_string()),
            initial_prompt: None,
            system_prompt: "Custom system prompt".to_string(),
            plugin: None,
        };

        let spec = SubAgentSpec::from_definition(def);
        assert_eq!(spec.name, "CustomAgent");
        assert_eq!(spec.tools, vec!["Read", "Write"]);
        assert_eq!(spec.model, Some("claude-sonnet-4".to_string()));
        assert_eq!(spec.max_steps, Some(10));
        assert_eq!(spec.isolation, IsolationMode::Worktree);
    }
}
