//! 设置同步服务。
//!
//! 本模块对齐 TS `services/settingsSync/`，提供设置同步功能。

use poem_i18n::{t, t_with_params};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 冲突类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConflictType {
    /// 值不同。
    ValueMismatch,
    /// 本地有远程无。
    LocalOnly,
    /// 远程有本地无。
    RemoteOnly,
}

/// 设置冲突。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingConflict {
    /// 键。
    pub key: String,
    /// 冲突类型。
    pub conflict_type: ConflictType,
    /// 本地值。
    pub local_value: Option<String>,
    /// 远程值。
    pub remote_value: Option<String>,
    /// 时间戳。
    pub timestamp: chrono::DateTime<chrono::Utc>,
}

/// 设置项。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingItem {
    /// 键。
    pub key: String,
    /// 值。
    pub value: String,
    /// 是否同步。
    pub synced: bool,
    /// 版本。
    pub version: u64,
    /// 最后修改时间。
    pub modified_at: chrono::DateTime<chrono::Utc>,
}

/// 同步状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncState {
    /// 同步中。
    Syncing,
    /// 已同步。
    Synced,
    /// 同步失败。
    Failed(String),
    /// 未同步。
    NotSynced,
    /// 有冲突。
    Conflicts,
}

/// 同步结果。
#[derive(Debug, Clone)]
pub struct SyncResult {
    /// 新增数。
    pub added: usize,
    /// 更新数。
    pub updated: usize,
    /// 删除数。
    pub deleted: usize,
    /// 冲突数。
    pub conflicts: usize,
}

/// 设置同步配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingsSyncConfig {
    /// 是否启用。
    pub enabled: bool,
    /// 同步间隔（秒）。
    pub sync_interval_secs: u64,
    /// 是否自动合并。
    pub auto_merge: bool,
    /// 是否保留本地优先。
    pub local_priority: bool,
}

impl Default for SettingsSyncConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            sync_interval_secs: 300,
            auto_merge: true,
            local_priority: false,
        }
    }
}

/// 设置同步服务。
#[derive(Debug)]
pub struct SettingsSyncService {
    /// 配置。
    config: SettingsSyncConfig,
    /// 本地设置项。
    settings: HashMap<String, SettingItem>,
    /// 同步状态。
    state: SyncState,
    /// 冲突列表。
    conflicts: Vec<SettingConflict>,
    /// 已删除的键（用于增量同步）。
    deleted_keys: Vec<String>,
    /// 同步历史。
    sync_history: Vec<SyncResult>,
}

impl SettingsSyncService {
    /// 创建设置同步服务。
    pub fn new(config: SettingsSyncConfig) -> Self {
        Self {
            config,
            settings: HashMap::new(),
            state: SyncState::NotSynced,
            conflicts: Vec::new(),
            deleted_keys: Vec::new(),
            sync_history: Vec::new(),
        }
    }

    /// 获取设置。
    pub fn get_setting(&self, key: &str) -> Option<&SettingItem> {
        self.settings.get(key)
    }

    /// 更新设置。
    pub fn update_setting(&mut self, key: String, value: String) {
        let version = self.settings.get(&key).map(|s| s.version + 1).unwrap_or(1);
        self.settings.insert(
            key.clone(),
            SettingItem {
                key,
                value,
                synced: false,
                version,
                modified_at: chrono::Utc::now(),
            },
        );
    }

    /// 删除设置。
    pub fn delete_setting(&mut self, key: &str) -> Option<SettingItem> {
        let result = self.settings.remove(key);
        if result.is_some() {
            self.deleted_keys.push(key.to_string());
        }
        result
    }

    /// 获取同步状态。
    pub fn state(&self) -> &SyncState {
        &self.state
    }

    /// 获取冲突列表。
    pub fn conflicts(&self) -> &[SettingConflict] {
        &self.conflicts
    }

    /// 解决冲突（使用本地值）。
    pub fn resolve_conflict_use_local(&mut self, key: &str) {
        self.conflicts.retain(|c| c.key != key);
        if self.conflicts.is_empty() && self.state == SyncState::Conflicts {
            self.state = SyncState::NotSynced;
        }
    }

    /// 解决冲突（使用远程值）。
    pub fn resolve_conflict_use_remote(&mut self, key: &str) {
        if let Some(conflict) = self.conflicts.iter().find(|c| c.key == key)
            && let Some(ref remote_value) = conflict.remote_value
        {
            self.update_setting(key.to_string(), remote_value.clone());
        }
        self.conflicts.retain(|c| c.key != key);
        if self.conflicts.is_empty() && self.state == SyncState::Conflicts {
            self.state = SyncState::NotSynced;
        }
    }

