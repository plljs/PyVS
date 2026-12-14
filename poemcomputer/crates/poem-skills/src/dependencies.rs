//! 技能依赖管理。
//!
//! 提供以下功能：
//! - 声明技能间的依赖关系
//! - 解析依赖图
//! - 按正确顺序加载技能
//! - 检测循环依赖

use crate::discovery::Skill;
use crate::error::SkillError;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

/// 技能依赖声明。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDependency {
    /// 拥有此依赖的技能名称。
    pub skill_name: String,
    /// 依赖项名称。
    pub dependency_name: String,
    /// 依赖是否为可选。
    pub optional: bool,
    /// 最低版本要求（如适用）。
    pub min_version: Option<String>,
}

impl SkillDependency {
    /// 创建必需依赖。
    pub fn required(skill_name: impl Into<String>, dependency_name: impl Into<String>) -> Self {
        Self {
            skill_name: skill_name.into(),
            dependency_name: dependency_name.into(),
            optional: false,
            min_version: None,
        }
    }

    /// 创建可选依赖。
    pub fn optional(skill_name: impl Into<String>, dependency_name: impl Into<String>) -> Self {
        Self {
            skill_name: skill_name.into(),
            dependency_name: dependency_name.into(),
            optional: true,
            min_version: None,
        }
    }

    /// 添加版本要求。
    pub fn with_version(mut self, version: impl Into<String>) -> Self {
        self.min_version = Some(version.into());
        self
    }
}

/// 技能依赖图。
#[derive(Debug, Default)]
pub struct DependencyGraph {
    /// 按技能名称索引的所有依赖。
    dependencies: HashMap<String, Vec<SkillDependency>>,
    /// 按技能名称索引的反向依赖（依赖者）。
    dependents: HashMap<String, Vec<String>>,
}

impl DependencyGraph {
    /// 创建新的空依赖图。
    pub fn new() -> Self {
        Self::default()
    }

    /// 向依赖图添加依赖。
    pub fn add(&mut self, dep: SkillDependency) {
        // Add to dependencies
        self.dependencies
            .entry(dep.skill_name.clone())
            .or_default()
            .push(dep.clone());

        // 添加到反向依赖项
        self.dependents
            .entry(dep.dependency_name.clone())
            .or_default()
            .push(dep.skill_name);
    }

    /// 获取技能的所有依赖。
    pub fn get_dependencies(&self, skill_name: &str) -> Vec<&SkillDependency> {
        self.dependencies
            .get(skill_name)
            .map(|deps| deps.iter().collect())
            .unwrap_or_default()
    }

    /// 获取所有依赖者（依赖此技能的技能）。
    pub fn get_dependents(&self, skill_name: &str) -> Vec<&str> {
        self.dependents
            .get(skill_name)
            .map(|deps| deps.iter().map(|s| s.as_str()).collect())
            .unwrap_or_default()
    }

    /// 检查技能是否有任何依赖。
    pub fn has_dependencies(&self, skill_name: &str) -> bool {
        self.dependencies
            .get(skill_name)
            .map(|deps| !deps.is_empty())
            .unwrap_or(false)
    }

    /// 从指定技能开始检测循环依赖。
    pub fn detect_cycle(&self, skill_name: &str) -> Option<Vec<String>> {
        let mut visited = HashSet::new();
        let mut path = Vec::new();
        self.detect_cycle_recursive(skill_name, &mut visited, &mut path)
    }

    fn detect_cycle_recursive(
        &self,
        current: &str,
        visited: &mut HashSet<String>,
        path: &mut Vec<String>,
    ) -> Option<Vec<String>> {
        if visited.contains(current) {
            // Found a cycle
            let cycle_start = path.iter().position(|s| s == current).unwrap_or(0);
            let mut cycle = path[cycle_start..].to_vec();
            cycle.push(current.to_string());
            return Some(cycle);
        }

        visited.insert(current.to_string());
        path.push(current.to_string());

        for dep in self.get_dependencies(current) {
            if let Some(cycle) = self.detect_cycle_recursive(&dep.dependency_name, visited, path) {
                return Some(cycle);
            }
        }

        path.pop();
        None
    }

