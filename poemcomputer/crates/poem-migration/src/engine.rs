//! 迁移引擎模块。
//!
//! 按版本号顺序执行迁移步骤。

use crate::{MigrationError, MigrationPlan};

/// 迁移步骤 trait。
///
/// 所有迁移步骤必须实现此 trait。
pub trait Migration {
    /// 步骤名称。
    fn name(&self) -> &str;

    /// 步骤描述。
    fn description(&self) -> &str;

    /// 执行迁移。
    ///
    /// `dry_run` 是否预演模式。
    fn execute(&self, dry_run: bool) -> Result<(), MigrationError>;

    /// 回滚迁移。
    fn rollback(&self) -> Result<(), MigrationError>;
}

/// 迁移引擎。
///
/// 按版本号顺序执行迁移步骤。
pub struct MigrationEngine {
    /// 迁移计划。
    plan: MigrationPlan,
    /// 已注册的迁移步骤。
    steps: Vec<Box<dyn Migration>>,
    /// 已完成的步骤索引。
    completed: Vec<usize>,
}

impl MigrationEngine {
    /// 创建迁移引擎。
    ///
    /// `plan` 是迁移计划。
    pub fn new(plan: MigrationPlan) -> Self {
        Self {
            plan,
            steps: Vec::new(),
            completed: Vec::new(),
        }
    }

    /// 注册迁移步骤。
    pub fn register(&mut self, step: Box<dyn Migration>) {
        self.steps.push(step);
    }

    /// 执行所有迁移步骤。
    pub fn execute_all(&mut self) -> Result<(), MigrationError> {
        for (i, step) in self.steps.iter().enumerate() {
            if self.plan.dry_run {
                // dry run 模式下只记录不执行
                self.completed.push(i);
                continue;
            }
            step.execute(self.plan.dry_run)?;
            self.completed.push(i);
        }
        Ok(())
    }

    /// 回滚所有已完成的步骤。
    pub fn rollback_all(&mut self) -> Result<(), MigrationError> {
        for &i in self.completed.iter().rev() {
            self.steps[i].rollback()?;
        }
        self.completed.clear();
        Ok(())
    }

    /// 获取已完成步骤数。
    pub fn completed_count(&self) -> usize {
        self.completed.len()
    }

    /// 获取总步骤数。
    pub fn total_count(&self) -> usize {
        self.steps.len()
    }

    /// 渲染引擎状态。
    pub fn render_status(&self) -> String {
        format!(
            "迁移引擎: {}/{}, dry_run={}, plan={}",
            self.completed.len(),
            self.steps.len(),
            self.plan.dry_run,
            self.plan.render_summary()
        )
    }
}

/// 简单迁移步骤实现。
pub struct SimpleMigration {
    /// 步骤名称。
    name: String,
    /// 步骤描述。
    description: String,
    /// 执行函数。
    execute_fn: Box<dyn Fn(bool) -> Result<(), MigrationError>>,
    /// 回滚函数。
    rollback_fn: Box<dyn Fn() -> Result<(), MigrationError>>,
}

impl SimpleMigration {
    /// 创建简单迁移步骤。
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        execute_fn: Box<dyn Fn(bool) -> Result<(), MigrationError>>,
        rollback_fn: Box<dyn Fn() -> Result<(), MigrationError>>,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            execute_fn,
            rollback_fn,
        }
    }
}

impl Migration for SimpleMigration {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn execute(&self, dry_run: bool) -> Result<(), MigrationError> {
        (self.execute_fn)(dry_run)
    }

    fn rollback(&self) -> Result<(), MigrationError> {
        (self.rollback_fn)()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验迁移引擎执行。
    #[test]
    fn migration_engine_execute() {
        let plan = MigrationPlan::new(1, 3, true, "/workspace").unwrap();
        let mut engine = MigrationEngine::new(plan);
        engine.register(Box::new(SimpleMigration::new(
            "step1",
            "测试步骤",
            Box::new(|_| Ok(())),
            Box::new(|| Ok(())),
        )));
        engine.execute_all().unwrap();
        assert_eq!(engine.completed_count(), 1);
    }

    /// 校验迁移引擎回滚。
    #[test]
    fn migration_engine_rollback() {
        let plan = MigrationPlan::new(1, 3, false, "/workspace").unwrap();
        let mut engine = MigrationEngine::new(plan);
        engine.register(Box::new(SimpleMigration::new(
            "step1",
            "测试步骤",
            Box::new(|_| Ok(())),
            Box::new(|| Ok(())),
        )));
        engine.execute_all().unwrap();
        engine.rollback_all().unwrap();
        assert_eq!(engine.completed_count(), 0);
    }

    /// 校验迁移引擎状态。
    #[test]
    fn migration_engine_status() {
        let plan = MigrationPlan::new(1, 3, true, "/workspace").unwrap();
        let engine = MigrationEngine::new(plan);
        let status = engine.render_status();
        assert!(status.contains("迁移引擎"));
    }
}
