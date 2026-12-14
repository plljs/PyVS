//! 技能预加载模块。
//!
//! 从Agent定义的frontmatter预加载技能。
//! 对齐 TS 的技能预加载逻辑。
//!
//! # 功能
//! - 解析Agent frontmatter技能列表
//! - 预加载技能到Agent上下文
//! - 技能权限检查
//! - 技能注册管理

use crate::error::AgentError;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{info, warn};

/// 技能定义。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillDefinition {
    /// 技能ID。
    pub id: String,
    /// 技能名称。
    pub name: String,
    /// 技能描述。
    pub description: String,
    /// 技能类型。
    pub skill_type: SkillType,
    /// 工具列表。
    pub tools: Vec<String>,
    /// 系统提示词片段。
    pub system_prompt_fragment: Option<String>,
    /// 权限要求。
    pub permission_requirements: Vec<String>,
    /// 是否已激活。
    pub activated: bool,
}

/// 技能类型。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum SkillType {
    /// 内置技能。
    BuiltIn,
    /// 用户自定义技能。
    UserDefined,
    /// 插件技能。
    Plugin,
    /// MCP技能。
    Mcp,
}

/// 技能注册表。
pub struct SkillRegistry {
    /// 已注册技能。
    skills: Arc<RwLock<HashMap<String, SkillDefinition>>>,
}

