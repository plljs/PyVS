//! Permission profile implementations.

use crate::error::Result;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

/// 用于切换权限配置的配置管理器。
pub struct ProfileManager {
    /// 当前配置。
    current: Arc<RwLock<crate::PermissionProfile>>,
    /// 已保存的命名配置。
    saved: Arc<RwLock<HashMap<String, crate::PermissionProfile>>>,
}

impl ProfileManager {
    /// 创建新的配置管理器。
    pub fn new(initial: crate::PermissionProfile) -> Self {
        Self {
            current: Arc::new(RwLock::new(initial)),
            saved: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// 获取当前配置。
    pub async fn current(&self) -> crate::PermissionProfile {
        let guard = self.current.read().await;
        guard.clone()
    }

    /// 切换到其他配置。
    pub async fn switch(&self, profile: crate::PermissionProfile) {
        let mut current = self.current.write().await;
        *current = profile;
    }

    /// 保存命名配置。
    pub async fn save(&self, name: &str, profile: crate::PermissionProfile) -> Result<()> {
        let mut saved = self.saved.write().await;
        saved.insert(name.to_string(), profile);
        Ok(())
    }

    /// 加载命名配置。
    pub async fn load(&self, name: &str) -> Result<Option<crate::PermissionProfile>> {
        let saved = self.saved.read().await;
        Ok(saved.get(name).cloned())
    }

    /// 删除命名配置。
    pub async fn delete(&self, name: &str) -> Result<()> {
        let mut saved = self.saved.write().await;
        saved.remove(name);
        Ok(())
    }

    /// 列出已保存的配置。
    pub async fn list(&self) -> Vec<String> {
        let saved = self.saved.read().await;
        saved.keys().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[tokio::test]
    async fn test_profile_manager() {
        let initial = crate::PermissionProfile::read_only(vec![PathBuf::from("/read")]);
        let manager = ProfileManager::new(initial);

        let current = manager.current().await;
        assert!(matches!(current, crate::PermissionProfile::ReadOnly { .. }));

        manager
            .switch(crate::PermissionProfile::DangerFullAccess)
            .await;
        let current = manager.current().await;
        assert!(matches!(
            current,
            crate::PermissionProfile::DangerFullAccess
        ));

        manager
            .save(
                "test",
                crate::PermissionProfile::read_only(vec![PathBuf::from("/saved")]),
            )
            .await
            .unwrap();
        let loaded = manager.load("test").await.unwrap();
        assert!(loaded.is_some());
    }
}
