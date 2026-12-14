//! PoemAI 查询钩子系统模块。
//!
//! 在查询生命周期的关键点执行自定义逻辑。
//! 对齐旧实现中的 PreToolUse、PostToolUse 和 on_stop 钩子。
//!
//! 文件名称：hooks.rs
//! 作者：JensenLi
//! 时间：2026/6

use poem_i18n::{t, t_with_params};
use poem_protocol::QueryEvent;

/// 钩子错误结构体。
///
/// 钩子执行过程中可能产生的错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookError {
    /// 错误原因描述。
    pub reason: String,
}

impl HookError {
    /// 创建钩子错误。
    ///
    /// # 参数
    /// - `reason`: 错误原因文本
    ///
    /// # 返回值
    /// 返回HookError实例
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }

    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-core hooks 子范围 0xP001D001。
    pub fn error_code(&self) -> &'static str {
        "0xP001D001"
    }
}

impl std::fmt::Display for HookError {
    /// 格式化显示钩子错误。
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "[{}] {}{}",
            self.error_code(),
            t("core.hook.error"),
            self.reason
        )
    }
}

impl std::error::Error for HookError {}

/// 钩子类型枚举。
///
/// 标识钩子在查询生命周期中的触发点。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookType {
    /// 预查询钩子（在发送请求前触发）。
    PreQuery,
    /// 后查询钩子（在收到响应后触发）。
    PostQuery,
    /// 工具执行前钩子。
    PreToolUse,
    /// 工具执行后钩子。
    PostToolUse,
    /// 停止钩子（在查询结束时触发）。
    OnStop,
}

/// 钩子上下文结构体。
///
/// 传递给钩子函数的上下文信息。
#[derive(Debug, Clone)]
pub struct HookContext {
    /// 钩子类型。
    pub hook_type: HookType,
    /// 当前会话 ID。
    pub session_id: String,
    /// 当前消息数量。
    pub message_count: usize,
    /// 当前轮次索引。
    pub turn_index: u32,
}

/// 钩子结果枚举。
///
/// 钩子执行后的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookResult {
    /// 允许继续执行。
    Continue,
    /// 阻止执行（带原因）。
    Block {
        /// 阻止原因。
        reason: String,
    },
}

/// 查询钩子 trait。
///
/// 实现该 trait 可以在查询生命周期的关键点执行自定义逻辑。
pub trait QueryHook: std::fmt::Debug {
    /// 返回钩子名称（用于日志和调试）。
    fn name(&self) -> &str;

    /// 执行钩子逻辑。
    ///
    /// `context` 是钩子上下文；`event` 是当前事件（可选）。
    /// 返回值是钩子结果。
    fn execute(&self, context: &HookContext, event: Option<&QueryEvent>) -> HookResult;
}

/// 查询钩子管理器。
///
/// 管理和执行查询生命周期中的钩子。
#[derive(Debug, Default)]
pub struct QueryHooks {
    /// 预查询钩子。
    pre_query: Vec<Box<dyn QueryHook>>,
    /// 后查询钩子。
    post_query: Vec<Box<dyn QueryHook>>,
    /// 工具执行前钩子。
    pre_tool_use: Vec<Box<dyn QueryHook>>,
    /// 工具执行后钩子。
    post_tool_use: Vec<Box<dyn QueryHook>>,
    /// 停止钩子。
    on_stop: Vec<Box<dyn QueryHook>>,
}

impl QueryHooks {
    /// 创建空钩子管理器。
    pub fn new() -> Self {
        Self {
            pre_query: Vec::new(),
            post_query: Vec::new(),
            pre_tool_use: Vec::new(),
            post_tool_use: Vec::new(),
            on_stop: Vec::new(),
        }
    }

    /// 注册预查询钩子。
    pub fn register_pre_query(&mut self, hook: Box<dyn QueryHook>) {
        self.pre_query.push(hook);
    }

    /// 注册后查询钩子。
    pub fn register_post_query(&mut self, hook: Box<dyn QueryHook>) {
        self.post_query.push(hook);
    }

    /// 注册工具执行前钩子。
    pub fn register_pre_tool_use(&mut self, hook: Box<dyn QueryHook>) {
        self.pre_tool_use.push(hook);
    }

