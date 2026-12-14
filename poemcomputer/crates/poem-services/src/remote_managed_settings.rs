//! 远程管理设置服务。
//!
//! 本模块对齐 TS `services/remoteManagedSettings/`，提供远程设置同步功能。

use poem_i18n::t_with_params;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 冲突解决策略。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConflictResolution {
    /// 使用最新版本。
    Latest,
    /// 使用远程版本。
    Remote,
    /// 使用本地版本。
    Local,
    /// 手动合并。
    Manual,
}

/// 远程设置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteSetting {
    /// 设置键。
    pub key: String,
    /// 设置值。
    pub value: String,
    /// 版本。
    pub version: u64,
    /// 最后更新时间。
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

/// 设置变更记录。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingChange {
    /// 设置键。
    pub key: String,
    /// 旧值。
    pub old_value: Option<String>,
    /// 新值。
    pub new_value: String,
    /// 变更时间。
    pub changed_at: chrono::DateTime<chrono::Utc>,
    /// 变更来源（local/remote）。
    pub source: String,
}

/// 远程设置缓存。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SettingsCache {
    /// 设置映射。
    settings: HashMap<String, RemoteSetting>,
    /// 缓存版本。
    version: u64,
}

/// 远程管理设置服务。
#[derive(Debug)]
pub struct RemoteManagedSettingsService {
    /// 缓存。
    cache: SettingsCache,
    /// 同步间隔（秒）。
    sync_interval_secs: u64,
    /// 冲突解决策略。
    conflict_resolution: ConflictResolution,
    /// 变更历史。
    change_history: Vec<SettingChange>,
    /// 待同步变更。
    pending_changes: Vec<SettingChange>,
}

impl RemoteManagedSettingsService {
    /// 创建远程管理设置服务。
    pub fn new(sync_interval_secs: u64) -> Self {
        Self {
            cache: SettingsCache::default(),
            sync_interval_secs,
            conflict_resolution: ConflictResolution::Latest,
            change_history: Vec::new(),
            pending_changes: Vec::new(),
        }
    }

    /// 设置冲突解决策略。
    pub fn with_conflict_resolution(mut self, strategy: ConflictResolution) -> Self {
        self.conflict_resolution = strategy;
        self
    }

    /// 获取设置。
    pub fn get_setting(&self, key: &str) -> Option<&RemoteSetting> {
        self.cache.settings.get(key)
    }

    /// 更新设置。
    pub fn update_setting(&mut self, key: String, value: String) {
        let old_value = self.cache.settings.get(&key).map(|s| s.value.clone());
        let setting = RemoteSetting {
            key: key.clone(),
            value: value.clone(),
            version: self.cache.version + 1,
            updated_at: chrono::Utc::now(),
        };
        self.cache.settings.insert(key.clone(), setting);
        self.cache.version += 1;

        let change = SettingChange {
            key,
            old_value,
            new_value: value,
            changed_at: chrono::Utc::now(),
            source: "local".to_string(),
        };
        self.change_history.push(change.clone());
        self.pending_changes.push(change);
    }

    /// 批量更新设置。
    pub fn batch_update(&mut self, settings: Vec<(String, String)>) {
        for (key, value) in settings {
            self.update_setting(key, value);
        }
    }

    /// 应用远程设置（带冲突解决）。
    pub fn apply_remote_settings(&mut self, remote_settings: Vec<RemoteSetting>) -> usize {
        let mut applied = 0;
        for remote in remote_settings {
            let should_apply = match self.conflict_resolution {
                ConflictResolution::Remote => true,
                ConflictResolution::Local => !self.cache.settings.contains_key(&remote.key),
                ConflictResolution::Latest => match self.cache.settings.get(&remote.key) {
                    Some(local) => remote.version > local.version,
                    None => true,
                },
                ConflictResolution::Manual => false,
            };

            if should_apply {
                let old_value = self
                    .cache
                    .settings
                    .get(&remote.key)
                    .map(|s| s.value.clone());
                let change = SettingChange {
                    key: remote.key.clone(),
                    old_value,
                    new_value: remote.value.clone(),
                    changed_at: chrono::Utc::now(),
                    source: "remote".to_string(),
                };
                self.change_history.push(change);
                self.cache.settings.insert(remote.key.clone(), remote);
                applied += 1;
            }
        }
        applied
    }