    /// 同步（增量）。
    pub fn sync(&mut self) -> Option<SyncResult> {
        if !self.config.enabled {
            return None;
        }
        self.state = SyncState::Syncing;

        // 标记所有未同步的为已同步
        let mut updated = 0;
        for item in self.settings.values_mut() {
            if !item.synced {
                item.synced = true;
                updated += 1;
            }
        }

        let result = SyncResult {
            added: 0,
            updated,
            deleted: self.deleted_keys.len(),
            conflicts: 0,
        };

        self.deleted_keys.clear();
        self.sync_history.push(result.clone());
        self.state = SyncState::Synced;
        Some(result)
    }

    /// 应用远程设置（检测冲突）。
    pub fn apply_remote(&mut self, remote_settings: HashMap<String, String>) -> SyncResult {
        let mut added = 0;
        let mut updated = 0;
        let mut conflicts = 0;

        for (key, remote_value) in remote_settings {
            match self.settings.get(&key) {
                Some(local) => {
                    if local.value != remote_value {
                        if self.config.auto_merge && !self.config.local_priority {
                            // 自动合并：使用远程值
                            self.update_setting(key, remote_value);
                            updated += 1;
                        } else if self.config.auto_merge && self.config.local_priority {
                            // 保留本地
                            updated += 1;
                        } else {
                            // 记录冲突
                            self.conflicts.push(SettingConflict {
                                key,
                                conflict_type: ConflictType::ValueMismatch,
                                local_value: Some(local.value.clone()),
                                remote_value: Some(remote_value),
                                timestamp: chrono::Utc::now(),
                            });
                            conflicts += 1;
                        }
                    }
                }
                None => {
                    self.update_setting(key, remote_value);
                    added += 1;
                }
            }
        }

        if !self.conflicts.is_empty() {
            self.state = SyncState::Conflicts;
        }

        SyncResult {
            added,
            updated,
            deleted: 0,
            conflicts,
        }
    }

    /// 获取未同步的设置。
    pub fn unsynced_settings(&self) -> Vec<&SettingItem> {
        self.settings.values().filter(|s| !s.synced).collect()
    }

    /// 获取同步历史。
    pub fn sync_history(&self) -> &[SyncResult] {
        &self.sync_history
    }