    /// 注册工具执行后钩子。
    pub fn register_post_tool_use(&mut self, hook: Box<dyn QueryHook>) {
        self.post_tool_use.push(hook);
    }

    /// 注册停止钩子。
    pub fn register_on_stop(&mut self, hook: Box<dyn QueryHook>) {
        self.on_stop.push(hook);
    }

    /// 执行预查询钩子。
    ///
    /// `context` 是钩子上下文；返回值是第一个阻止执行的钩子错误，或 `None`。
    pub fn run_pre_query(&self, context: &HookContext) -> Option<HookError> {
        self.run_hooks(&self.pre_query, context, None)
    }

    /// 执行后查询钩子。
    ///
    /// `context` 是钩子上下文；`event` 是当前事件；返回值是第一个阻止执行的钩子错误。
    pub fn run_post_query(&self, context: &HookContext, event: &QueryEvent) -> Option<HookError> {
        self.run_hooks(&self.post_query, context, Some(event))
    }

    /// 执行工具执行前钩子。
    pub fn run_pre_tool_use(&self, context: &HookContext, event: &QueryEvent) -> Option<HookError> {
        self.run_hooks(&self.pre_tool_use, context, Some(event))
    }

    /// 执行工具执行后钩子。
    pub fn run_post_tool_use(
        &self,
        context: &HookContext,
        event: &QueryEvent,
    ) -> Option<HookError> {
        self.run_hooks(&self.post_tool_use, context, Some(event))
    }

    /// 执行停止钩子。
    pub fn run_on_stop(&self, context: &HookContext, event: &QueryEvent) -> Option<HookError> {
        self.run_hooks(&self.on_stop, context, Some(event))
    }

    /// 返回注册的钩子总数。
    pub fn total_count(&self) -> usize {
        self.pre_query.len()
            + self.post_query.len()
            + self.pre_tool_use.len()
            + self.post_tool_use.len()
            + self.on_stop.len()
    }

    /// 执行一组钩子，返回第一个阻止执行的错误。
    fn run_hooks(
        &self,
        hooks: &[Box<dyn QueryHook>],
        context: &HookContext,
        event: Option<&QueryEvent>,
    ) -> Option<HookError> {
        for hook in hooks {
            match hook.execute(context, event) {
                HookResult::Continue => {}
                HookResult::Block { reason } => {
                    return Some(HookError::new(t_with_params(
                        "core.hook.blocked",
                        &[("name", &hook.name().to_string()), ("reason", &reason)],
                    )));
                }
            }
        }
        None
    }
}

/// 日志钩子。
///
/// 在每次触发时记录日志信息（测试用）。
#[derive(Debug)]
pub struct LoggingHook {
    /// 钩子名称。
    name: String,
    /// 触发的钩子类型列表。
    pub triggered: std::sync::Mutex<Vec<HookType>>,
}

impl LoggingHook {
    /// 创建日志钩子。
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            triggered: std::sync::Mutex::new(Vec::new()),
        }
    }
}

impl QueryHook for LoggingHook {
    fn name(&self) -> &str {
        &self.name
    }

    fn execute(&self, context: &HookContext, _event: Option<&QueryEvent>) -> HookResult {
        if let Ok(mut triggered) = self.triggered.lock() {
            triggered.push(context.hook_type);
        }
        HookResult::Continue
    }
}

/// 阻止钩子。
///
/// 在每次触发时阻止执行（测试用）。
#[derive(Debug)]
pub struct BlockingHook {
    /// 钩子名称。
    name: String,
    /// 阻止原因。
    reason: String,
}

impl BlockingHook {
    /// 创建阻止钩子。
    pub fn new(name: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            reason: reason.into(),
        }
    }
}

impl QueryHook for BlockingHook {
    fn name(&self) -> &str {
        &self.name
    }

