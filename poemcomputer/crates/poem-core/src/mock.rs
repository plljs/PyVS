//! PoemAI Mock Core后端模块。
//!
//! 提供用于测试和验证的模拟核心后端实现。
//!
//! 文件名称：mock.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::backend::{CoreBackend, CoreError, QueryStartRequest};
use crate::config::CoreConfigSnapshot;
use crate::diagnostics::{DiagnosticEvent, SecretRedactor};
use crate::permission::{PermissionDecision, PermissionGuard};
use crate::storage::InMemoryEventStore;
use poem_i18n::t_with_params;
use poem_protocol::{
    BackendKind, CoreHelloRequest, CoreHelloResponse, Message, MessageRole, ProtocolVersion,
    QueryEvent,
};

/// 第一阶段 Rust mock core 结构体。
///
/// 该后端用于验证旧 UI/Rust 边界、协议 fixture 和测试链路，不代表真实模型能力。
#[derive(Debug, Clone)]
pub struct MockCoreBackend {
    /// mock core 使用的协议版本。
    protocol_version: ProtocolVersion,
    /// mock core 版本。
    core_version: String,
    /// mock core 暴露给调用方的能力列表。
    capabilities: Vec<String>,
    /// 注入的配置快照。
    config: CoreConfigSnapshot,
    /// 注入的权限守卫。
    permission_guard: PermissionGuard,
    /// 注入的诊断脱敏器。
    redactor: SecretRedactor,
}

impl MockCoreBackend {
    /// 创建第一阶段 mock core。
    ///
    /// # 参数
    /// - `protocol_version`: mock core 使用的协议版本
    /// - `core_version`: 用于握手响应的版本
    ///
    /// # 返回值
    /// 返回MockCoreBackend实例
    ///
    /// # 功能说明
    /// 返回值不读取配置、不连接网络、不启动后台任务。
    /// 该函数不失败；协议版本合法性由调用方构造 `ProtocolVersion` 时保证。
    pub fn new(protocol_version: ProtocolVersion, core_version: impl Into<String>) -> Self {
        let config = CoreConfigSnapshot::poemai_mock_defaults(".");
        Self::new_with_config(protocol_version, core_version, config)
    }

    /// 使用配置快照创建第一阶段 mock core。
    ///
    /// # 参数
    /// - `protocol_version`: mock core 使用的协议版本
    /// - `core_version`: 握手响应版本
    /// - `config`: 调用方注入的结构化配置快照
    ///
    /// # 返回值
    /// 返回MockCoreBackend实例
    ///
    /// # 功能说明
    /// 返回值不读取环境变量、不连接网络、不写文件。
    /// 该函数不失败；配置合法性由 `CoreConfigSnapshot::new` 保证。
    pub fn new_with_config(
        protocol_version: ProtocolVersion,
        core_version: impl Into<String>,
        config: CoreConfigSnapshot,
    ) -> Self {
        let permission_guard = PermissionGuard::new(config.permission_mode.clone());
        Self {
            protocol_version,
            core_version: core_version.into(),
            capabilities: vec![
                "core.hello".to_string(),
                "query.start.mock".to_string(),
                "backend.switch.ready".to_string(),
                "config.snapshot.injected".to_string(),
                "diagnostics.redaction".to_string(),
                "permission.mock-query".to_string(),
                "query.cancel-timeout".to_string(),
                "storage.in-memory-events".to_string(),
            ],
            config,
            permission_guard,
            redactor: SecretRedactor::default_redactor(),
        }
    }

    /// 创建默认 mock core。
    ///
    /// 该函数用于测试和本地 fixture，返回固定协议版本 `1` 和 core 版本 `0.1.0`。
    /// 函数没有外部副作用；如果内置常量非法，会返回 `CoreError::BackendUnavailable`。
    pub fn default_mock() -> Result<Self, CoreError> {
        let protocol_version =
            ProtocolVersion::new("1").map_err(|error| CoreError::BackendUnavailable {
                reason: error.to_string(),
            })?;
        Ok(Self::new(protocol_version, "0.1.0"))
    }

    /// 生成 prompt 诊断事件。
    ///
    /// `prompt` 是用户输入文本；返回值是已经脱敏的诊断事件。
    /// 该函数只生成内存对象，不写 stdout/stderr，也不保存用户 prompt。
    /// 当前函数不失败。
    pub fn diagnostic_for_prompt(&self, prompt: &str) -> DiagnosticEvent {
        DiagnosticEvent::new("debug", prompt, &self.redactor)
    }