    /// 获取设置数量。
    pub fn len(&self) -> usize {
        self.settings.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.settings.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_sync_service() {
        let config = SettingsSyncConfig::default();
        let mut service = SettingsSyncService::new(config);
        service.update_setting("theme".to_string(), "dark".to_string());
        let setting = service.get_setting("theme").unwrap();
        assert_eq!(setting.value, "dark");
    }

    #[test]
    fn settings_sync_incremental() {
        let config = SettingsSyncConfig {
            enabled: true,
            ..Default::default()
        };
        let mut service = SettingsSyncService::new(config);
        service.update_setting("theme".to_string(), "dark".to_string());
        service.update_setting("lang".to_string(), "zh".to_string());
        let result = service.sync().unwrap();
        assert_eq!(result.updated, 2);
        assert!(service.unsynced_settings().is_empty());
    }

    #[test]
    fn settings_sync_conflict_detection() {
        let config = SettingsSyncConfig {
            enabled: true,
            auto_merge: false,
            ..Default::default()
        };
        let mut service = SettingsSyncService::new(config);
        service.update_setting("theme".to_string(), "dark".to_string());

        let mut remote = HashMap::new();
        remote.insert("theme".to_string(), "light".to_string());
        let result = service.apply_remote(remote);
        assert_eq!(result.conflicts, 1);
        assert_eq!(service.conflicts().len(), 1);
    }

    #[test]
    fn settings_sync_auto_merge() {
        let config = SettingsSyncConfig {
            enabled: true,
            auto_merge: true,
            ..Default::default()
        };
        let mut service = SettingsSyncService::new(config);
        service.update_setting("theme".to_string(), "dark".to_string());

        let mut remote = HashMap::new();
        remote.insert("theme".to_string(), "light".to_string());
        let result = service.apply_remote(remote);
        assert_eq!(result.updated, 1);
        assert_eq!(service.conflicts().len(), 0);
    }

    #[test]
    fn settings_sync_delete() {
        let config = SettingsSyncConfig::default();
        let mut service = SettingsSyncService::new(config);
        service.update_setting("theme".to_string(), "dark".to_string());
        service.delete_setting("theme");
        assert!(service.is_empty());
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// HTTP 传输层
// ─────────────────────────────────────────────────────────────────────────────

/// 设置同步 HTTP 传输层。
///
/// 负责与远程服务器通信，上传/下载设置。
pub trait SettingsSyncTransport: Send + Sync {
    /// 从服务器获取设置。
    fn fetch_remote_settings(&self) -> Result<HashMap<String, String>, String>;

    /// 上传设置到服务器。
    fn upload_settings(&self, settings: &[SettingItem]) -> Result<(), String>;

    /// 删除服务器上的设置。
    fn delete_settings(&self, keys: &[String]) -> Result<(), String>;
}

/// 基于 reqwest 的 HTTP 传输实现。
#[derive(Debug, Clone)]
pub struct ReqwestSettingsSyncTransport {
    /// HTTP 客户端（同步）。
    client: reqwest::blocking::Client,
    /// API 基础 URL。
    base_url: String,
    /// 认证令牌。
    auth_token: String,
}

impl ReqwestSettingsSyncTransport {
    /// 创建 HTTP 传输层。
    pub fn new(base_url: impl Into<String>, auth_token: impl Into<String>) -> Self {
        Self {
            client: reqwest::blocking::Client::new(),
            base_url: base_url.into(),
            auth_token: auth_token.into(),
        }
    }

    /// 使用自定义客户端创建。
    pub fn with_client(
        client: reqwest::blocking::Client,
        base_url: impl Into<String>,
        auth_token: impl Into<String>,
    ) -> Self {
        Self {
            client,
            base_url: base_url.into(),
            auth_token: auth_token.into(),
        }
    }
}

impl SettingsSyncTransport for ReqwestSettingsSyncTransport {
    fn fetch_remote_settings(&self) -> Result<HashMap<String, String>, String> {
        let url = format!("{}/api/settings", self.base_url);
        let response = self
            .client
            .get(&url)
            .bearer_auth(&self.auth_token)
            .send()
            .map_err(|e| {
                t_with_params(
                    "services.settingsSync.httpRequestFailed",
                    &[("error", &e.to_string())],
                )
            })?;

        if !response.status().is_success() {
            return Err(t_with_params(
                "services.settingsSync.httpError",
                &[("status", &response.status().to_string())],
            ));
        }

        let settings: HashMap<String, String> = response.json().map_err(|e| {
            t_with_params(
                "services.settingsSync.responseParseFailed",
                &[("error", &e.to_string())],
            )
        })?;

        Ok(settings)
    }

    fn upload_settings(&self, settings: &[SettingItem]) -> Result<(), String> {
        let url = format!("{}/api/settings", self.base_url);
        let body: HashMap<&str, &str> = settings
            .iter()
            .map(|s| (s.key.as_str(), s.value.as_str()))
            .collect();

        let response = self
            .client
            .put(&url)
            .bearer_auth(&self.auth_token)
            .json(&body)
            .send()
            .map_err(|e| {
                t_with_params(
                    "services.settingsSync.httpRequestFailed",
                    &[("error", &e.to_string())],
                )
            })?;

        if !response.status().is_success() {
            return Err(t_with_params(
                "services.settingsSync.httpError",
                &[("status", &response.status().to_string())],
            ));
        }

        Ok(())
    }

    fn delete_settings(&self, keys: &[String]) -> Result<(), String> {
        let url = format!("{}/api/settings/delete", self.base_url);

        let response = self
            .client
            .post(&url)
            .bearer_auth(&self.auth_token)
            .json(&keys)
            .send()
            .map_err(|e| {
                t_with_params(
                    "services.settingsSync.httpRequestFailed",
                    &[("error", &e.to_string())],
                )
            })?;

        if !response.status().is_success() {
            return Err(t_with_params(
                "services.settingsSync.httpError",
                &[("status", &response.status().to_string())],
            ));
        }

        Ok(())
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 扩展 SettingsSyncService 以支持传输
// ─────────────────────────────────────────────────────────────────────────────

impl SettingsSyncService {
    /// 使用传输层执行完整同步。
    ///
    /// 该方法会：
    /// 1. 从服务器获取远程设置
    /// 2. 检测冲突并应用远程设置
    /// 3. 上传本地未同步的设置
    pub fn sync_with_transport(
        &mut self,
        transport: &dyn SettingsSyncTransport,
    ) -> Result<SyncResult, String> {
        if !self.config.enabled {
            return Err(t("services.settingsSync.syncNotEnabled"));
        }

        self.state = SyncState::Syncing;

        // 获取远程设置
        let remote_settings = transport.fetch_remote_settings()?;

        // 应用远程设置（检测冲突）
        let apply_result = self.apply_remote(remote_settings);

        // 上传未同步的设置
        let unsynced = self.unsynced_settings();
        if !unsynced.is_empty() {
            let items: Vec<SettingItem> = unsynced.iter().map(|s| (*s).clone()).collect();
            transport.upload_settings(&items)?;
        }

        // 删除服务器上已删除的设置
        if !self.deleted_keys.is_empty() {
            transport.delete_settings(&self.deleted_keys)?;
        }

        // 标记为已同步
        for item in self.settings.values_mut() {
            item.synced = true;
        }
        self.deleted_keys.clear();

        self.state = if self.conflicts.is_empty() {
            SyncState::Synced
        } else {
            SyncState::Conflicts
        };

        self.sync_history.push(apply_result.clone());
        Ok(apply_result)
    }
}