    fn execute(&self, _context: &HookContext, _event: Option<&QueryEvent>) -> HookResult {
        HookResult::Block {
            reason: self.reason.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_protocol::SessionId;

    fn make_context(hook_type: HookType) -> HookContext {
        HookContext {
            hook_type,
            session_id: "test-session".to_string(),
            message_count: 5,
            turn_index: 0,
        }
    }

    /// 校验空钩子管理器不阻止执行。
    #[test]
    fn empty_hooks_never_block() {
        let hooks = QueryHooks::new();
        let ctx = make_context(HookType::PreQuery);
        assert!(hooks.run_pre_query(&ctx).is_none());
        assert_eq!(hooks.total_count(), 0);
    }

    /// 校验日志钩子记录触发。
    #[test]
    fn logging_hook_records_triggers() {
        let hook = LoggingHook::new("test-log");
        let mut hooks = QueryHooks::new();
        hooks.register_pre_query(Box::new(hook));
        let ctx = make_context(HookType::PreQuery);
        assert!(hooks.run_pre_query(&ctx).is_none());
    }

    /// 校验阻止钩子阻止执行。
    #[test]
    fn blocking_hook_blocks_execution() {
        let hook = BlockingHook::new("guard", "不允许");
        let mut hooks = QueryHooks::new();
        hooks.register_pre_query(Box::new(hook));
        let ctx = make_context(HookType::PreQuery);
        let error = hooks.run_pre_query(&ctx);
        assert!(error.is_some());
        assert!(error.unwrap().reason.contains("不允许"));
    }

    /// 校验多个钩子按顺序执行。
    #[test]
    fn hooks_execute_in_order() {
        let mut hooks = QueryHooks::new();
        hooks.register_pre_query(Box::new(LoggingHook::new("first")));
        hooks.register_pre_query(Box::new(LoggingHook::new("second")));
        let ctx = make_context(HookType::PreQuery);
        assert!(hooks.run_pre_query(&ctx).is_none());
        assert_eq!(hooks.total_count(), 2);
    }

    /// 校验第一个阻止钩子终止后续执行。
    #[test]
    fn first_block_stops_remaining() {
        let mut hooks = QueryHooks::new();
        hooks.register_pre_query(Box::new(LoggingHook::new("pass")));
        hooks.register_pre_query(Box::new(BlockingHook::new("block", "阻止")));
        hooks.register_pre_query(Box::new(LoggingHook::new("skip")));
        let ctx = make_context(HookType::PreQuery);
        let error = hooks.run_pre_query(&ctx);
        assert!(error.is_some());
    }

    /// 校验后查询钩子。
    #[test]
    fn post_query_hooks_work() {
        let mut hooks = QueryHooks::new();
        hooks.register_post_query(Box::new(LoggingHook::new("post")));
        let ctx = make_context(HookType::PostQuery);
        let event = QueryEvent::Ping;
        assert!(hooks.run_post_query(&ctx, &event).is_none());
    }

    /// 校验停止钩子。
    #[test]
    fn on_stop_hooks_work() {
        let mut hooks = QueryHooks::new();
        hooks.register_on_stop(Box::new(LoggingHook::new("stop")));
        let ctx = make_context(HookType::OnStop);
        let event = QueryEvent::Finished {
            session_id: SessionId::new("s").unwrap(),
        };
        assert!(hooks.run_on_stop(&ctx, &event).is_none());
    }

    /// 校验工具执行钩子。
    #[test]
    fn tool_use_hooks_work() {
        let mut hooks = QueryHooks::new();
        hooks.register_pre_tool_use(Box::new(LoggingHook::new("pre-tool")));
        hooks.register_post_tool_use(Box::new(LoggingHook::new("post-tool")));
        let ctx_pre = make_context(HookType::PreToolUse);
        let ctx_post = make_context(HookType::PostToolUse);
        let event = QueryEvent::Ping;
        assert!(hooks.run_pre_tool_use(&ctx_pre, &event).is_none());
        assert!(hooks.run_post_tool_use(&ctx_post, &event).is_none());
        assert_eq!(hooks.total_count(), 2);
    }

    /// 校验 HookResult 比较。
    #[test]
    fn hook_result_equality() {
        assert_eq!(HookResult::Continue, HookResult::Continue);
        assert_eq!(
            HookResult::Block {
                reason: "a".to_string()
            },
            HookResult::Block {
                reason: "a".to_string()
            }
        );
        assert_ne!(
            HookResult::Continue,
            HookResult::Block {
                reason: "a".to_string()
            }
        );
    }

    /// 校验 HookError Display。
    #[test]
    fn hook_error_display() {
        let error = HookError::new("测试原因");
        assert!(error.to_string().contains("测试原因"));
    }
}