    /// 启动 mock 查询并记录到内存事件存储。
    ///
    /// `request` 是查询请求；`store` 是第一阶段内存持久化边界。
    /// 返回值与 `start_query` 相同，同时会把事件追加到内存存储。
    /// 该函数不写磁盘；当查询失败或存储容量不足时返回 `CoreError`。
    pub fn start_query_with_store(
        &self,
        request: QueryStartRequest,
        store: &mut InMemoryEventStore,
    ) -> Result<Vec<QueryEvent>, CoreError> {
        let events = self.start_query(request)?;
        store.append(&events)?;
        Ok(events)
    }

    /// 构造 mock 查询事件。
    ///
    /// `request` 是已经通过取消、超时、权限和输入校验的查询请求。
    /// 返回值是确定性事件列表，方便后续 golden 对照。
    /// 该函数只处理内存数据，不访问网络、不执行工具、不写 transcript。
    fn build_mock_query_events(
        &self,
        request: QueryStartRequest,
    ) -> Result<Vec<QueryEvent>, CoreError> {
        let session_id = request.session_id;
        // mock 文本保持确定性，方便后续 golden fixture 做严格对照。
        let assistant_text = format!("PoemAI mock core received: {}", request.prompt);
        let assistant_message = Message::text(MessageRole::Assistant, assistant_text.clone());

        let events = vec![
            QueryEvent::Started {
                session_id: session_id.clone(),
            },
            QueryEvent::AssistantDelta {
                text: assistant_text,
            },
            QueryEvent::Message {
                message: assistant_message,
            },
            QueryEvent::Finished { session_id },
        ];
        if events.len() > self.config.max_events {
            return Err(CoreError::InvalidRequest {
                reason: t_with_params("mock.eventCountExceedsLimit", &[]),
            });
        }
        Ok(events)
    }
}

impl CoreBackend for MockCoreBackend {
    /// 执行 mock core 握手。
    ///
    /// `request` 是调用方握手输入；返回值声明 mock 后端类型和能力。
    /// 当前实现不根据调用方名称切换行为，也不访问外部资源。
    /// 如果后续协议版本不兼容，将在这里返回 `CoreError::InvalidRequest`。
    fn hello(&self, request: CoreHelloRequest) -> Result<CoreHelloResponse, CoreError> {
        if request.protocol_version.as_str() != self.protocol_version.as_str() {
            return Err(CoreError::InvalidRequest {
                reason: t_with_params(
                    "core.mock.protocolMismatch",
                    &[
                        ("client_version", request.protocol_version.as_str()),
                        ("core_version", self.protocol_version.as_str()),
                    ],
                ),
            });
        }

        Ok(CoreHelloResponse::new(
            self.protocol_version.clone(),
            self.core_version.clone(),
            BackendKind::RustMock,
            self.capabilities.clone(),
        ))
    }

    /// 启动 mock 查询。
    ///
    /// `request` 包含会话 ID 和用户输入；返回值按旧 streaming 方向组织为开始、增量、完整消息、结束。
    /// 当前实现只做确定性回显，不调用真实模型、不执行工具、不写 transcript。
    /// 当用户输入为空或只包含空白时，返回 `CoreError::InvalidRequest`。
    fn start_query(&self, request: QueryStartRequest) -> Result<Vec<QueryEvent>, CoreError> {
        if request.control.cancelled {
            return Err(CoreError::Cancelled);
        }
        if request.control.is_timed_out_before_start() {
            return Err(CoreError::TimedOut {
                reason: t_with_params("mock.timedOutBeforeStart", &[]),
            });
        }
        if let PermissionDecision::Deny { reason } = self.permission_guard.decide_mock_query() {
            return Err(CoreError::PermissionDenied { reason });
        }
        if request.prompt.trim().is_empty() {
            return Err(CoreError::InvalidRequest {
                reason: t_with_params("mock.promptCannotBeEmpty", &[]),
            });
        }

        self.build_mock_query_events(request)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        CoreBackend, CoreConfigSnapshot, CoreError, InMemoryEventStore, PermissionMode,
        QueryControl, QueryStartRequest,
    };
    use poem_protocol::{CoreHelloRequest, MessageRole, ProtocolVersion, QueryEvent, SessionId};
    use std::time::Duration;

    use super::MockCoreBackend;

    /// 校验 mock core 握手成功路径。
    ///
    /// 该测试输入固定协议版本和调用方名称；返回值必须声明 `rust_mock` 后端。
    /// 测试不访问网络、不写文件，也不依赖旧 Node 实现。
    #[test]
    fn hello_returns_mock_capabilities() {
        let backend = MockCoreBackend::default_mock().unwrap();
        let request = CoreHelloRequest::new(ProtocolVersion::new("1").unwrap(), "testkit");
        let response = backend.hello(request).unwrap();

        assert_eq!(response.backend.as_str(), "rust_mock");
        assert!(
            response
                .capabilities
                .iter()
                .any(|item| item == "core.hello")
        );
    }

