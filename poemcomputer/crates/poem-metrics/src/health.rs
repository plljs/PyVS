//! 健康检查系统。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tokio::sync::RwLock;

/// 健康状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HealthStatus {
    /// 组件状态健康。
    Healthy,
    /// 组件已降级但仍可运行。
    Degraded,
    /// 组件状态不健康。
    Unhealthy,
}

/// 健康检查结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthCheckResult {
    /// 组件名称。
    pub component: String,
    /// 健康状态。
    pub status: HealthStatus,
    /// 可选消息。
    pub message: Option<String>,
    /// 附加详情。
    pub details: HashMap<String, String>,
    /// 检查时间戳。
    pub timestamp: i64,
}

impl HealthCheckResult {
    pub fn healthy(component: impl Into<String>) -> Self {
        Self {
            component: component.into(),
            status: HealthStatus::Healthy,
            message: None,
            details: HashMap::new(),
            timestamp: chrono::Utc::now().timestamp(),
        }
    }

    pub fn degraded(component: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            component: component.into(),
            status: HealthStatus::Degraded,
            message: Some(message.into()),
            details: HashMap::new(),
            timestamp: chrono::Utc::now().timestamp(),
        }
    }

    pub fn unhealthy(component: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            component: component.into(),
            status: HealthStatus::Unhealthy,
            message: Some(message.into()),
            details: HashMap::new(),
            timestamp: chrono::Utc::now().timestamp(),
        }
    }

    pub fn with_detail(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.details.insert(key.into(), value.into());
        self
    }
}

/// 健康检查函数类型。
type HealthCheckFn =
    Box<dyn Fn() -> Pin<Box<dyn Future<Output = HealthCheckResult> + Send>> + Send + Sync>;

/// 健康检查注册表。
pub struct HealthChecker {
    checks: Arc<RwLock<HashMap<String, HealthCheckFn>>>,
}

impl HealthChecker {
    pub fn new() -> Self {
        Self {
            checks: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// 注册一个健康检查。
    pub async fn register<F, Fut>(&self, name: impl Into<String>, check: F)
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = HealthCheckResult> + Send + 'static,
    {
        let name = name.into();
        let check: HealthCheckFn = Box::new(move || Box::pin(check()));
        self.checks.write().await.insert(name, check);
    }

    /// 运行指定的健康检查。
    pub async fn run_check(&self, name: &str) -> Option<HealthCheckResult> {
        let checks = self.checks.read().await;
        if let Some(check) = checks.get(name) {
            Some(check().await)
        } else {
            None
        }
    }

    /// 运行所有健康检查。
    pub async fn run_all(&self) -> Vec<HealthCheckResult> {
        let checks = self.checks.read().await;
        let mut results = Vec::new();

        for (_name, check) in checks.iter() {
            let result = check().await;
            results.push(result);
        }

        results
    }

    /// 获取整体健康状态。
    pub async fn overall_status(&self) -> HealthStatus {
        let results = self.run_all().await;

        if results.is_empty() {
            return HealthStatus::Healthy;
        }

        let has_unhealthy = results.iter().any(|r| r.status == HealthStatus::Unhealthy);
        let has_degraded = results.iter().any(|r| r.status == HealthStatus::Degraded);

        if has_unhealthy {
            HealthStatus::Unhealthy
        } else if has_degraded {
            HealthStatus::Degraded
        } else {
            HealthStatus::Healthy
        }
    }

    /// 获取聚合健康报告。
    pub async fn report(&self) -> HealthReport {
        let results = self.run_all().await;
        let overall = self.calculate_overall(&results);

        HealthReport {
            status: overall,
            checks: results,
            timestamp: chrono::Utc::now().timestamp(),
        }
    }

    fn calculate_overall(&self, results: &[HealthCheckResult]) -> HealthStatus {
        if results.is_empty() {
            return HealthStatus::Healthy;
        }

        let has_unhealthy = results.iter().any(|r| r.status == HealthStatus::Unhealthy);
        let has_degraded = results.iter().any(|r| r.status == HealthStatus::Degraded);

        if has_unhealthy {
            HealthStatus::Unhealthy
        } else if has_degraded {
            HealthStatus::Degraded
        } else {
            HealthStatus::Healthy
        }
    }
}

impl Default for HealthChecker {
    fn default() -> Self {
        Self::new()
    }
}

/// 聚合健康报告。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthReport {
    /// 整体状态。
    pub status: HealthStatus,
    /// 各项检查结果。
    pub checks: Vec<HealthCheckResult>,
    /// 报告时间戳。
    pub timestamp: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_health_checker() {
        let checker = HealthChecker::new();

        checker
            .register("database", || async {
                HealthCheckResult::healthy("database")
            })
            .await;

        let result = checker.run_check("database").await;
        assert!(result.is_some());
        assert_eq!(result.unwrap().status, HealthStatus::Healthy);
    }

    #[tokio::test]
    async fn test_overall_status() {
        let checker = HealthChecker::new();

        checker
            .register("healthy1", || async {
                HealthCheckResult::healthy("healthy1")
            })
            .await;

        checker
            .register("healthy2", || async {
                HealthCheckResult::healthy("healthy2")
            })
            .await;

        let status = checker.overall_status().await;
        assert_eq!(status, HealthStatus::Healthy);
    }
}