    /// 获取加载技能的拓扑排序顺序。
    ///
    /// 返回的技能顺序确保依赖在依赖者之前加载。
    /// 如果存在循环依赖则返回错误。
    pub fn topological_sort(&self, skills: &[String]) -> Result<Vec<String>, SkillError> {
        let mut in_degree: BTreeMap<String, usize> = BTreeMap::new();
        let mut graph: BTreeMap<String, Vec<String>> = BTreeMap::new();

        // Initialize in-degree for all skills
        for skill in skills {
            in_degree.entry(skill.clone()).or_insert(0);
            graph.entry(skill.clone()).or_default();

            for dep in self.get_dependencies(skill) {
                if skills.contains(&dep.dependency_name) {
                    graph.entry(dep.dependency_name.clone()).or_default();
                    *in_degree.entry(skill.clone()).or_insert(0) += 1;
                    graph
                        .entry(dep.dependency_name.clone())
                        .or_default()
                        .push(skill.clone());
                }
            }
        }

        // Kahn's algorithm for topological sort
        let mut queue: BTreeSet<String> = BTreeSet::new();
        for (skill, &degree) in &in_degree {
            if degree == 0 {
                queue.insert(skill.clone());
            }
        }

        let mut result = Vec::new();
        while let Some(skill) = queue.pop_first() {
            result.push(skill.clone());

            for dependent in graph.get(&skill).unwrap_or(&Vec::new()) {
                let Some(degree) = in_degree.get_mut(dependent) else {
                    return Err(SkillError::DependencyError {
                        dependency: dependent.clone(),
                        reason: "dependency graph lost a registered node".to_string(),
                    });
                };
                *degree -= 1;
                if *degree == 0 {
                    queue.insert(dependent.clone());
                }
            }
        }

        // Check for cycles
        if result.len() != skills.len() {
            // 找到未处理的技能（循环的一部分）
            for skill in skills {
                if !result.contains(skill) {
                    if let Some(cycle) = self.detect_cycle(skill) {
                        return Err(SkillError::DependencyError {
                            dependency: skill.clone(),
                            reason: format!("Circular dependency detected: {}", cycle.join(" -> ")),
                        });
                    }
                }
            }
        }

        Ok(result)
    }

    /// 获取技能的所有传递依赖。
    pub fn get_all_dependencies(&self, skill_name: &str) -> HashSet<String> {
        let mut all_deps = HashSet::new();
        let mut queue = VecDeque::new();
        queue.push_back(skill_name.to_string());

        while let Some(current) = queue.pop_front() {
            for dep in self.get_dependencies(&current) {
                if !all_deps.contains(&dep.dependency_name) {
                    all_deps.insert(dep.dependency_name.clone());
                    queue.push_back(dep.dependency_name.clone());
                }
            }
        }

        all_deps
    }

    /// 检查所有依赖是否满足。
    pub fn check_satisfied(
        &self,
        skill_name: &str,
        available: &HashSet<&str>,
    ) -> Result<(), SkillError> {
        for dep in self.get_dependencies(skill_name) {
            if !dep.optional && !available.contains(dep.dependency_name.as_str()) {
                return Err(SkillError::DependencyError {
                    dependency: dep.dependency_name.clone(),
                    reason: format!(
                        "Required dependency '{}' for skill '{}' is not available",
                        dep.dependency_name, skill_name
                    ),
                });
            }
        }
        Ok(())
    }

    /// 清空依赖图。
    pub fn clear(&mut self) {
        self.dependencies.clear();
        self.dependents.clear();
    }
}