    /// 导出设置为 JSON。
    pub fn export_json(&self) -> String {
        serde_json::to_string_pretty(&self.cache.settings).unwrap_or_default()
    }

    /// 从 JSON 导入设置。
    pub fn import_json(&mut self, json: &str) -> Result<usize, String> {
        let settings: HashMap<String, RemoteSetting> =
            serde_json::from_str(json).map_err(|e| e.to_string())?;
        let count = settings.len();
        for (key, setting) in settings {
            self.cache.settings.insert(key, setting);
        }
        self.cache.version += 1;
        Ok(count)
    }

    /// 获取所有设置键。
    pub fn keys(&self) -> Vec<&str> {
        self.cache.settings.keys().map(|s| s.as_str()).collect()
    }

    /// 删除设置。
    pub fn remove_setting(&mut self, key: &str) -> Option<RemoteSetting> {
        let result = self.cache.settings.remove(key);
        if result.is_some() {
            self.cache.version += 1;
        }
        result
    }

    /// 获取变更历史。
    pub fn change_history(&self) -> &[SettingChange] {
        &self.change_history
    }

    /// 获取待同步变更。
    pub fn pending_changes(&self) -> &[SettingChange] {
        &self.pending_changes
    }

    /// 清除待同步变更。
    pub fn clear_pending(&mut self) {
        self.pending_changes.clear();
    }

    /// 获取缓存版本。
    pub fn version(&self) -> u64 {
        self.cache.version
    }

    /// 获取设置数量。
    pub fn len(&self) -> usize {
        self.cache.settings.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.cache.settings.is_empty()
    }

    /// 获取同步间隔。
    pub fn sync_interval(&self) -> u64 {
        self.sync_interval_secs
    }

