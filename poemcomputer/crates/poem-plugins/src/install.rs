use crate::{PluginCache, PluginError, PluginManifest};
use poem_i18n::t_with_params;
use std::time::{Duration, Instant};

/// 安装计划。
///
/// 计划描述插件安装目标和是否需要权限。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallPlan {
    /// 待安装 manifest。
    pub manifest: PluginManifest,
    /// 是否需要用户确认。
    pub requires_confirmation: bool,
}

/// 安装状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallStatus {
    /// 等待安装。
    Pending,
    /// 正在安装。
    Installing,
    /// 安装完成。
    Completed,
    /// 安装失败。
    Failed,
    /// 已卸载。
    Uninstalled,
}

/// 安装记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallRecord {
    /// 插件 ID。
    pub plugin_id: String,
    /// 安装状态。
    pub status: InstallStatus,
    /// 安装时间（毫秒时间戳）。
    pub timestamp_ms: u64,
    /// 错误信息（如果有）。
    pub error: Option<String>,
}

/// 依赖解析结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyResolution {
    /// 按安装顺序排列的插件列表。
    pub install_order: Vec<String>,
    /// 缺失的依赖。
    pub missing: Vec<String>,
    /// 循环依赖。
    pub cycles: Vec<String>,
}

/// 插件安装器。
///
/// **这不是生产安装路径。** 它只把通过校验的 manifest 写入内存缓存，不会复制
/// 任何文件、不会校验签名、也不会持久化；进程退出后全部丢失。
///
/// 真实的安装/更新/卸载是 `poem-cli` 里的事务实现
/// （`poem_cli::plugin::install_plugin_with_source` / `update_plugin_with_source`），
/// 带 journal、回滚、签名校验和安装回执。本类型仅用于单元测试和依赖解析演示，
/// 不要在新代码中调用它来“安装插件”。
#[derive(Debug, Clone, Default)]
pub struct InMemoryPluginInstaller {
    /// 插件缓存。
    pub cache: PluginCache,
    /// 安装历史。
    history: Vec<InstallRecord>,
}

impl InMemoryPluginInstaller {
    /// 创建安装器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 创建带缓存配置的安装器。
    pub fn with_cache(cache: PluginCache) -> Self {
        Self {
            cache,
            history: Vec::new(),
        }
    }

    /// 执行安装。
    ///
    /// `plan` 是安装计划；`confirmed` 是用户确认结果；`cancelled` 和 `timeout` 控制边界。
    pub fn install(
        &mut self,
        plan: InstallPlan,
        confirmed: bool,
        cancelled: bool,
        timeout: Duration,
    ) -> Result<(), PluginError> {
        if cancelled {
            return Err(PluginError::Cancelled);
        }
        let started_at = Instant::now();
        plan.manifest.validate()?;

        // 检查依赖
        let missing = self.cache.check_dependencies(&plan.manifest);
        if !missing.is_empty() {
            return Err(PluginError::InvalidInput {
                reason: t_with_params(
                    "plugins.install.missingDeps",
                    &[("deps", &missing.join(", "))],
                ),
            });
        }

        if plan.requires_confirmation && !confirmed {
            return Err(PluginError::PermissionDenied);
        }
        if started_at.elapsed() > timeout {
            return Err(PluginError::TimedOut);
        }

        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;

        let plugin_id = plan.manifest.id.clone();
        self.cache.insert(plan.manifest);
        self.history.push(InstallRecord {
            plugin_id,
            status: InstallStatus::Completed,
            timestamp_ms: now_ms,
            error: None,
        });
        Ok(())
    }

    /// 批量安装（按依赖顺序）。
    pub fn install_batch(
        &mut self,
        plans: Vec<InstallPlan>,
        confirmed: bool,
        timeout: Duration,
    ) -> Result<Vec<String>, PluginError> {
        let cache_before = self.cache.clone();
        let history_before = self.history.len();
        let mut installed = Vec::new();
        for plan in plans {
            if let Err(error) = self.install(plan, confirmed, false, timeout) {
                self.cache = cache_before;
                self.history.truncate(history_before);
                return Err(error);
            }
            if let Some(record) = self.history.last() {
                installed.push(record.plugin_id.clone());
            }
        }
        Ok(installed)
    }

    /// 卸载插件。
    pub fn uninstall(&mut self, id: &str) -> Result<(), PluginError> {
        // 检查是否有其他插件依赖此插件
        let dependents: Vec<String> = self
            .cache
            .list_all()
            .iter()
            .filter(|m| m.dependencies.contains_key(id))
            .map(|m| m.id.clone())
            .collect();

        if !dependents.is_empty() {
            return Err(PluginError::InvalidInput {
                reason: t_with_params(
                    "plugins.install.hasDependents",
                    &[("id", id), ("dependents", &dependents.join(", "))],
                ),
            });
        }

        self.cache
            .remove(id)
            .ok_or_else(|| PluginError::InvalidInput {
                reason: t_with_params("plugins.install.notInstalled", &[("id", id)]),
            })?;

        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        self.history.push(InstallRecord {
            plugin_id: id.to_string(),
            status: InstallStatus::Uninstalled,
            timestamp_ms: now_ms,
            error: None,
        });
        Ok(())
    }