/// 技能依赖解析器。
pub struct DependencyResolver {
    /// 依赖图。
    graph: DependencyGraph,
    /// 可用技能。
    skills: HashMap<String, Skill>,
}

impl DependencyResolver {
    /// 创建新的依赖解析器。
    pub fn new() -> Self {
        Self {
            graph: DependencyGraph::new(),
            skills: HashMap::new(),
        }
    }

    /// 注册技能及其依赖。
    pub fn register(&mut self, skill: Skill, dependencies: Vec<SkillDependency>) {
        for dep in dependencies {
            self.graph.add(dep);
        }
        self.skills.insert(skill.name.clone(), skill);
    }

    /// 添加无依赖的技能。
    pub fn add_skill(&mut self, skill: Skill) {
        self.skills.insert(skill.name.clone(), skill);
    }

    /// 添加技能间的依赖关系。
    pub fn add_dependency(&mut self, dep: SkillDependency) {
        self.graph.add(dep);
    }

    /// 解析并按加载顺序返回技能。
    pub fn resolve(&self) -> Result<Vec<&Skill>, SkillError> {
        let skill_names: Vec<String> = self.skills.keys().cloned().collect();
        let load_order = self.graph.topological_sort(&skill_names)?;

        Ok(load_order
            .iter()
            .filter_map(|name| self.skills.get(name))
            .collect())
    }

    /// 解析特定技能的依赖。
    pub fn resolve_for(&self, skill_name: &str) -> Result<Vec<&Skill>, SkillError> {
        // 获取所有传递依赖项
        let all_deps = self.graph.get_all_dependencies(skill_name);
        let mut needed: Vec<String> = all_deps.into_iter().collect();
        needed.push(skill_name.to_string());

        // Sort topologically
        let load_order = self.graph.topological_sort(&needed)?;

        Ok(load_order
            .iter()
            .filter_map(|name| self.skills.get(name))
            .collect())
    }

    /// 检查技能是否可加载（所有依赖已满足）。
    pub fn can_load(&self, skill_name: &str) -> Result<(), SkillError> {
        let available: HashSet<&str> = self.skills.keys().map(|s| s.as_str()).collect();
        self.graph.check_satisfied(skill_name, &available)
    }

    /// 获取依赖图。
    pub fn graph(&self) -> &DependencyGraph {
        &self.graph
    }

    /// 按名称获取技能。
    pub fn get(&self, name: &str) -> Option<&Skill> {
        self.skills.get(name)
    }

    /// 获取所有已注册的技能。
    pub fn all_skills(&self) -> Vec<&Skill> {
        self.skills.values().collect()
    }

    /// 移除技能及其依赖。
    pub fn remove(&mut self, skill_name: &str) -> Option<Skill> {
        // Remove from skills
        let skill = self.skills.remove(skill_name);

        // 从依赖图中移除
        self.graph.dependencies.remove(skill_name);

        // Remove from dependents
        if let Some(dependents) = self.graph.dependents.remove(skill_name) {
            for dependent in dependents {
                if let Some(deps) = self.graph.dependencies.get_mut(&dependent) {
                    deps.retain(|d| d.dependency_name != skill_name);
                }
            }
        }

        skill
    }
}

impl Default for DependencyResolver {
    fn default() -> Self {
        Self::new()
    }
}

/// 从技能 frontmatter 解析依赖。
///
/// 从技能的 `dependencies` 字段提取依赖，该字段由 `depends-on` frontmatter 填充。
///
/// 支持格式：
/// - `depends-on: core-utils`
/// - `depends-on: [core-utils, git-tools]`
/// - `depends-on: core-utils(>=1.0), git-tools(optional)`
pub fn parse_dependencies(skill: &Skill) -> Vec<SkillDependency> {
    skill
        .dependencies
        .iter()
        .map(|dep_name| {
            // 检查可选标记
            let (name, optional) = if dep_name.ends_with("(optional)") {
                (dep_name.trim_end_matches("(optional)").trim(), true)
            } else {
                (dep_name.as_str(), false)
            };

            SkillDependency {
                skill_name: skill.name.clone(),
                dependency_name: name.to_string(),
                optional,
                min_version: None,
            }
        })
        .collect()
}

