//! MCP 会话状态。
//!
//! Session 拥有的 MCP 状态，用于：
//! - 连接服务器生命周期管理
//! - 请求跟踪和取消
//! - 事件流订阅
//! - 清理任务

use parking_lot::Mutex;
use std::collections::HashMap;
use std::time::Instant;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// 会话 ID 类型。
pub type SessionId = String;

/// 服务器状态。
#[derive(Debug, Clone)]
pub struct ServerConnectionStatus {
    /// 服务器名称。
    pub name: String,
    /// 连接状态。
    pub state: ServerConnectionState,
    /// 最后活动时间。
    pub last_activity: Instant,
    /// 工具数量。
    pub tool_count: usize,
    /// 资源数量。
    pub resource_count: usize,
}

/// 服务器连接状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerConnectionState {
    /// 已连接。
    Connected,
    /// 断开连接。
    Disconnected,
    /// 连接失败。
    Failed(String),
    /// 正在重连。
    Reconnecting,
}

/// 请求跟踪器。
#[derive(Debug)]
pub struct RequestTracker {
    /// 请求 ID。
    pub request_id: String,
    /// 取消令牌。
    pub cancel_token: CancellationToken,
    /// 请求开始时间。
    pub started_at: Instant,
    /// 服务器名。
    pub server_name: String,
    /// 工具名（可选）。
    pub tool_name: Option<String>,
}

impl RequestTracker {
    /// 创建跟踪器。
    pub fn new(request_id: String, server_name: String) -> Self {
        Self {
            request_id,
            cancel_token: CancellationToken::new(),
            started_at: Instant::now(),
            server_name,
            tool_name: None,
        }
    }

    /// 设置工具名。
    pub fn with_tool(mut self, tool_name: String) -> Self {
        self.tool_name = Some(tool_name);
        self
    }

    /// 检查是否已取消。
    pub fn is_cancelled(&self) -> bool {
        self.cancel_token.is_cancelled()
    }

    /// 取消请求。
    pub fn cancel(&self) {
        self.cancel_token.cancel();
    }

    /// 请求持续时间。
    pub fn duration(&self) -> std::time::Duration {
        self.started_at.elapsed()
    }
}

/// 事件流订阅。
#[derive(Debug)]
pub struct EventStreamSubscription {
    /// 订阅 ID。
    pub subscription_id: String,
    /// 服务器名。
    pub server_name: String,
    /// 事件类型。
    pub event_type: String,
    /// 取消令牌。
    pub cancel_token: CancellationToken,
}

impl EventStreamSubscription {
    /// 创建订阅。
    pub fn new(subscription_id: String, server_name: String, event_type: String) -> Self {
        Self {
            subscription_id,
            server_name,
            event_type,
            cancel_token: CancellationToken::new(),
        }
    }

    /// 取消订阅。
    pub fn cancel(&self) {
        self.cancel_token.cancel();
    }
}

/// MCP 会话状态。
///
/// Session 拥有的 MCP 状态，用于：
/// - 连接服务器生命周期管理
/// - 请求跟踪和取消
/// - 事件流订阅
/// - 清理任务
#[derive(Debug)]
pub struct McpSessionState {
    /// 会话 ID。
    pub session_id: SessionId,

    /// 已连接的 MCP 服务器。
    pub connected_servers: HashMap<String, ServerConnectionStatus>,

    /// 待处理请求（带取消支持）。
    pub pending_requests: Mutex<HashMap<String, RequestTracker>>,

    /// 事件流订阅。
    pub event_streams: Mutex<Vec<EventStreamSubscription>>,

    /// 清理任务（取消弹性关闭）。
    pub cleanup_tasks: Mutex<Vec<JoinHandle<()>>>,

    /// 会话级别的取消令牌。
    pub session_cancel_token: CancellationToken,

    /// 创建时间。
    pub created_at: Instant,
}