    /// 解析依赖顺序。
    pub fn resolve_dependencies(&self, manifests: &[&PluginManifest]) -> DependencyResolution {
        let mut install_order = Vec::new();
        let mut missing = Vec::new();
        let mut installed_ids: std::collections::HashSet<String> =
            self.cache.list_all().iter().map(|m| m.id.clone()).collect();

        // 简单拓扑排序
        let mut remaining: Vec<&PluginManifest> = manifests.to_vec();
        let mut last_len = remaining.len() + 1;

        while !remaining.is_empty() && remaining.len() < last_len {
            last_len = remaining.len();
            let mut next_remaining = Vec::new();
            for m in remaining {
                let deps_satisfied = m.dependencies.keys().all(|dep| installed_ids.contains(dep));
                if deps_satisfied {
                    install_order.push(m.id.clone());
                    installed_ids.insert(m.id.clone());
                } else {
                    next_remaining.push(m);
                }
            }
            remaining = next_remaining;
        }

        // 剩余的有循环依赖或缺失
        for m in &remaining {
            for dep in m.dependencies.keys() {
                if !installed_ids.contains(dep) {
                    missing.push(dep.clone());
                }
            }
        }

        DependencyResolution {
            install_order,
            missing,
            cycles: remaining.iter().map(|m| m.id.clone()).collect(),
        }
    }

    /// 安装历史。
    pub fn history(&self) -> &[InstallRecord] {
        &self.history
    }

    /// 已安装插件数。
    pub fn installed_count(&self) -> usize {
        self.cache.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PluginManifest;
    use std::collections::BTreeMap;

    /// 校验安装成功和权限拒绝。
    #[test]
    fn installer_handles_success_and_permission() {
        let manifest = PluginManifest::new("plugin.a", "1.0.0", "main.js", vec![]).unwrap();
        let mut installer = InMemoryPluginInstaller::new();
        installer
            .install(
                InstallPlan {
                    manifest: manifest.clone(),
                    requires_confirmation: false,
                },
                false,
                false,
                Duration::from_secs(1),
            )
            .unwrap();
        assert!(installer.cache.get("plugin.a").is_some());
        let denied = installer.install(
            InstallPlan {
                manifest,
                requires_confirmation: true,
            },
            false,
            false,
            Duration::from_secs(1),
        );
        assert!(matches!(denied, Err(PluginError::PermissionDenied)));
    }

    #[test]
    fn installer_dependency_check() {
        let mut deps = BTreeMap::new();
        deps.insert("core".to_string(), "1.0.0".to_string());
        let manifest = PluginManifest::new("ext", "1.0.0", "e.js", vec![])
            .unwrap()
            .with_dependencies(deps);
        let installer = InMemoryPluginInstaller::new();
        let missing = installer.cache.check_dependencies(&manifest);
        assert_eq!(missing, vec!["core".to_string()]);
    }

    #[test]
    fn installer_uninstall_blocks_dependents() {
        let core = PluginManifest::new("core", "1.0.0", "c.js", vec![]).unwrap();
        let mut deps = BTreeMap::new();
        deps.insert("core".to_string(), "1.0.0".to_string());
        let ext = PluginManifest::new("ext", "1.0.0", "e.js", vec![])
            .unwrap()
            .with_dependencies(deps);

        let mut installer = InMemoryPluginInstaller::new();
        installer
            .install(
                InstallPlan {
                    manifest: core,
                    requires_confirmation: false,
                },
                false,
                false,
                Duration::from_secs(1),
            )
            .unwrap();
        installer
            .install(
                InstallPlan {
                    manifest: ext,
                    requires_confirmation: false,
                },
                false,
                false,
                Duration::from_secs(1),
            )
            .unwrap();

        // 无法卸载核心插件，因为扩展插件依赖它
        assert!(installer.uninstall("core").is_err());
        // 可以先卸载扩展插件
        installer.uninstall("ext").unwrap();
        // 现在可以卸载核心插件
        installer.uninstall("core").unwrap();
    }

    #[test]
    fn installer_resolve_dependencies() {
        let a = PluginManifest::new("a", "1.0.0", "a.js", vec![]).unwrap();
        let mut deps_b = BTreeMap::new();
        deps_b.insert("a".to_string(), "1.0.0".to_string());
        let b = PluginManifest::new("b", "1.0.0", "b.js", vec![])
            .unwrap()
            .with_dependencies(deps_b);

        let installer = InMemoryPluginInstaller::new();
        let resolution = installer.resolve_dependencies(&[&b, &a]);
        // a 应排在 b 之前
        let pos_a = resolution
            .install_order
            .iter()
            .position(|x| x == "a")
            .unwrap();
        let pos_b = resolution
            .install_order
            .iter()
            .position(|x| x == "b")
            .unwrap();
        assert!(pos_a < pos_b);
    }

    #[test]
    fn installer_batch_rolls_back_when_a_later_plan_fails() {
        let first = PluginManifest::new("first", "1.0.0", "first.js", vec![]).unwrap();
        let mut deps = BTreeMap::new();
        deps.insert("missing".to_string(), "1.0.0".to_string());
        let second = PluginManifest::new("second", "1.0.0", "second.js", vec![])
            .unwrap()
            .with_dependencies(deps);
        let mut installer = InMemoryPluginInstaller::new();

        let result = installer.install_batch(
            vec![
                InstallPlan {
                    manifest: first,
                    requires_confirmation: false,
                },
                InstallPlan {
                    manifest: second,
                    requires_confirmation: false,
                },
            ],
            false,
            Duration::from_secs(1),
        );

        assert!(result.is_err());
        assert_eq!(installer.installed_count(), 0);
        assert!(installer.history().is_empty());
    }
}