    /// 校验 mock 查询输出稳定事件。
    ///
    /// 该测试输入固定会话和 prompt；返回值必须包含 started、delta、message、finished。
    /// 测试没有外部副作用，失败表示第一阶段协议事件顺序回归。
    #[test]
    fn query_returns_deterministic_events() {
        let backend = MockCoreBackend::default_mock().unwrap();
        let request = QueryStartRequest::new(SessionId::new("session-test").unwrap(), "你好");
        let events = backend.start_query(request).unwrap();

        assert_eq!(events.len(), 4);
        assert!(matches!(events[0], QueryEvent::Started { .. }));
        assert!(matches!(events[1], QueryEvent::AssistantDelta { .. }));
        assert!(matches!(events[2], QueryEvent::Message { .. }));
        if let QueryEvent::Message { message } = &events[2] {
            assert_eq!(message.role, MessageRole::Assistant);
        }
        assert!(matches!(events[3], QueryEvent::Finished { .. }));
    }

    /// 校验空 prompt 被拒绝。
    ///
    /// 该测试覆盖错误路径；输入为空白字符串时 mock core 不能返回成功事件。
    /// 测试无副作用，不依赖平台环境。
    #[test]
    fn query_rejects_empty_prompt() {
        let backend = MockCoreBackend::default_mock().unwrap();
        let request = QueryStartRequest::new(SessionId::new("session-test").unwrap(), " ");

        assert!(backend.start_query(request).is_err());
    }

    /// 校验取消请求会返回取消错误。
    ///
    /// 输入是带取消控制的查询请求；返回值必须是 `CoreError::Cancelled`。
    /// 测试不启动后台任务，也不依赖异步 runtime。
    #[test]
    fn query_can_be_cancelled_before_start() {
        let backend = MockCoreBackend::default_mock().unwrap();
        let request = QueryStartRequest::new(SessionId::new("session-test").unwrap(), "你好")
            .with_control(QueryControl::cancelled());

        assert!(matches!(
            backend.start_query(request),
            Err(CoreError::Cancelled)
        ));
    }

    /// 校验零超时请求会返回超时错误。
    ///
    /// 输入是零时长超时控制；返回值必须是 `CoreError::TimedOut`。
    /// 测试不读取系统时间，避免不稳定。
    #[test]
    fn query_can_timeout_before_start() {
        let backend = MockCoreBackend::default_mock().unwrap();
        let request = QueryStartRequest::new(SessionId::new("session-test").unwrap(), "你好")
            .with_control(QueryControl::with_timeout(Duration::ZERO));

        assert!(matches!(
            backend.start_query(request),
            Err(CoreError::TimedOut { .. })
        ));
    }

    /// 校验拒绝权限会阻止 mock 查询。
    ///
    /// 输入是 `DenyAll` 配置；返回值必须是权限拒绝错误。
    /// 测试不弹 UI，也不执行工具。
    #[test]
    fn deny_permission_blocks_mock_query() {
        let protocol_version = ProtocolVersion::new("1").unwrap();
        let config = CoreConfigSnapshot::new("PoemAI", ".", 16, PermissionMode::DenyAll).unwrap();
        let backend = MockCoreBackend::new_with_config(protocol_version, "0.1.0", config);
        let request = QueryStartRequest::new(SessionId::new("session-test").unwrap(), "你好");

        assert!(matches!(
            backend.start_query(request),
            Err(CoreError::PermissionDenied { .. })
        ));
    }

    /// 校验事件可以写入内存存储边界。
    ///
    /// 输入是合法查询和足够容量的内存存储；返回值必须写入四个事件。
    /// 测试不写磁盘，也不修改旧 session。
    #[test]
    fn query_events_can_be_recorded_in_memory_store() {
        let backend = MockCoreBackend::default_mock().unwrap();
        let request = QueryStartRequest::new(SessionId::new("session-test").unwrap(), "你好");
        let mut store = InMemoryEventStore::new(8).unwrap();

        let events = backend.start_query_with_store(request, &mut store).unwrap();

        assert_eq!(events.len(), 4);
        assert_eq!(store.len(), 4);
    }

    /// 校验诊断事件会脱敏 prompt。
    ///
    /// 输入包含 token-like 内容；返回值不能包含原始 token。
    /// 测试只生成内存诊断事件。
    #[test]
    fn prompt_diagnostic_is_redacted() {
        let backend = MockCoreBackend::default_mock().unwrap();
        let event = backend.diagnostic_for_prompt("token=secret-value");

        assert!(!event.message.contains("secret-value"));
    }
}
