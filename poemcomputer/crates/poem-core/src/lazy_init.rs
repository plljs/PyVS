//! 延迟初始化模块。
//!
//! 实现模块的延迟加载，减少启动时间和内存占用。
//! 只在需要时才加载和初始化非核心模块。

use std::sync::{Arc, OnceLock};
use std::time::Instant;

/// 全局延迟初始化管理器
pub struct LazyInitManager {
    /// 核心模块（立即加载）
    core_loaded: OnceLock<bool>,
    /// 工具模块（延迟加载）
    tools_loaded: OnceLock<bool>,
    /// MCP模块（延迟加载）
    mcp_loaded: OnceLock<bool>,
    /// Agent模块（延迟加载）
    agent_loaded: OnceLock<bool>,
    /// TUI模块（延迟加载）
    tui_loaded: OnceLock<bool>,
    /// 启动时间记录
    start_time: OnceLock<Instant>,
}

impl LazyInitManager {
    /// 获取全局实例
    pub fn global() -> &'static LazyInitManager {
        static INSTANCE: OnceLock<LazyInitManager> = OnceLock::new();
        INSTANCE.get_or_init(|| LazyInitManager {
            core_loaded: OnceLock::new(),
            tools_loaded: OnceLock::new(),
            mcp_loaded: OnceLock::new(),
            agent_loaded: OnceLock::new(),
            tui_loaded: OnceLock::new(),
            start_time: OnceLock::new(),
        })
    }

    /// 记录启动时间
    pub fn record_start_time(&self) {
        self.start_time.get_or_init(|| Instant::now());
    }

    /// 获取启动时间
    pub fn get_start_time(&self) -> Option<Instant> {
        self.start_time.get().copied()
    }

    /// 初始化核心模块（立即加载）
    pub fn init_core(&self) -> Result<(), LazyInitError> {
        self.core_loaded.get_or_init(|| {
            // 核心模块初始化
            tracing::debug!("Initializing core modules");
            true
        });
        Ok(())
    }

    /// 检查核心模块是否已加载
    pub fn is_core_loaded(&self) -> bool {
        self.core_loaded.get().copied().unwrap_or(false)
    }

    /// 初始化工具模块（延迟加载）
    pub fn init_tools(&self) -> Result<(), LazyInitError> {
        self.tools_loaded.get_or_init(|| {
            tracing::debug!("Initializing tools modules");
            // 工具模块初始化逻辑
            true
        });
        Ok(())
    }

    /// 检查工具模块是否已加载
    pub fn is_tools_loaded(&self) -> bool {
        self.tools_loaded.get().copied().unwrap_or(false)
    }

    /// 初始化MCP模块（延迟加载）
    pub fn init_mcp(&self) -> Result<(), LazyInitError> {
        self.mcp_loaded.get_or_init(|| {
            tracing::debug!("Initializing MCP modules");
            // MCP模块初始化逻辑
            true
        });
        Ok(())
    }

    /// 检查MCP模块是否已加载
    pub fn is_mcp_loaded(&self) -> bool {
        self.mcp_loaded.get().copied().unwrap_or(false)
    }

    /// 初始化Agent模块（延迟加载）
    pub fn init_agent(&self) -> Result<(), LazyInitError> {
        self.agent_loaded.get_or_init(|| {
            tracing::debug!("Initializing agent modules");
            // Agent模块初始化逻辑
            true
        });
        Ok(())
    }

    /// 检查Agent模块是否已加载
    pub fn is_agent_loaded(&self) -> bool {
        self.agent_loaded.get().copied().unwrap_or(false)
    }

    /// 初始化TUI模块（延迟加载）
    pub fn init_tui(&self) -> Result<(), LazyInitError> {
        self.tui_loaded.get_or_init(|| {
            tracing::debug!("Initializing TUI modules");
            // TUI模块初始化逻辑
            true
        });
        Ok(())
    }

    /// 检查TUI模块是否已加载
    pub fn is_tui_loaded(&self) -> bool {
        self.tui_loaded.get().copied().unwrap_or(false)
    }

    /// 获取加载统计信息
    pub fn get_stats(&self) -> LazyInitStats {
        LazyInitStats {
            core_loaded: self.is_core_loaded(),
            tools_loaded: self.is_tools_loaded(),
            mcp_loaded: self.is_mcp_loaded(),
            agent_loaded: self.is_agent_loaded(),
            tui_loaded: self.is_tui_loaded(),
            elapsed_ms: self.start_time.get().map(|t| t.elapsed().as_millis()),
        }
    }
}

