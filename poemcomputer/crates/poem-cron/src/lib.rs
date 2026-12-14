//! Cron任务调度系统模块。
//!
//! 通过cron表达式实现任务调度，支持周期性任务和一次性提醒。
//!
//! 文件名称：lib.rs
//! 作者：JensenLi
//! 时间：2026/6
//!
//! ## 功能特性
//! - 周期性任务调度
//! - 一次性提醒
//! - 任务持久化
//! - 事件通知

use chrono::{DateTime, Utc};
use cron::Schedule;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, broadcast};
use uuid::Uuid;

/// Cron任务ID。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CronJobId(String);

impl CronJobId {
    /// 创建新的任务ID。
    pub fn new() -> Self {
        Self(Uuid::now_v7().to_string())
    }

    /// 从字符串创建ID。
    pub fn from_string(s: impl Into<String>) -> Self {
        Self(s.into())
    }

    /// 获取ID字符串。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for CronJobId {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for CronJobId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Cron任务定义。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CronJob {
    /// 任务ID。
    pub id: CronJobId,
    /// Cron表达式（标准5字段格式：分 时 日 月 周）。
    pub cron: String,
    /// 每次触发时执行的提示。
    pub prompt: String,
    /// 是否为周期性任务。
    pub recurring: bool,
    /// 创建时间戳。
    pub created_at: DateTime<Utc>,
    /// 下次触发时间（计算值）。
    #[serde(skip)]
    pub next_fire: Option<DateTime<Utc>>,
    /// 是否持久化（重启后保持）。
    pub durable: bool,
}

impl CronJob {
    /// 创建周期性任务。
    pub fn recurring(cron: impl Into<String>, prompt: impl Into<String>) -> Self {
        let mut job = Self {
            id: CronJobId::new(),
            cron: cron.into(),
            prompt: prompt.into(),
            recurring: true,
            created_at: Utc::now(),
            next_fire: None,
            durable: false,
        };
        job.next_fire = job.calculate_next_fire();
        job
    }

    /// 创建一次性任务。
    pub fn one_shot(cron: impl Into<String>, prompt: impl Into<String>) -> Self {
        let mut job = Self {
            id: CronJobId::new(),
            cron: cron.into(),
            prompt: prompt.into(),
            recurring: false,
            created_at: Utc::now(),
            next_fire: None,
            durable: false,
        };
        job.next_fire = job.calculate_next_fire();
        job
    }

    /// 设置持久化。
    pub fn durable(mut self) -> Self {
        self.durable = true;
        self
    }

    /// 计算下次触发时间。
    pub fn calculate_next_fire(&self) -> Option<DateTime<Utc>> {
        let schedule = parse_cron(&self.cron).ok()?;
        let now = Utc::now();
        schedule.after(&now).next()
    }
}

/// Cron调度器事件。
#[derive(Debug, Clone)]
pub enum CronEvent {
    /// 任务已创建。
    JobCreated { job: CronJob },
    /// 任务已删除。
    JobDeleted { id: CronJobId },
    /// 任务已触发。
    JobFired { id: CronJobId, prompt: String },
    /// 任务已过期（周期性任务7天后自动删除）。
    JobExpired { id: CronJobId },
}

/// Cron调度器配置。
#[derive(Debug, Clone)]
pub struct CronSchedulerConfig {
    /// 周期性任务默认过期时间（7天）。
    pub recurring_expiry_days: u64,
    /// 调度器检查间隔。
    pub tick_interval: Duration,
}

impl Default for CronSchedulerConfig {
    fn default() -> Self {
        Self {
            recurring_expiry_days: 7,
            tick_interval: Duration::from_secs(60),
        }
    }
}

/// Cron调度器。
pub struct CronScheduler {
    /// 任务注册表。
    jobs: Arc<Mutex<HashMap<CronJobId, CronJob>>>,
    /// 事件广播器。
    events: broadcast::Sender<CronEvent>,
    /// 配置。
    config: CronSchedulerConfig,
    /// 取消信号。
    cancel_tx: Option<tokio::sync::oneshot::Sender<()>>,
}

impl CronScheduler {
    /// 创建新的调度器。
    pub fn new(config: CronSchedulerConfig) -> Self {
        let (events, _) = broadcast::channel(100);
        Self {
            jobs: Arc::new(Mutex::new(HashMap::new())),
            events,
            config,
            cancel_tx: None,
        }
    }

