//! PoemAI 协议ID类型定义模块。
//!
//! 本 crate 定义协议层的标识符类型，包括错误码、版本号、会话ID和工具调用ID。
//!
//! 文件名称：ids.rs
//! 作者：JensenLi
//! 时间：2026/6

use poem_i18n::t;
use std::error::Error;
use std::fmt::{Display, Formatter};

/// 协议层错误。
///
/// 该错误只表达协议对象自身不合法的情况，不包含网络、模型、工具或 UI 错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolError {
    /// 协议版本为空。
    EmptyProtocolVersion,
    /// 会话 ID 为空。
    EmptySessionId,
    /// 工具调用 ID 为空。
    EmptyToolUseId,
    /// 工具名称为空。
    EmptyToolName,
}

impl Display for ProtocolError {
    /// 将协议错误转换为稳定的人类可读文案。
    ///
    /// `self` 是待展示的错误；返回值用于测试断言和 CLI 诊断。
    /// 该函数不访问磁盘、不写日志，也不会吞掉内部错误。
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            ProtocolError::EmptyProtocolVersion => {
                write!(formatter, "[{code}] {}", t("protocol.error.emptyVersion"))
            }
            ProtocolError::EmptySessionId => {
                write!(formatter, "[{code}] {}", t("protocol.error.emptySessionId"))
            }
            ProtocolError::EmptyToolUseId => {
                write!(formatter, "[{code}] {}", t("protocol.error.emptyToolUseId"))
            }
            ProtocolError::EmptyToolName => {
                write!(formatter, "[{code}] {}", t("protocol.error.emptyToolName"))
            }
        }
    }
}

impl ProtocolError {
    /// 返回稳定的错误码，用于跨语言诊断与 i18n 映射。
    pub fn error_code(&self) -> &'static str {
        match self {
            ProtocolError::EmptyProtocolVersion => "protocol.emptyVersion",
            ProtocolError::EmptySessionId => "protocol.emptySessionId",
            ProtocolError::EmptyToolUseId => "protocol.emptyToolUseId",
            ProtocolError::EmptyToolName => "protocol.emptyToolName",
        }
    }

    /// 返回稳定的 i18n 翻译 key。
    pub fn message_key(&self) -> &'static str {
        match self {
            ProtocolError::EmptyProtocolVersion => "protocol.errors.emptyVersion",
            ProtocolError::EmptySessionId => "protocol.errors.emptySessionId",
            ProtocolError::EmptyToolUseId => "protocol.errors.emptyToolUseId",
            ProtocolError::EmptyToolName => "protocol.errors.emptyToolName",
        }
    }
}

impl Error for ProtocolError {}

/// 协议版本。
///
/// 该类型用于握手时声明 IPC 对象版本，避免裸字符串在核心边界扩散。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProtocolVersion(String);

impl ProtocolVersion {
    /// 默认 v1 协议版本。
    pub const V1: Self = Self(String::new());

    /// 构造协议版本。
    ///
    /// # 参数
    /// - `value`: 调用方传入的版本字符串
    ///
    /// # 返回值
    /// 成功返回Ok(ProtocolVersion)，失败返回ProtocolError::EmptyProtocolVersion
    ///
    /// # 功能说明
    /// 该函数不做语义版本解析，只保证协议字段不为空。
    pub fn new(value: impl Into<String>) -> Result<Self, ProtocolError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(ProtocolError::EmptyProtocolVersion);
        }
        Ok(Self(value))
    }

    /// 返回协议版本字符串。
    ///
    /// # 参数
    /// - `self`: 已经校验过的版本对象
    ///
    /// # 返回值
    /// 返回协议版本字符串，V1常量返回"1"
    ///
    /// # 功能说明
    /// 该函数没有副作用，也不会失败。
    pub fn as_str(&self) -> &str {
        if self.0.is_empty() { "1" } else { &self.0 }
    }
}