impl McpSessionState {
    /// 创建新的会话状态。
    pub fn new(session_id: SessionId) -> Self {
        Self {
            session_id,
            connected_servers: HashMap::new(),
            pending_requests: Mutex::new(HashMap::new()),
            event_streams: Mutex::new(Vec::new()),
            cleanup_tasks: Mutex::new(Vec::new()),
            session_cancel_token: CancellationToken::new(),
            created_at: Instant::now(),
        }
    }

    /// 注册 MCP 服务器。
    pub fn register_server(&mut self, name: String, tool_count: usize, resource_count: usize) {
        self.connected_servers.insert(
            name.clone(),
            ServerConnectionStatus {
                name,
                state: ServerConnectionState::Connected,
                last_activity: Instant::now(),
                tool_count,
                resource_count,
            },
        );
    }

    /// 移除服务器。
    pub fn remove_server(&mut self, name: &str) {
        self.connected_servers.remove(name);
    }

    /// 更新服务器状态。
    pub fn update_server_state(&mut self, name: &str, state: ServerConnectionState) {
        if let Some(status) = self.connected_servers.get_mut(name) {
            status.state = state;
            status.last_activity = Instant::now();
        }
    }

    /// 检查服务器是否已连接。
    pub fn is_server_connected(&self, name: &str) -> bool {
        self.connected_servers
            .get(name)
            .map(|s| s.state == ServerConnectionState::Connected)
            .unwrap_or(false)
    }

    /// 获取服务器状态。
    pub fn get_server_status(&self, name: &str) -> Option<&ServerConnectionStatus> {
        self.connected_servers.get(name)
    }

    /// 列出所有服务器。
    pub fn list_servers(&self) -> Vec<&ServerConnectionStatus> {
        self.connected_servers.values().collect()
    }

    /// 注册请求。
    pub fn register_request(&self, tracker: RequestTracker) {
        self.pending_requests
            .lock()
            .insert(tracker.request_id.clone(), tracker);
    }

    /// 移除请求。
    pub fn remove_request(&self, request_id: &str) -> Option<RequestTracker> {
        self.pending_requests.lock().remove(request_id)
    }

    /// 取消请求。
    pub fn cancel_request(&self, request_id: &str) -> bool {
        if let Some(tracker) = self.pending_requests.lock().get(request_id) {
            tracker.cancel();
            return true;
        }
        false
    }

    /// 取消所有请求。
    pub fn cancel_all_requests(&self) {
        for tracker in self.pending_requests.lock().values() {
            tracker.cancel();
        }
    }

    /// 待处理请求数量。
    pub fn pending_request_count(&self) -> usize {
        self.pending_requests.lock().len()
    }

    /// 注册事件订阅。
    pub fn register_subscription(&self, subscription: EventStreamSubscription) {
        self.event_streams.lock().push(subscription);
    }

    /// 取消订阅。
    pub fn cancel_subscription(&self, subscription_id: &str) -> bool {
        let streams = self.event_streams.lock();
        for stream in streams.iter() {
            if stream.subscription_id == subscription_id {
                stream.cancel();
                return true;
            }
        }
        false
    }

    /// 取消所有订阅。
    pub fn cancel_all_subscriptions(&self) {
        for stream in self.event_streams.lock().iter() {
            stream.cancel();
        }
    }

    /// 添加清理任务。
    pub fn add_cleanup_task(&self, task: JoinHandle<()>) {
        self.cleanup_tasks.lock().push(task);
    }

    /// 清理会话（取消弹性关闭）。
    ///
    /// 取消所有待处理请求和订阅，执行清理任务。
    pub async fn cleanup(&mut self) {
        // 取消会话级别的令牌
        self.session_cancel_token.cancel();

        // 取消所有待处理请求
        self.cancel_all_requests();

        // 取消所有订阅
        self.cancel_all_subscriptions();

        // 给清理任务一个统一宽限期；超时后必须 abort，不能让会话关闭后继续残留。
        let mut tasks = self.cleanup_tasks.lock().drain(..).collect::<Vec<_>>();
        if tokio::time::timeout(
            std::time::Duration::from_secs(1),
            futures::future::join_all(tasks.iter_mut()),
        )
        .await
        .is_err()
        {
            for task in &tasks {
                task.abort();
            }
            let _ = futures::future::join_all(tasks).await;
        }

        // 清空状态
        self.connected_servers.clear();
        self.pending_requests.lock().clear();
        self.event_streams.lock().clear();
    }

