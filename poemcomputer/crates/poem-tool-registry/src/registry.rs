//! 工具注册表实现。

use crate::error::{RegistryError, RegistryResult};
use crate::primitives::*;
use semver::Version;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

/// 用于管理工具定义和实例的工具注册表。
#[derive(Debug)]
pub struct ToolRegistry {
    /// 已注册的工具实例（按 ID 索引）。
    tools: Arc<RwLock<HashMap<ToolId, Vec<ToolInstance>>>>,
    /// 活跃工具版本（tool_id -> version）。
    active: Arc<RwLock<HashMap<ToolId, Version>>>,
}

impl ToolRegistry {
    /// 创建新的工具注册表。
    pub fn new() -> Self {
        Self {
            tools: Arc::new(RwLock::new(HashMap::new())),
            active: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// 注册工具实例。
    pub async fn register(&self, instance: ToolInstance) -> RegistryResult<()> {
        let mut tools = self.tools.write().await;
        let tool_id = instance.def.id.clone();

        // Check if version already exists
        let instances = tools.entry(tool_id.clone()).or_default();
        if instances
            .iter()
            .any(|i| i.def.version == instance.def.version)
        {
            return Err(RegistryError::VersionExists(
                tool_id.as_str().to_string(),
                instance.def.version.to_string(),
            ));
        }

        instances.push(instance);

        // Set as active if first version
        let mut active = self.active.write().await;
        if !active.contains_key(&tool_id) {
            let Some(version) = instances
                .last()
                .map(|instance| instance.def.version.clone())
            else {
                return Err(RegistryError::ToolNotFound(tool_id.as_str().to_string()));
            };
            active.insert(tool_id.clone(), version);
        }

        Ok(())
    }

    /// 注销工具版本。
    pub async fn unregister(&self, tool_id: &ToolId, version: &Version) -> RegistryResult<()> {
        let mut tools = self.tools.write().await;

        if let Some(instances) = tools.get_mut(tool_id) {
            let before = instances.len();
            instances.retain(|i| &i.def.version != version);

            if instances.len() == before {
                return Err(RegistryError::VersionNotFound(
                    tool_id.as_str().to_string(),
                    version.to_string(),
                ));
            }

            // Update active version if needed
            let mut active = self.active.write().await;
            if active.get(tool_id) == Some(version) {
                if let Some(first) = instances.first() {
                    active.insert(tool_id.clone(), first.def.version.clone());
                } else {
                    active.remove(tool_id);
                }
            }

            // Remove entry if no instances left
            if instances.is_empty() {
                tools.remove(tool_id);
            }

            Ok(())
        } else {
            Err(RegistryError::ToolNotFound(tool_id.as_str().to_string()))
        }
    }

    /// 根据 ID 和版本获取工具实例。
    pub async fn get(
        &self,
        tool_id: &ToolId,
        version: Option<&Version>,
    ) -> RegistryResult<ToolInstance> {
        let tools = self.tools.read().await;

        let instances = tools
            .get(tool_id)
            .ok_or_else(|| RegistryError::ToolNotFound(tool_id.as_str().to_string()))?;

        if let Some(v) = version {
            instances
                .iter()
                .find(|i| &i.def.version == v)
                .cloned()
                .ok_or_else(|| {
                    RegistryError::VersionNotFound(tool_id.as_str().to_string(), v.to_string())
                })
        } else {
            // Return active version
            let active = self.active.read().await;
            let active_version = active
                .get(tool_id)
                .ok_or_else(|| RegistryError::NoActiveVersion(tool_id.as_str().to_string()))?;

            instances
                .iter()
                .find(|i| &i.def.version == active_version)
                .cloned()
                .ok_or_else(|| {
                    RegistryError::VersionNotFound(
                        tool_id.as_str().to_string(),
                        active_version.to_string(),
                    )
                })
        }
    }

    /// 设置工具的活跃版本。
    pub async fn set_active(&self, tool_id: &ToolId, version: &Version) -> RegistryResult<()> {
        let tools = self.tools.read().await;

        let instances = tools
            .get(tool_id)
            .ok_or_else(|| RegistryError::ToolNotFound(tool_id.as_str().to_string()))?;

        if !instances.iter().any(|i| &i.def.version == version) {
            return Err(RegistryError::VersionNotFound(
                tool_id.as_str().to_string(),
                version.to_string(),
            ));
        }

        let mut active = self.active.write().await;
        active.insert(tool_id.clone(), version.clone());

        Ok(())
    }

    /// 列出匹配查询的所有工具。
    pub async fn list(&self, query: ToolQuery) -> RegistryResult<Vec<ToolInstance>> {
        let tools = self.tools.read().await;
        let active = self.active.read().await;

        let mut results = Vec::new();

        for (tool_id, instances) in tools.iter() {
            // Get active version instance
            if let Some(active_version) = active.get(tool_id) {
                if let Some(instance) = instances.iter().find(|i| &i.def.version == active_version)
                {
                    if self.matches_query(instance, &query) {
                        results.push(instance.clone());
                    }
                }
            }
        }

        Ok(results)
    }

    /// 检查实例是否匹配查询。
    fn matches_query(&self, instance: &ToolInstance, query: &ToolQuery) -> bool {
        // Check enabled
        if !query.include_disabled && !instance.enabled {
            return false;
        }

        // Check dangerous
        if !query.include_dangerous && instance.def.dangerous {
            return false;
        }

        // Check name
        if let Some(ref name) = query.name {
            if !instance
                .def
                .name
                .to_lowercase()
                .contains(&name.to_lowercase())
            {
                return false;
            }
        }

        // Check category
        if let Some(ref category) = query.category {
            if &instance.def.category != category {
                return false;
            }
        }

        // Check tags
        for tag in &query.tags {
            if !instance.def.tags.contains(tag) {
                return false;
            }
        }

        // Check permissions
        for perm in &query.permissions {
            if !instance.def.permissions.contains(perm) {
                return false;
            }
        }

        true
    }

    /// 列出工具的所有版本。
    pub async fn list_versions(&self, tool_id: &ToolId) -> RegistryResult<Vec<Version>> {
        let tools = self.tools.read().await;

        let instances = tools
            .get(tool_id)
            .ok_or_else(|| RegistryError::ToolNotFound(tool_id.as_str().to_string()))?;

        Ok(instances.iter().map(|i| i.def.version.clone()).collect())
    }

    /// 启用工具。
    pub async fn enable(&self, tool_id: &ToolId, version: &Version) -> RegistryResult<()> {
        let mut tools = self.tools.write().await;

        let instances = tools
            .get_mut(tool_id)
            .ok_or_else(|| RegistryError::ToolNotFound(tool_id.as_str().to_string()))?;

        let instance = instances
            .iter_mut()
            .find(|i| &i.def.version == version)
            .ok_or_else(|| {
                RegistryError::VersionNotFound(tool_id.as_str().to_string(), version.to_string())
            })?;

        instance.enabled = true;
        Ok(())
    }

    /// 禁用工具。
    pub async fn disable(&self, tool_id: &ToolId, version: &Version) -> RegistryResult<()> {
        let mut tools = self.tools.write().await;

        let instances = tools
            .get_mut(tool_id)
            .ok_or_else(|| RegistryError::ToolNotFound(tool_id.as_str().to_string()))?;

        let instance = instances
            .iter_mut()
            .find(|i| &i.def.version == version)
            .ok_or_else(|| {
                RegistryError::VersionNotFound(tool_id.as_str().to_string(), version.to_string())
            })?;

        instance.enabled = false;
        Ok(())
    }

    /// 获取注册表统计信息。
    pub async fn stats(&self) -> RegistryStats {
        let tools = self.tools.read().await;

        let total_tools = tools.len();
        let total_versions: usize = tools.values().map(|v| v.len()).sum();

        RegistryStats {
            total_tools,
            total_versions,
        }
    }
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// 注册表统计信息。
#[derive(Debug, Clone)]
pub struct RegistryStats {
    pub total_tools: usize,
    pub total_versions: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_register_tool() {
        let registry = ToolRegistry::new();

        let tool = ToolDef::new(ToolId::new("fs", "read_file"), "Read File", "1.0.0");

        let instance = ToolInstance::new(tool, "builtin", "fs::read_file");
        registry.register(instance).await.unwrap();

        let stats = registry.stats().await;
        assert_eq!(stats.total_tools, 1);
    }

    #[tokio::test]
    async fn test_get_tool() {
        let registry = ToolRegistry::new();

        let tool = ToolDef::new(ToolId::new("fs", "read_file"), "Read File", "1.0.0");

        let instance = ToolInstance::new(tool, "builtin", "fs::read_file");
        registry.register(instance).await.unwrap();

        let retrieved = registry
            .get(&ToolId::new("fs", "read_file"), None)
            .await
            .unwrap();
        assert_eq!(retrieved.def.name, "Read File");
    }

    #[tokio::test]
    async fn test_list_tools() {
        let registry = ToolRegistry::new();

        let tool1 = ToolDef::new(ToolId::new("fs", "read_file"), "Read File", "1.0.0")
            .with_category("file");

        let tool2 = ToolDef::new(ToolId::new("net", "fetch"), "Fetch URL", "1.0.0")
            .with_category("network");

        registry
            .register(ToolInstance::new(tool1, "builtin", "fs::read_file"))
            .await
            .unwrap();
        registry
            .register(ToolInstance::new(tool2, "builtin", "net::fetch"))
            .await
            .unwrap();

        let query = ToolQuery::new().category("file");
        let tools = registry.list(query).await.unwrap();

        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].def.category, "file");
    }
}