impl serde::Serialize for ProtocolVersion {
    /// 序列化协议版本。
    ///
    /// # 功能说明
    /// `V1` 常量内部使用空字符串编码，协议输出必须保持稳定的 `"1"`。
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> serde::Deserialize<'de> for ProtocolVersion {
    /// 反序列化协议版本，并复用构造函数的非空校验。
    ///
    /// # 参数
    /// - `deserializer`: 反序列化器
    ///
    /// # 返回值
    /// 成功返回Ok(ProtocolVersion)，失败返回serde错误
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = <String as serde::Deserialize>::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

/// 会话 ID。
///
/// 该类型对应旧实现中的 session 标识，后续读写 transcript 时必须保持稳定。
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct SessionId(String);

impl SessionId {
    /// 生成内部会话标识符，不进行可能失败的构造函数调用。
    pub fn generated() -> Self {
        Self(format!("session_{}", uuid::Uuid::new_v4()))
    }

    /// 构造会话 ID。
    ///
    /// # 参数
    /// - `value`: 旧实现或测试夹具传入的会话 ID
    ///
    /// # 返回值
    /// 成功返回Ok(SessionId)，失败返回ProtocolError::EmptySessionId
    ///
    /// # 功能说明
    /// 该函数不访问文件系统，也不验证 ID 是否真实存在。
    pub fn new(value: impl Into<String>) -> Result<Self, ProtocolError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(ProtocolError::EmptySessionId);
        }
        Ok(Self(value))
    }

    /// 返回会话 ID 字符串。
    ///
    /// # 参数
    /// - `self`: 已经校验过的会话 ID
    ///
    /// # 返回值
    /// 返回会话 ID 字符串
    ///
    /// # 功能说明
    /// 该函数没有副作用，也不会失败。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 工具调用 ID。
///
/// 该类型用于关联 tool_use 与 tool_result，避免核心逻辑使用裸字符串传递关键 ID。
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct ToolUseId(String);

impl ToolUseId {
    /// 生成新的工具调用 ID。
    ///
    /// 该构造器直接封装 UUID v4，供错误恢复和内部工具调用使用，避免调用方
    /// 对已知非空的 UUID 字符串重复 `unwrap` 协议校验结果。
    pub fn generated() -> Self {
        Self(format!("toolu_{}", uuid::Uuid::new_v4()))
    }

    /// 构造工具调用 ID。
    ///
    /// # 参数
    /// - `value`: 模型或 fixture 提供的工具调用 ID
    ///
    /// # 返回值
    /// 成功返回Ok(ToolUseId)，失败返回ProtocolError::EmptyToolUseId
    ///
    /// # 功能说明
    /// 该函数不检查工具是否存在，只检查协议 ID 是否可用于配对。
    pub fn new(value: impl Into<String>) -> Result<Self, ProtocolError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(ProtocolError::EmptyToolUseId);
        }
        Ok(Self(value))
    }

    /// 返回工具调用 ID 字符串。
    ///
    /// # 参数
    /// - `self`: 已经校验过的工具调用 ID
    ///
    /// # 返回值
    /// 返回工具调用 ID 字符串
    ///
    /// # 功能说明
    /// 该函数没有副作用，也不会失败。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::{ProtocolError, ProtocolVersion, SessionId, ToolUseId};

    /// 校验非空 ID 可以正常构造。
    ///
    /// 该测试覆盖协议边界的成功路径；输入是固定字符串，返回值应保留原始内容。
    /// 测试不访问外部资源，失败只代表本地校验逻辑回归。
    #[test]
    fn accepts_non_empty_ids() {
        assert_eq!(ProtocolVersion::new("1").unwrap().as_str(), "1");
        assert_eq!(SessionId::new("session-a").unwrap().as_str(), "session-a");
        assert_eq!(ToolUseId::new("tool-a").unwrap().as_str(), "tool-a");
    }

    #[test]
    fn generated_tool_use_ids_are_non_empty_and_unique() {
        let first = ToolUseId::generated();
        let second = ToolUseId::generated();
        assert!(!first.as_str().trim().is_empty());
        assert_ne!(first, second);
    }

    /// 校验空 ID 会被拒绝。
    ///
    /// 该测试覆盖协议边界的错误路径；输入是空白字符串，返回值必须是明确错误。
    /// 测试没有副作用，也不依赖平台行为。
    #[test]
    fn rejects_empty_ids() {
        assert_eq!(
            ProtocolVersion::new(" ").unwrap_err(),
            ProtocolError::EmptyProtocolVersion
        );
        assert_eq!(
            SessionId::new("").unwrap_err(),
            ProtocolError::EmptySessionId
        );
        assert_eq!(
            ToolUseId::new("\t").unwrap_err(),
            ProtocolError::EmptyToolUseId
        );
    }
}
