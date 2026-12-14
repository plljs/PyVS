//! 工具依赖解析器。
//!
//! 使用 semver 约束解析工具依赖。

use crate::error::RegistryResult;
use crate::primitives::*;
use crate::registry::ToolRegistry;
use semver::{Version, VersionReq};
use std::collections::{HashMap, HashSet, VecDeque};

/// 依赖解析结果。
#[derive(Debug, Clone)]
pub struct ResolutionResult {
    /// 已解析的工具版本。
    pub resolved: HashMap<ToolId, Version>,
    /// 未解析的依赖。
    pub unresolved: Vec<UnresolvedDep>,
    /// 解析顺序（拓扑排序）。
    pub order: Vec<ToolId>,
}

/// 未解析的依赖。
#[derive(Debug, Clone)]
pub struct UnresolvedDep {
    pub tool_id: ToolId,
    pub version_req: VersionReq,
    pub required_by: ToolId,
    pub reason: String,
}

/// 工具依赖解析器。
pub struct DependencyResolver {
    registry: ToolRegistry,
}

impl DependencyResolver {
    /// 创建新的依赖解析器。
    pub fn new(registry: ToolRegistry) -> Self {
        Self { registry }
    }

    /// 解析一组工具的依赖。
    pub async fn resolve(&self, tool_ids: &[ToolId]) -> RegistryResult<ResolutionResult> {
        let mut resolved = HashMap::new();
        let mut unresolved = Vec::new();
        let mut order = Vec::new();
        let mut visited = HashSet::new();
        let mut queue: VecDeque<ToolId> = tool_ids.iter().cloned().collect();

        while let Some(tool_id) = queue.pop_front() {
            if visited.contains(&tool_id) {
                continue;
            }
            visited.insert(tool_id.clone());

            // Get the tool instance
            let instance = match self.registry.get(&tool_id, None).await {
                Ok(inst) => inst,
                Err(_) => {
                    unresolved.push(UnresolvedDep {
                        tool_id: tool_id.clone(),
                        version_req: VersionReq::STAR,
                        required_by: ToolId::from_string("root"),
                        reason: "Tool not found in registry".to_string(),
                    });
                    continue;
                }
            };

            resolved.insert(tool_id.clone(), instance.def.version.clone());
            order.push(tool_id.clone());

            // Resolve dependencies
            for dep in &instance.def.dependencies {
                if !visited.contains(&dep.tool_id) {
                    // Check if dependency version satisfies requirement
                    match self.registry.get(&dep.tool_id, None).await {
                        Ok(dep_instance) => {
                            if dep.version_req.matches(&dep_instance.def.version) {
                                queue.push_back(dep.tool_id.clone());
                            } else {
                                unresolved.push(UnresolvedDep {
                                    tool_id: dep.tool_id.clone(),
                                    version_req: dep.version_req.clone(),
                                    required_by: tool_id.clone(),
                                    reason: format!(
                                        "Version {} does not satisfy {}",
                                        dep_instance.def.version, dep.version_req
                                    ),
                                });
                            }
                        }
                        Err(_) => {
                            if !dep.optional {
                                unresolved.push(UnresolvedDep {
                                    tool_id: dep.tool_id.clone(),
                                    version_req: dep.version_req.clone(),
                                    required_by: tool_id.clone(),
                                    reason: "Dependency not found".to_string(),
                                });
                            }
                        }
                    }
                }
            }
        }

        Ok(ResolutionResult {
            resolved,
            unresolved,
            order,
        })
    }

    /// 检查所有依赖是否已满足。
    pub async fn check(&self, tool_id: &ToolId) -> RegistryResult<DependencyCheck> {
        let instance = self.registry.get(tool_id, None).await?;
        let mut missing = Vec::new();
        let mut version_mismatch = Vec::new();

        for dep in &instance.def.dependencies {
            match self.registry.get(&dep.tool_id, None).await {
                Ok(dep_instance) => {
                    if !dep.version_req.matches(&dep_instance.def.version) {
                        version_mismatch.push(DependencyMismatch {
                            dependency: dep.clone(),
                            found_version: dep_instance.def.version.clone(),
                        });
                    }
                }
                Err(_) => {
                    if !dep.optional {
                        missing.push(dep.clone());
                    }
                }
            }
        }

        Ok(DependencyCheck {
            tool_id: tool_id.clone(),
            satisfied: missing.is_empty() && version_mismatch.is_empty(),
            missing,
            version_mismatch,
        })
    }
}

/// 依赖检查结果。
#[derive(Debug, Clone)]
pub struct DependencyCheck {
    pub tool_id: ToolId,
    pub satisfied: bool,
    pub missing: Vec<ToolDependency>,
    pub version_mismatch: Vec<DependencyMismatch>,
}

/// 版本不匹配详情。
#[derive(Debug, Clone)]
pub struct DependencyMismatch {
    pub dependency: ToolDependency,
    pub found_version: Version,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_resolve_simple() {
        let registry = ToolRegistry::new();

        let tool = ToolDef::new(ToolId::new("test", "tool1"), "Tool 1", "1.0.0");
        registry
            .register(ToolInstance::new(tool, "builtin", "handler"))
            .await
            .unwrap();

        let resolver = DependencyResolver::new(registry);
        let result = resolver
            .resolve(&[ToolId::new("test", "tool1")])
            .await
            .unwrap();

        assert_eq!(result.resolved.len(), 1);
        assert!(result.unresolved.is_empty());
    }

    #[tokio::test]
    async fn test_resolve_with_deps() {
        let registry = ToolRegistry::new();

        let dep_tool = ToolDef::new(ToolId::new("test", "dep"), "Dependency", "1.0.0");
        registry
            .register(ToolInstance::new(dep_tool, "builtin", "handler"))
            .await
            .unwrap();

        let main_tool = ToolDef::new(ToolId::new("test", "main"), "Main", "1.0.0")
            .with_dependency(ToolDependency::new(ToolId::new("test", "dep"), ">=1.0.0"));
        registry
            .register(ToolInstance::new(main_tool, "builtin", "handler"))
            .await
            .unwrap();

        let resolver = DependencyResolver::new(registry);
        let result = resolver
            .resolve(&[ToolId::new("test", "main")])
            .await
            .unwrap();

        assert_eq!(result.resolved.len(), 2);
        assert!(result.unresolved.is_empty());
    }
}
