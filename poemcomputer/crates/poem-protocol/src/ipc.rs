//! PoemAI IPC通信类型定义模块。
//!
//! 定义跨进程通信的核心类型，包括后端类型、握手请求和响应。
//!
//! 文件名称：ipc.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::ids::ProtocolVersion;

/// Rust core 后端类型枚举。
///
/// 该枚举用于握手时说明当前连接的是过渡 mock core 还是后续真实 core。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendKind {
    /// 第一阶段允许的 Rust mock core。
    RustMock,
    /// 可调用 provider 和工具注册表的 Rust core。
    RustCore,
    /// 迁移期保留的 Node 旧核心。
    NodeLegacy,
}

impl BackendKind {
    /// 返回协议中使用的后端名称。
    ///
    /// # 参数
    /// - `self`: 后端枚举值
    ///
    /// # 返回值
    /// 返回稳定字符串，供 fixture 和日志对照
    ///
    /// # 功能说明
    /// 该函数没有副作用，也不会失败。
    /// 将后端类型转换为字符串标识符。
    pub fn as_str(&self) -> &'static str {
        match self {
            BackendKind::RustMock => "rust_mock",
            BackendKind::RustCore => "rust_core",
            BackendKind::NodeLegacy => "node_legacy",
        }
    }
}

/// core.hello 请求结构体。
///
/// 旧 UI 或测试工具通过该请求与 Rust core 协商协议版本和能力。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreHelloRequest {
    /// 调用方支持的协议版本。
    pub protocol_version: ProtocolVersion,
    /// 调用方名称，用于诊断和后续兼容分支。
    pub client_name: String,
}

impl CoreHelloRequest {
    /// 构造 core.hello 请求。
    ///
    /// # 参数
    /// - `protocol_version`: 调用方协议版本
    /// - `client_name`: 调用方名称
    ///
    /// # 返回值
    /// 返回CoreHelloRequest实例
    ///
    /// # 功能说明
    /// 返回值只保存结构化输入，不访问网络、不读取配置、不写日志。
    /// 当前函数不失败；协议版本的非空校验由 `ProtocolVersion::new` 完成。
    pub fn new(protocol_version: ProtocolVersion, client_name: impl Into<String>) -> Self {
        Self {
            protocol_version,
            client_name: client_name.into(),
        }
    }
}

/// core.hello 响应结构体。
///
/// Rust core 通过该响应声明自身版本、后端类型和能力列表。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreHelloResponse {
    /// Rust core 使用的协议版本。
    pub protocol_version: ProtocolVersion,
    /// Rust core 当前版本。
    pub core_version: String,
    /// 当前后端类型。
    pub backend: BackendKind,
    /// 当前后端支持的能力列表。
    pub capabilities: Vec<String>,
}

impl CoreHelloResponse {
    /// 构造 core.hello 响应。
    ///
    /// # 参数
    /// - `protocol_version`: 协商后的协议版本
    /// - `core_version`: Rust core 版本
    /// - `backend`: 当前后端类型
    /// - `capabilities`: 稳定能力列表
    ///
    /// # 返回值
    /// 返回CoreHelloResponse实例
    ///
    /// # 功能说明
    /// 返回值不进行外部 IO，也不隐式启用任何能力。
    pub fn new(
        protocol_version: ProtocolVersion,
        core_version: impl Into<String>,
        backend: BackendKind,
        capabilities: Vec<String>,
    ) -> Self {
        Self {
            protocol_version,
            core_version: core_version.into(),
            backend,
            capabilities,
        }
    }
}