    /// 创建周期性任务。
    pub async fn create_recurring(
        &self,
        cron: impl Into<String>,
        prompt: impl Into<String>,
    ) -> CronJobId {
        let job = CronJob::recurring(cron, prompt);
        let id = job.id.clone();

        self.jobs.lock().await.insert(id.clone(), job.clone());
        let _ = self.events.send(CronEvent::JobCreated { job });

        id
    }

    /// 创建一次性任务。
    pub async fn create_one_shot(
        &self,
        cron: impl Into<String>,
        prompt: impl Into<String>,
    ) -> CronJobId {
        let job = CronJob::one_shot(cron, prompt);
        let id = job.id.clone();

        self.jobs.lock().await.insert(id.clone(), job.clone());
        let _ = self.events.send(CronEvent::JobCreated { job });

        id
    }

    /// 删除任务。
    pub async fn delete(&self, id: &CronJobId) -> bool {
        let removed = self.jobs.lock().await.remove(id);
        if removed.is_some() {
            let _ = self.events.send(CronEvent::JobDeleted { id: id.clone() });
            true
        } else {
            false
        }
    }

    /// 列出所有任务。
    pub async fn list(&self) -> Vec<CronJob> {
        self.jobs.lock().await.values().cloned().collect()
    }

    /// 获取特定任务。
    pub async fn get(&self, id: &CronJobId) -> Option<CronJob> {
        self.jobs.lock().await.get(id).cloned()
    }

    /// 订阅事件。
    pub fn subscribe(&self) -> broadcast::Receiver<CronEvent> {
        self.events.subscribe()
    }

    /// 启动调度器循环。
    pub async fn start(&mut self) {
        let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
        self.cancel_tx = Some(cancel_tx);

        let jobs = self.jobs.clone();
        let events = self.events.clone();
        let config = self.config.clone();
        let tick_interval = config.tick_interval;

        tokio::spawn(async move {
            let mut interval = tokio::time::interval(tick_interval);
            let mut cancel = cancel_rx;

            loop {
                tokio::select! {
                    _ = interval.tick() => {
                        // 检查需要触发的任务
                        let now = Utc::now();
                        let jobs_to_fire: Vec<(CronJobId, String)> = {
                            let mut jobs_guard = jobs.lock().await;
                            let mut to_fire = Vec::new();
                            let mut to_delete = Vec::new();

                            for (id, job) in jobs_guard.iter_mut() {
                                // 检查是否应该触发
                                if let Some(next) = job.next_fire {
                                    if next <= now {
                                        to_fire.push((id.clone(), job.prompt.clone()));

                                        // 一次性任务触发后删除
                                        if !job.recurring {
                                            to_delete.push(id.clone());
                                        } else {
                                            job.next_fire = parse_cron(&job.cron)
                                                .ok()
                                                .and_then(|schedule| schedule.after(&now).next());
                                        }
                                    }
                                } else {
                                    job.next_fire = job.calculate_next_fire();
                                }

                                // 检查周期性任务过期
                                if job.recurring {
                                    let age = now - job.created_at;
                                    if age.num_days() > config.recurring_expiry_days as i64 {
                                        to_delete.push(id.clone());
                                    }
                                }
                            }

                            // 删除过期/触发的一次性任务
                            for id in to_delete {
                                jobs_guard.remove(&id);
                                let _ = events.send(CronEvent::JobExpired { id });
                            }

                            to_fire
                        };

                        // 触发任务
                        for (id, prompt) in jobs_to_fire {
                            let _ = events.send(CronEvent::JobFired { id, prompt });
                        }
                    }
                    _ = &mut cancel => {
                        break;
                    }
                }
            }
        });
    }

    /// 停止调度器。
    pub async fn stop(&mut self) {
        if let Some(tx) = self.cancel_tx.take() {
            let _ = tx.send(());
        }
    }

    /// 从存储加载任务（持久化任务）。
    pub async fn load_from_storage(&self, jobs_file: &std::path::Path) -> std::io::Result<()> {
        if !jobs_file.exists() {
            return Ok(());
        }

        let content = std::fs::read_to_string(jobs_file)?;
        let stored_jobs: Vec<CronJob> = serde_json::from_str(&content)?;

        for job in stored_jobs {
            if job.durable {
                let mut job = job;
                job.next_fire = job.calculate_next_fire();
                self.jobs.lock().await.insert(job.id.clone(), job);
            }
        }

        Ok(())
    }

