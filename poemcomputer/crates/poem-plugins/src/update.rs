//! 插件更新/回滚规划。
//!
//! **当前状态：未接入。** `UpdatePlanner` 与 `RollbackManager` 在仓库内没有
//! 生产调用者；真实的安装/更新/卸载走 `poem_cli::plugin` 的事务实现，回滚
//! 通过 `apply-plan --allow-downgrade` 完成。本模块仅保留规划算法供后续接入。
use crate::PluginManifest;
use crate::manifest::compare_versions;
use poem_i18n::{t, t_with_params};
use std::collections::BTreeMap;

/// 更新决策。
///
/// 决策表达插件是否需要更新。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateDecision {
    /// 不需要更新。
    UpToDate,
    /// 需要更新到指定版本。
    UpdateTo {
        /// 目标版本。
        version: String,
    },
}

/// 批量更新计划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchUpdatePlan {
    /// 需要更新的插件列表 (ID -> 目标版本)。
    pub updates: BTreeMap<String, String>,
    /// 跳过的插件（已是最新）。
    pub skipped: Vec<String>,
    /// 无法更新的插件（市场中不存在）。
    pub not_found: Vec<String>,
}

/// 更新规划器。
///
/// 规划器比较当前版本和市场版本，支持批量和单个更新。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdatePlanner;

impl UpdatePlanner {
    /// 规划单个更新。
    ///
    /// `current` 是当前 manifest；`available` 是市场 manifest。
    pub fn plan(current: &PluginManifest, available: &PluginManifest) -> UpdateDecision {
        match compare_versions(&current.version, &available.version) {
            std::cmp::Ordering::Less => UpdateDecision::UpdateTo {
                version: available.version.clone(),
            },
            _ => UpdateDecision::UpToDate,
        }
    }

    /// 规划批量更新。
    ///
    /// `installed` 是已安装插件；`marketplace` 是市场中的最新版本。
    pub fn plan_batch(
        installed: &[&PluginManifest],
        marketplace: &BTreeMap<String, PluginManifest>,
    ) -> BatchUpdatePlan {
        let mut updates = BTreeMap::new();
        let mut skipped = Vec::new();
        let mut not_found = Vec::new();

        for current in installed {
            match marketplace.get(&current.id) {
                None => not_found.push(current.id.clone()),
                Some(available) => match compare_versions(&current.version, &available.version) {
                    std::cmp::Ordering::Less => {
                        updates.insert(current.id.clone(), available.version.clone());
                    }
                    _ => skipped.push(current.id.clone()),
                },
            }
        }

        BatchUpdatePlan {
            updates,
            skipped,
            not_found,
        }
    }

    /// 生成更新摘要。
    pub fn plan_summary(plan: &BatchUpdatePlan) -> String {
        if plan.updates.is_empty() {
            return t("plugins.update.allUpToDate");
        }
        let mut lines = Vec::new();
        lines.push(t_with_params(
            "plugins.update.needUpdate",
            &[("count", &plan.updates.len().to_string())],
        ));
        for (id, version) in &plan.updates {
            lines.push(format!("  {} -> {}", id, version));
        }
        if !plan.skipped.is_empty() {
            lines.push(t_with_params(
                "plugins.update.skipped",
                &[("count", &plan.skipped.len().to_string())],
            ));
        }
        if !plan.not_found.is_empty() {
            lines.push(t_with_params(
                "plugins.pluginsNotFoundInMarket",
                &[("count", &plan.not_found.len().to_string())],
            ));
        }
        lines.join("\n")
    }
}

/// 回滚记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollbackRecord {
    /// 插件 ID。
    pub plugin_id: String,
    /// 回滚前的版本。
    pub from_version: String,
    /// 回滚后的版本。
    pub to_version: String,
    /// 回滚时间（毫秒时间戳）。
    pub timestamp_ms: u64,
}

/// 回滚管理器。
#[derive(Debug, Clone, Default)]
pub struct RollbackManager {
    /// 回滚历史。
    history: Vec<RollbackRecord>,
    /// 版本快照 (plugin_id -> version)。
    snapshots: BTreeMap<String, Vec<String>>,
}

impl RollbackManager {
    /// 创建回滚管理器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 记录安装/更新前的版本快照。
    pub fn snapshot(&mut self, id: &str, version: &str) {
        self.snapshots
            .entry(id.to_string())
            .or_default()
            .push(version.to_string());
    }

    /// 获取可回滚的版本列表。
    pub fn available_versions(&self, id: &str) -> Vec<&str> {
        self.snapshots
            .get(id)
            .map(|v| v.iter().map(|s| s.as_str()).collect())
            .unwrap_or_default()
    }

    /// 执行回滚。
    pub fn rollback(
        &mut self,
        id: &str,
        target_version: &str,
        current_version: &str,
    ) -> Result<(), crate::PluginError> {
        let versions = self.available_versions(id);
        if !versions.contains(&target_version) {
            return Err(crate::PluginError::InvalidInput {
                reason: t_with_params(
                    "plugins.update.versionNotInSnapshot",
                    &[("version", target_version)],
                ),
            });
        }
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        self.history.push(RollbackRecord {
            plugin_id: id.to_string(),
            from_version: current_version.to_string(),
            to_version: target_version.to_string(),
            timestamp_ms: now_ms,
        });
        Ok(())
    }

    /// 回滚历史。
    pub fn history(&self) -> &[RollbackRecord] {
        &self.history
    }
}