    /// 会话持续时间。
    pub fn session_duration(&self) -> std::time::Duration {
        self.created_at.elapsed()
    }

    /// 检查会话是否已取消。
    pub fn is_cancelled(&self) -> bool {
        self.session_cancel_token.is_cancelled()
    }

    /// 统计信息。
    pub fn stats(&self) -> SessionStats {
        let servers = &self.connected_servers;
        let connected_count = servers
            .values()
            .filter(|s| s.state == ServerConnectionState::Connected)
            .count();
        let total_tools: usize = servers.values().map(|s| s.tool_count).sum();
        let total_resources: usize = servers.values().map(|s| s.resource_count).sum();

        SessionStats {
            session_id: self.session_id.clone(),
            server_count: servers.len(),
            connected_count,
            total_tools,
            total_resources,
            pending_requests: self.pending_request_count(),
            subscriptions: self.event_streams.lock().len(),
            duration: self.session_duration(),
        }
    }
}

/// 会话统计信息。
#[derive(Debug, Clone)]
pub struct SessionStats {
    /// 会话 ID。
    pub session_id: SessionId,
    /// 服务器总数。
    pub server_count: usize,
    /// 已连接数。
    pub connected_count: usize,
    /// 工具总数。
    pub total_tools: usize,
    /// 资源总数。
    pub total_resources: usize,
    /// 待处理请求数。
    pub pending_requests: usize,
    /// 订阅数。
    pub subscriptions: usize,
    /// 会话持续时间。
    pub duration: std::time::Duration,
}

impl std::fmt::Display for SessionStats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "session={}, servers={}, connected={}, tools={}, resources={}, pending={}, subs={}, duration={:.1}s",
            self.session_id,
            self.server_count,
            self.connected_count,
            self.total_tools,
            self.total_resources,
            self.pending_requests,
            self.subscriptions,
            self.duration.as_secs_f64()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn session_state_tracks_servers() {
        let mut state = McpSessionState::new("test-session".to_string());
        state.register_server("github".to_string(), 5, 2);

        assert!(state.is_server_connected("github"));
        assert_eq!(state.list_servers().len(), 1);
    }

    #[test]
    fn session_state_tracks_requests() {
        let state = McpSessionState::new("test".to_string());
        let tracker = RequestTracker::new("req-1".to_string(), "github".to_string())
            .with_tool("create_issue".to_string());

        state.register_request(tracker);
        assert_eq!(state.pending_request_count(), 1);

        state.cancel_request("req-1");
        assert!(state.remove_request("req-1").unwrap().is_cancelled());
    }

    #[test]
    fn session_state_stats() {
        let mut state = McpSessionState::new("test".to_string());
        state.register_server("s1".to_string(), 10, 5);

        let stats = state.stats();
        assert_eq!(stats.server_count, 1);
        assert_eq!(stats.connected_count, 1);
        assert_eq!(stats.total_tools, 10);
        assert_eq!(stats.total_resources, 5);
    }

    #[tokio::test]
    async fn cleanup_aborts_and_joins_tasks_that_ignore_session_cancellation() {
        struct CompletionGuard(Arc<AtomicBool>);
        impl Drop for CompletionGuard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        let stopped = Arc::new(AtomicBool::new(false));
        let task_stopped = stopped.clone();
        let mut state = McpSessionState::new("cleanup-test".to_string());
        state.add_cleanup_task(tokio::spawn(async move {
            let _guard = CompletionGuard(task_stopped);
            std::future::pending::<()>().await;
        }));

        state.cleanup().await;

        assert!(stopped.load(Ordering::SeqCst));
        assert!(state.cleanup_tasks.lock().is_empty());
    }
}