/// 从 frontmatter 字符串值解析依赖。
///
/// 在技能解析期间用于提取原始依赖名称。
/// 完整的 SkillDependency 对象由 parse_dependencies 稍后创建。
pub fn parse_dependencies_from_frontmatter(value: &str) -> Vec<String> {
    let trimmed = value.trim();
    let trimmed = trimmed
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .unwrap_or(trimmed);

    let mut deps = Vec::new();
    for part in trimmed.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }

        // 提取依赖名称，去除可选项/版本标记
        let name = part.split('(').next().unwrap_or(part).trim();

        if !name.is_empty() {
            deps.push(name.to_string());
        }
    }

    deps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dependency_graph() {
        let mut graph = DependencyGraph::new();

        graph.add(SkillDependency::required("app", "database"));
        graph.add(SkillDependency::required("app", "cache"));
        graph.add(SkillDependency::required("cache", "database"));

        assert!(graph.has_dependencies("app"));
        assert!(graph.has_dependencies("cache"));
        assert!(!graph.has_dependencies("database"));

        let deps = graph.get_dependencies("app");
        assert_eq!(deps.len(), 2);
    }

    #[test]
    fn test_topological_sort() {
        let mut graph = DependencyGraph::new();

        graph.add(SkillDependency::required("app", "database"));
        graph.add(SkillDependency::required("app", "cache"));
        graph.add(SkillDependency::required("cache", "database"));

        let skills = vec![
            "app".to_string(),
            "cache".to_string(),
            "database".to_string(),
        ];
        let order = graph.topological_sort(&skills).unwrap();

        // database should come before cache
        assert!(
            order.iter().position(|s| s == "database").unwrap()
                < order.iter().position(|s| s == "cache").unwrap()
        );

        // cache should come before app
        assert!(
            order.iter().position(|s| s == "cache").unwrap()
                < order.iter().position(|s| s == "app").unwrap()
        );
    }

    #[test]
    fn test_circular_dependency_detection() {
        let mut graph = DependencyGraph::new();

        graph.add(SkillDependency::required("a", "b"));
        graph.add(SkillDependency::required("b", "c"));
        graph.add(SkillDependency::required("c", "a"));

        let cycle = graph.detect_cycle("a");
        assert!(cycle.is_some());

        let skills = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let result = graph.topological_sort(&skills);
        assert!(result.is_err());
    }

    #[test]
    fn test_dependency_resolver() {
        let mut resolver = DependencyResolver::new();

        let db_skill = Skill::new("database", "Database skill", vec![], "DB content").unwrap();
        let cache_skill = Skill::new("cache", "Cache skill", vec![], "Cache content").unwrap();
        let app_skill = Skill::new("app", "App skill", vec![], "App content").unwrap();

        resolver.add_skill(db_skill);
        resolver.add_skill(cache_skill);
        resolver.add_skill(app_skill);

        resolver.add_dependency(SkillDependency::required("app", "database"));
        resolver.add_dependency(SkillDependency::required("app", "cache"));
        resolver.add_dependency(SkillDependency::required("cache", "database"));

        let order = resolver.resolve().unwrap();
        assert_eq!(order.len(), 3);

        // 为特定技能解析
        let app_deps = resolver.resolve_for("app").unwrap();
        assert_eq!(app_deps.len(), 3);
    }

    #[test]
    fn test_optional_dependency() {
        let mut graph = DependencyGraph::new();

        graph.add(SkillDependency::optional("app", "optional-plugin"));

        let skills = vec!["app".to_string()];
        let order = graph.topological_sort(&skills).unwrap();
        assert_eq!(order.len(), 1);
    }
}
