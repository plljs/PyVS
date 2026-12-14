use crate::PluginManifest;
use std::collections::BTreeMap;

/// 缓存驱逐策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EvictionPolicy {
    /// 最近最少使用。
    #[default]
    Lru,
    /// 先进先出。
    Fifo,
    /// 不驱逐。
    None,
}

/// 插件缓存。
///
/// 缓存保存已安装 manifest，支持版本跟踪和驱逐策略。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PluginCache {
    /// 已安装插件表。
    installed: BTreeMap<String, PluginManifest>,
    /// 安装顺序记录。
    install_order: Vec<String>,
    /// 最大缓存容量（0 表示无限）。
    max_capacity: usize,
    /// 驱逐策略。
    eviction_policy: EvictionPolicy,
}

impl PluginCache {
    /// 创建带容量限制的缓存。
    pub fn with_capacity(max_capacity: usize, policy: EvictionPolicy) -> Self {
        Self {
            installed: BTreeMap::new(),
            install_order: Vec::new(),
            max_capacity,
            eviction_policy: policy,
        }
    }

    /// 写入缓存。
    ///
    /// `manifest` 是已安装插件 manifest。如果缓存已满，按策略驱逐。
    pub fn insert(&mut self, manifest: PluginManifest) {
        let id = manifest.id.clone();

        // 如果已存在，先从 install_order 中移除旧位置（LRU更新）
        if self.installed.contains_key(&id) {
            self.install_order.retain(|x| x != &id);
        }

        // 检查容量（插入前检查，已满时驱逐）
        if self.max_capacity > 0 && self.installed.len() >= self.max_capacity {
            // 只有当插入新项时才驱逐（更新已存在的项不驱逐）
            if !self.installed.contains_key(&id) {
                self.evict();
            }
        }

        // 插入新项
        self.installed.insert(id.clone(), manifest);
        self.install_order.push(id);
    }

    /// 查询缓存。
    ///
    /// 对于 LRU 策略，访问时会更新访问顺序。
    pub fn get(&mut self, id: &str) -> Option<&PluginManifest> {
        if self.installed.contains_key(id) {
            // LRU: 将访问的项移到末尾（最近使用）
            if self.eviction_policy == EvictionPolicy::Lru {
                if let Some(pos) = self.install_order.iter().position(|x| x == id) {
                    let item = self.install_order.remove(pos);
                    self.install_order.push(item);
                }
            }
        }
        self.installed.get(id)
    }

    /// 移除指定插件。
    pub fn remove(&mut self, id: &str) -> Option<PluginManifest> {
        self.install_order.retain(|x| x != id);
        self.installed.remove(id)
    }

    /// 列出所有已安装插件。
    pub fn list_all(&self) -> Vec<&PluginManifest> {
        self.installed.values().collect()
    }

    /// 按安装顺序列出。
    pub fn list_in_order(&self) -> Vec<&PluginManifest> {
        self.install_order
            .iter()
            .filter_map(|id| self.installed.get(id))
            .collect()
    }

    /// 已安装数量。
    pub fn len(&self) -> usize {
        self.installed.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.installed.is_empty()
    }

    /// 清空缓存。
    pub fn clear(&mut self) {
        self.installed.clear();
        self.install_order.clear();
    }

    /// 是否包含指定插件。
    pub fn contains(&self, id: &str) -> bool {
        self.installed.contains_key(id)
    }

    /// 检查依赖是否全部满足。
    pub fn check_dependencies(&self, manifest: &PluginManifest) -> Vec<String> {
        let mut missing = Vec::new();
        for (dep_id, min_version) in &manifest.dependencies {
            match self.installed.get(dep_id) {
                None => missing.push(dep_id.clone()),
                Some(installed) => {
                    if !crate::manifest::dependency_version_matches(&installed.version, min_version)
                        .unwrap_or(false)
                    {
                        missing.push(format!("{}>={}", dep_id, min_version));
                    }
                }
            }
        }
        missing
    }

    /// 驱逐一个插件。
    fn evict(&mut self) {
        match self.eviction_policy {
            EvictionPolicy::Lru => {
                // 移动到最后使用的排到前面，驱逐第一个
                if let Some(id) = self.install_order.first().cloned() {
                    self.install_order.remove(0);
                    self.installed.remove(&id);
                }
            }
            EvictionPolicy::Fifo => {
                if let Some(id) = self.install_order.first().cloned() {
                    self.install_order.remove(0);
                    self.installed.remove(&id);
                }
            }
            EvictionPolicy::None => {}
        }
    }

    /// 触碰一个插件（LRU 刷新）。
    pub fn touch(&mut self, id: &str) {
        if self.eviction_policy == EvictionPolicy::Lru {
            self.install_order.retain(|x| x != id);
            self.install_order.push(id.to_string());
        }
    }
}