    /// 保存持久化任务到存储。
    pub async fn save_to_storage(&self, jobs_file: &std::path::Path) -> std::io::Result<()> {
        let jobs_guard = self.jobs.lock().await;
        let durable_jobs: Vec<CronJob> =
            jobs_guard.values().filter(|j| j.durable).cloned().collect();

        let content = serde_json::to_string(&durable_jobs)?;
        std::fs::write(jobs_file, content)?;

        Ok(())
    }
}

/// 解析并验证cron表达式。
pub fn parse_cron(expr: &str) -> Result<Schedule, String> {
    let fields = expr.split_whitespace().collect::<Vec<_>>();
    let normalized = match fields.len() {
        5 => format!("0 {}", fields.join(" ")),
        6 | 7 => fields.join(" "),
        count => {
            return Err(format!(
                "Invalid cron expression: expected 5, 6, or 7 fields, got {count}"
            ));
        }
    };
    Schedule::from_str(&normalized).map_err(|e| format!("Invalid cron expression: {e}"))
}

/// 从日期时间组件创建一次性cron表达式。
pub fn one_shot_cron(minute: u32, hour: u32, day_of_month: u32, month: u32) -> String {
    format!("{} {} {} {} *", minute, hour, day_of_month, month)
}

/// 创建周期性cron表达式（每N分钟）。
pub fn every_minutes(minutes: u32) -> String {
    format!("*/{} * * * *", minutes)
}

/// 创建周期性cron表达式（每小时）。
pub fn every_hours(hours: u32) -> String {
    format!("0 */{} * * *", hours)
}

/// 创建周期性cron表达式（工作日特定时间）。
pub fn weekdays_at(hour: u32, minute: u32) -> String {
    format!("{} {} * * 1-5", minute, hour)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_cron() {
        assert!(parse_cron("0 9 * * *").is_ok());
        assert!(parse_cron("*/5 * * * *").is_ok());
        assert!(parse_cron("0 */5 * * * *").is_ok());
        assert!(parse_cron("invalid").is_err());
    }

    #[test]
    fn five_field_job_calculates_next_fire() {
        let job = CronJob::recurring("*/5 * * * *", "check");

        assert!(job.next_fire.is_some());
    }

    #[tokio::test]
    async fn scheduler_fires_due_job_and_advances_recurring_schedule() {
        let mut scheduler = CronScheduler::new(CronSchedulerConfig {
            tick_interval: Duration::from_millis(10),
            ..CronSchedulerConfig::default()
        });
        let id = scheduler.create_recurring("* * * * *", "due").await;
        {
            let mut jobs = scheduler.jobs.lock().await;
            jobs.get_mut(&id).unwrap().next_fire = Some(Utc::now() - chrono::Duration::seconds(1));
        }
        let mut events = scheduler.subscribe();

        scheduler.start().await;
        let fired = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if let Ok(CronEvent::JobFired { id: fired_id, .. }) = events.recv().await {
                    break fired_id;
                }
            }
        })
        .await
        .expect("due cron job should fire");
        scheduler.stop().await;

        assert_eq!(fired, id);
        assert!(scheduler.get(&id).await.unwrap().next_fire > Some(Utc::now()));
    }

    #[test]
    fn test_one_shot_cron() {
        let expr = one_shot_cron(30, 14, 28, 2);
        assert_eq!(expr, "30 14 28 2 *");
    }

    #[test]
    fn test_every_minutes() {
        let expr = every_minutes(5);
        assert_eq!(expr, "*/5 * * * *");
    }

    #[tokio::test]
    async fn test_scheduler_create_delete() {
        let scheduler = CronScheduler::new(CronSchedulerConfig::default());

        let id = scheduler
            .create_recurring("0 9 * * *", "Good morning!")
            .await;
        assert!(scheduler.get(&id).await.is_some());

        scheduler.delete(&id).await;
        assert!(scheduler.get(&id).await.is_none());
    }

    #[tokio::test]
    async fn test_scheduler_list() {
        let scheduler = CronScheduler::new(CronSchedulerConfig::default());

        scheduler
            .create_recurring("0 9 * * *", "Morning check")
            .await;
        scheduler
            .create_recurring("0 17 * * *", "Evening check")
            .await;

        let jobs = scheduler.list().await;
        assert_eq!(jobs.len(), 2);
    }
}