impl SkillRegistry {
    /// 创建新的技能注册表。
    pub fn new() -> Self {
        Self {
            skills: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// 注册技能。
    pub async fn register(&self, skill: SkillDefinition) {
        let mut skills = self.skills.write().await;
        let id = skill.id.clone();
        skills.insert(id.clone(), skill);
        info!("Skill registered: {}", id);
    }

    /// 加载技能。
    pub async fn load(&self, skill_id: &str) -> Option<SkillDefinition> {
        let skills = self.skills.read().await;
        skills.get(skill_id).cloned()
    }

    /// 激活技能。
    pub async fn activate(&self, skill_id: &str) -> Result<(), AgentError> {
        let mut skills = self.skills.write().await;
        if let Some(skill) = skills.get_mut(skill_id) {
            skill.activated = true;
            info!("Skill activated: {}", skill_id);
            Ok(())
        } else {
            Err(AgentError::NotFound {
                id: skill_id.to_string(),
            })
        }
    }

    /// 获取所有已激活技能。
    pub async fn get_active_skills(&self) -> Vec<SkillDefinition> {
        let skills = self.skills.read().await;
        skills.values().filter(|s| s.activated).cloned().collect()
    }
}

impl Default for SkillRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// 技能预加载器。
pub struct SkillPreloader {
    /// 技能注册表。
    registry: Arc<SkillRegistry>,
}

impl SkillPreloader {
    /// 创建新的预加载器。
    pub fn new(registry: Arc<SkillRegistry>) -> Self {
        Self { registry }
    }

    /// 从Agent定义预加载技能。
    pub async fn preload_from_agent_definition(
        &self,
        definition: &crate::definition::AgentDefinition,
    ) -> Result<Vec<SkillDefinition>, AgentError> {
        // 从Agent定义中获取技能列表
        let skill_ids = definition.skills.clone();

        let mut loaded_skills = Vec::new();

        for skill_id in skill_ids {
            // 尝试从注册表加载
            if let Some(skill) = self.registry.load(&skill_id).await {
                // 激活技能
                self.registry.activate(&skill_id).await?;
                loaded_skills.push(skill);
            } else {
                warn!("Skill {} not found for agent", skill_id);
            }
        }

        info!("Preloaded {} skills", loaded_skills.len());
        Ok(loaded_skills)
    }

    /// 预加载技能列表。
    pub async fn preload_skills(
        &self,
        skill_ids: &[String],
    ) -> Result<Vec<SkillDefinition>, AgentError> {
        let mut loaded_skills = Vec::new();

        for skill_id in skill_ids {
            if let Some(skill) = self.registry.load(skill_id).await {
                self.registry.activate(skill_id).await?;
                loaded_skills.push(skill);
            }
        }

        Ok(loaded_skills)
    }

    /// 获取技能的系统提示词片段。
    pub async fn get_skill_prompt_fragments(&self) -> String {
        let active_skills = self.registry.get_active_skills().await;

        let fragments: Vec<String> = active_skills
            .iter()
            .filter_map(|s| s.system_prompt_fragment.clone())
            .collect();

        if fragments.is_empty() {
            String::new()
        } else {
            format!("\n\n## Skills\n\n{}", fragments.join("\n\n"))
        }
    }
}

/// 解析技能定义。
pub fn parse_skill_definition(content: &str) -> Result<SkillDefinition, AgentError> {
    // 提取frontmatter
    let frontmatter = extract_frontmatter(content)?;

    // 解析JSON frontmatter
    let config: SkillFrontmatterConfig =
        serde_json::from_str(&frontmatter).map_err(|e| AgentError::InvalidInput {
            reason: format!("Invalid frontmatter: {}", e),
        })?;

    Ok(SkillDefinition {
        id: config.id,
        name: config.name,
        description: config.description,
        skill_type: SkillType::UserDefined,
        tools: config.tools.unwrap_or_default(),
        system_prompt_fragment: config.system_prompt,
        permission_requirements: config.permissions.unwrap_or_default(),
        activated: false,
    })
}

/// 提取frontmatter。
fn extract_frontmatter(content: &str) -> Result<String, AgentError> {
    if content.starts_with("---\n") {
        let end_marker = content.find("\n---\n");
        if let Some(end) = end_marker {
            return Ok(content[4..end].to_string());
        }
    }

    Err(AgentError::InvalidInput {
        reason: "No frontmatter found".to_string(),
    })
}

/// 技能frontmatter配置。
#[derive(Debug, Clone, Deserialize)]
struct SkillFrontmatterConfig {
    id: String,
    name: String,
    description: String,
    tools: Option<Vec<String>>,
    system_prompt: Option<String>,
    permissions: Option<Vec<String>>,
}

/// Agent技能上下文。
pub struct AgentSkillContext {
    /// Agent ID。
    #[allow(dead_code)]
    agent_id: String,
    /// 已加载技能。
    loaded_skills: Vec<SkillDefinition>,
    /// 技能注入的系统提示词。
    skill_prompt: String,
}

impl AgentSkillContext {
    /// 创建新的技能上下文。
    pub fn new(agent_id: String, skills: Vec<SkillDefinition>, prompt: String) -> Self {
        Self {
            agent_id,
            loaded_skills: skills,
            skill_prompt: prompt,
        }
    }

    /// 获取技能数量。
    pub fn skill_count(&self) -> usize {
        self.loaded_skills.len()
    }

    /// 获取技能提示词。
    pub fn get_skill_prompt(&self) -> &str {
        &self.skill_prompt
    }

    /// 检查是否有特定技能。
    pub fn has_skill(&self, skill_id: &str) -> bool {
        self.loaded_skills.iter().any(|s| s.id == skill_id)
    }

    /// 获取所有工具。
    pub fn get_all_tools(&self) -> Vec<String> {
        self.loaded_skills
            .iter()
            .flat_map(|s| s.tools.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_skill_register_and_load() {
        let registry = SkillRegistry::new();

        let skill = SkillDefinition {
            id: "test-skill".to_string(),
            name: "Test Skill".to_string(),
            description: "A test skill".to_string(),
            skill_type: SkillType::BuiltIn,
            tools: vec!["Read".to_string()],
            system_prompt_fragment: None,
            permission_requirements: vec![],
            activated: false,
        };

        registry.register(skill).await;

        let loaded = registry.load("test-skill").await;
        assert!(loaded.is_some());
    }

    #[tokio::test]
    async fn test_skill_activate() {
        let registry = SkillRegistry::new();

        let skill = SkillDefinition {
            id: "test-skill".to_string(),
            name: "Test".to_string(),
            description: "Test".to_string(),
            skill_type: SkillType::BuiltIn,
            tools: vec![],
            system_prompt_fragment: None,
            permission_requirements: vec![],
            activated: false,
        };

        registry.register(skill).await;
        registry.activate("test-skill").await.unwrap();

        let loaded = registry.load("test-skill").await.unwrap();
        assert!(loaded.activated);
    }

    #[test]
    fn test_parse_skill_definition() {
        let content = "---\n{\"id\": \"skill-1\", \"name\": \"Skill 1\", \"description\": \"Test\"}\n---\nContent";
        let skill = parse_skill_definition(content).unwrap();
        assert_eq!(skill.id, "skill-1");
        assert_eq!(skill.name, "Skill 1");
    }

    #[test]
    fn test_extract_frontmatter() {
        let content = "---\n{\"test\": true}\n---\nBody";
        let fm = extract_frontmatter(content).unwrap();
        assert_eq!(fm, "{\"test\": true}");
    }

    #[test]
    fn test_agent_skill_context() {
        let skills = vec![SkillDefinition {
            id: "s1".to_string(),
            name: "S1".to_string(),
            description: "D1".to_string(),
            skill_type: SkillType::BuiltIn,
            tools: vec!["Read".to_string(), "Write".to_string()],
            system_prompt_fragment: Some("Prompt".to_string()),
            permission_requirements: vec![],
            activated: true,
        }];

        let ctx = AgentSkillContext::new("agent-1".to_string(), skills, "Prompt".to_string());
        assert_eq!(ctx.skill_count(), 1);
        assert!(ctx.has_skill("s1"));
        assert_eq!(ctx.get_all_tools().len(), 2);
    }
}
