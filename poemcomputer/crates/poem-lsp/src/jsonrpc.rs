use crate::LspError;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// JSON-RPC ID。
///
/// ID 支持数字和字符串。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum JsonRpcId {
    /// 数字 ID。
    Number(i64),
    /// 字符串 ID。
    String(String),
}

/// JSON-RPC 消息。
///
/// 消息包含 ID、方法和原始参数文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonRpcMessage {
    /// 消息 ID。
    pub id: Option<JsonRpcId>,
    /// 方法名。
    pub method: String,
    /// 参数文本。
    pub params: String,
}

/// JSON-RPC 路由器。
///
/// 路由器保存方法到响应文本的映射，作为后续真实 handler 的可测试边界。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JsonRpcRouter {
    /// 方法表。
    methods: BTreeMap<String, String>,
}

impl JsonRpcRouter {
    /// 注册方法。
    ///
    /// `method` 是方法名；`response` 是固定响应文本。
    pub fn register(&mut self, method: impl Into<String>, response: impl Into<String>) {
        self.methods.insert(method.into(), response.into());
    }

    /// 调度消息。
    ///
    /// `message` 是 JSON-RPC 消息；`cancelled` 和 `timeout` 控制取消超时语义。
    pub fn dispatch(
        &self,
        message: &JsonRpcMessage,
        cancelled: bool,
        timeout: Duration,
    ) -> Result<String, LspError> {
        if cancelled {
            return Err(LspError::Cancelled);
        }
        let started_at = Instant::now();
        let response = self
            .methods
            .get(&message.method)
            .ok_or_else(|| LspError::MethodNotFound {
                method: message.method.clone(),
            })?
            .clone();
        if started_at.elapsed() > timeout {
            return Err(LspError::TimedOut);
        }
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::{JsonRpcMessage, JsonRpcRouter};
    use crate::LspError;
    use std::time::Duration;

    /// 校验 JSON-RPC 路由成功和取消。
    #[test]
    fn router_dispatches_and_cancels() {
        let mut router = JsonRpcRouter::default();
        router.register("initialize", "{}");
        let message = JsonRpcMessage {
            id: None,
            method: "initialize".to_string(),
            params: "{}".to_string(),
        };
        assert_eq!(
            router
                .dispatch(&message, false, Duration::from_secs(1))
                .unwrap(),
            "{}"
        );
        assert!(matches!(
            router.dispatch(&message, true, Duration::from_secs(1)),
            Err(LspError::Cancelled)
        ));
    }
}