/// 延迟初始化统计信息
#[derive(Debug, Clone)]
pub struct LazyInitStats {
    pub core_loaded: bool,
    pub tools_loaded: bool,
    pub mcp_loaded: bool,
    pub agent_loaded: bool,
    pub tui_loaded: bool,
    pub elapsed_ms: Option<u128>,
}

/// 延迟初始化错误
///
/// 错误码占用 poem-core lazy-init 子范围 0xP000Z001–0xP000Z002。每个变体在
/// `#[error(...)]` 展示串中内联错误码，并由 `error_code()` 返回同一稳定字符串。
#[derive(Debug, thiserror::Error)]
pub enum LazyInitError {
    #[error("[0xP000Z001] Module initialization failed: {0}")]
    InitFailed(String),
    #[error("[0xP000Z002] Module not loaded: {0}")]
    NotLoaded(String),
}

impl LazyInitError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    pub fn error_code(&self) -> &'static str {
        match self {
            LazyInitError::InitFailed(_) => "0xP000Z001",
            LazyInitError::NotLoaded(_) => "0xP000Z002",
        }
    }
}

/// 延迟加载包装器
pub struct LazyLoader<T> {
    inner: OnceLock<Arc<T>>,
    init_fn: Box<dyn Fn() -> Result<T, LazyInitError> + Send + Sync>,
}

impl<T> LazyLoader<T> {
    /// 创建延迟加载器
    pub fn new(init_fn: impl Fn() -> Result<T, LazyInitError> + Send + Sync + 'static) -> Self {
        Self {
            inner: OnceLock::new(),
            init_fn: Box::new(init_fn),
        }
    }

    /// 获取实例（首次调用时初始化）
    pub fn get(&self) -> Result<Arc<T>, LazyInitError> {
        // 先尝试获取已存在的值
        if let Some(instance) = self.inner.get() {
            return Ok(instance.clone());
        }

        // 初始化
        let instance = (self.init_fn)()?;
        let arc_instance = Arc::new(instance);

        match self.inner.set(arc_instance.clone()) {
            Ok(()) => Ok(arc_instance),
            Err(_) => self.inner.get().cloned().ok_or_else(|| {
                LazyInitError::InitFailed(
                    "concurrent initialization completed without storing a value".to_string(),
                )
            }),
        }
    }

    /// 检查是否已加载
    pub fn is_loaded(&self) -> bool {
        self.inner.get().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lazy_init_manager() {
        let manager = LazyInitManager::global();
        manager.record_start_time();

        assert!(!manager.is_core_loaded());
        manager.init_core().unwrap();
        assert!(manager.is_core_loaded());

        let stats = manager.get_stats();
        assert!(stats.core_loaded);
        assert!(stats.elapsed_ms.is_some());
    }

    #[test]
    fn test_lazy_loader() {
        let loader = LazyLoader::new(|| Ok(42));

        assert!(!loader.is_loaded());
        let value = loader.get().unwrap();
        assert_eq!(*value, 42);
        assert!(loader.is_loaded());

        // 第二次调用应该返回相同的实例
        let value2 = loader.get().unwrap();
        assert_eq!(*value2, 42);
        assert!(Arc::ptr_eq(&value, &value2));
    }
}