    /// 获取冲突解决策略。
    pub fn conflict_resolution(&self) -> &ConflictResolution {
        &self.conflict_resolution
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_settings_service() {
        let mut service = RemoteManagedSettingsService::new(300);
        service.update_setting("theme".to_string(), "dark".to_string());
        let setting = service.get_setting("theme").unwrap();
        assert_eq!(setting.value, "dark");
        assert_eq!(service.version(), 1);
    }

    #[test]
    fn remote_settings_batch_update() {
        let mut service = RemoteManagedSettingsService::new(300);
        service.batch_update(vec![
            ("theme".to_string(), "dark".to_string()),
            ("lang".to_string(), "zh".to_string()),
        ]);
        assert_eq!(service.len(), 2);
        assert_eq!(service.version(), 2);
    }

    #[test]
    fn remote_settings_conflict_resolution() {
        let mut service = RemoteManagedSettingsService::new(300)
            .with_conflict_resolution(ConflictResolution::Remote);
        service.update_setting("theme".to_string(), "dark".to_string());

        let remote = RemoteSetting {
            key: "theme".to_string(),
            value: "light".to_string(),
            version: 5,
            updated_at: chrono::Utc::now(),
        };
        let applied = service.apply_remote_settings(vec![remote]);
        assert_eq!(applied, 1);
        assert_eq!(service.get_setting("theme").unwrap().value, "light");
    }

    #[test]
    fn remote_settings_export_import() {
        let mut service = RemoteManagedSettingsService::new(300);
        service.update_setting("theme".to_string(), "dark".to_string());
        let json = service.export_json();
        assert!(json.contains("theme"));

        let mut service2 = RemoteManagedSettingsService::new(300);
        let count = service2.import_json(&json).unwrap();
        assert_eq!(count, 1);
        assert_eq!(service2.get_setting("theme").unwrap().value, "dark");
    }

    #[test]
    fn remote_settings_remove() {
        let mut service = RemoteManagedSettingsService::new(300);
        service.update_setting("theme".to_string(), "dark".to_string());
        let removed = service.remove_setting("theme");
        assert!(removed.is_some());
        assert!(service.is_empty());
    }

    #[test]
    fn remote_settings_change_history() {
        let mut service = RemoteManagedSettingsService::new(300);
        service.update_setting("theme".to_string(), "dark".to_string());
        service.update_setting("theme".to_string(), "light".to_string());
        assert_eq!(service.change_history().len(), 2);
        assert_eq!(service.pending_changes().len(), 2);
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// HTTP 传输层
// ─────────────────────────────────────────────────────────────────────────────

/// 远程管理设置 HTTP 传输层。
pub trait RemoteManagedSettingsTransport: Send + Sync {
    /// 获取远程设置列表。
    fn fetch_settings(&self) -> Result<Vec<RemoteSetting>, String>;

    /// 推送本地变更。
    fn push_changes(&self, changes: &[SettingChange]) -> Result<(), String>;

    /// 获取最新版本号。
    fn get_version(&self) -> Result<u64, String>;
}

/// 基于 reqwest 的远程管理设置传输实现。
#[derive(Debug, Clone)]
pub struct ReqwestRemoteManagedSettingsTransport {
    client: reqwest::blocking::Client,
    base_url: String,
    auth_token: String,
}

impl ReqwestRemoteManagedSettingsTransport {
    pub fn new(base_url: impl Into<String>, auth_token: impl Into<String>) -> Self {
        Self {
            client: reqwest::blocking::Client::new(),
            base_url: base_url.into(),
            auth_token: auth_token.into(),
        }
    }
}

impl RemoteManagedSettingsTransport for ReqwestRemoteManagedSettingsTransport {
    fn fetch_settings(&self) -> Result<Vec<RemoteSetting>, String> {
        let url = format!("{}/api/managed-settings", self.base_url);
        let response = self
            .client
            .get(&url)
            .bearer_auth(&self.auth_token)
            .send()
            .map_err(|e| {
                t_with_params(
                    "services.remoteManagedSettings.httpRequestFailed",
                    &[("error", &e.to_string())],
                )
            })?;

        if !response.status().is_success() {
            return Err(t_with_params(
                "services.remoteManagedSettings.httpError",
                &[("status", &response.status().to_string())],
            ));
        }

        response.json().map_err(|e| {
            t_with_params(
                "services.remoteManagedSettings.responseParseFailed",
                &[("error", &e.to_string())],
            )
        })
    }

    fn push_changes(&self, changes: &[SettingChange]) -> Result<(), String> {
        let url = format!("{}/api/managed-settings/changes", self.base_url);
        let response = self
            .client
            .post(&url)
            .bearer_auth(&self.auth_token)
            .json(changes)
            .send()
            .map_err(|e| {
                t_with_params(
                    "services.remoteManagedSettings.httpRequestFailed",
                    &[("error", &e.to_string())],
                )
            })?;

        if !response.status().is_success() {
            return Err(t_with_params(
                "services.remoteManagedSettings.httpError",
                &[("status", &response.status().to_string())],
            ));
        }

        Ok(())
    }

    fn get_version(&self) -> Result<u64, String> {
        let url = format!("{}/api/managed-settings/version", self.base_url);
        let response = self
            .client
            .get(&url)
            .bearer_auth(&self.auth_token)
            .send()
            .map_err(|e| {
                t_with_params(
                    "services.remoteManagedSettings.httpRequestFailed",
                    &[("error", &e.to_string())],
                )
            })?;

        if !response.status().is_success() {
            return Err(t_with_params(
                "services.remoteManagedSettings.httpError",
                &[("status", &response.status().to_string())],
            ));
        }

        let version: u64 = response.json().map_err(|e| {
            t_with_params(
                "services.remoteManagedSettings.responseParseFailed",
                &[("error", &e.to_string())],
            )
        })?;
        Ok(version)
    }
}

impl RemoteManagedSettingsService {
    /// 使用传输层同步设置。
    pub fn sync_with_transport(
        &mut self,
        transport: &dyn RemoteManagedSettingsTransport,
    ) -> Result<usize, String> {
        // 获取远程设置
        let remote_settings = transport.fetch_settings()?;

        // 应用远程设置
        let applied = self.apply_remote_settings(remote_settings);

        // 推送本地变更
        if !self.pending_changes.is_empty() {
            transport.push_changes(&self.pending_changes)?;
            self.clear_pending();
        }

        Ok(applied)
    }

    /// 启动后台轮询同步。
    ///
    /// 返回一个可选的轮询间隔。生产环境需要集成 tokio 异步运行时。
    pub fn start_background_polling(&mut self) -> u64 {
        self.sync_interval_secs
    }
}
