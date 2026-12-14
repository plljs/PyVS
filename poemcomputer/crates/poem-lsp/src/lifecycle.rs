use crate::{JsonRpcId, JsonRpcMessage, LspError, TextDocument};
use poem_i18n::{t, t_with_params};
use std::collections::BTreeMap;

/// LSP 生命周期状态。
///
/// 状态用于保证 initialize、文档打开、文档变更和 shutdown 的顺序。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspLifecycle {
    /// 是否已经初始化。
    pub initialized: bool,
    /// 是否已经关闭。
    pub shutdown: bool,
    /// 已打开文档。
    pub documents: BTreeMap<String, TextDocument>,
}

impl LspLifecycle {
    /// 创建 LSP 生命周期。
    ///
    /// 返回值未初始化且没有打开文档。
    pub fn new() -> Self {
        Self {
            initialized: false,
            shutdown: false,
            documents: BTreeMap::new(),
        }
    }

    /// 处理 initialize。
    ///
    /// 返回值是 JSON-RPC 响应消息；重复初始化返回输入错误。
    pub fn initialize(&mut self, id: JsonRpcId) -> Result<JsonRpcMessage, LspError> {
        if self.initialized {
            return Err(LspError::InvalidInput {
                reason: t("lsp.lifecycle.alreadyInitialized"),
            });
        }
        self.initialized = true;
        Ok(JsonRpcMessage {
            id: Some(id),
            method: "initialize/result".to_string(),
            params: "{\"capabilities\":{}}".to_string(),
        })
    }

    /// 打开文档。
    ///
    /// `document` 是文本文件快照；函数要求服务已经初始化且未关闭。
    pub fn did_open(&mut self, document: TextDocument) -> Result<(), LspError> {
        self.ensure_running()?;
        self.documents.insert(document.uri.clone(), document);
        Ok(())
    }

    /// 更新文档内容。
    ///
    /// `uri` 是文档 URI；`text` 是新文本；返回值表示更新是否成功。
    pub fn did_change(&mut self, uri: &str, text: impl Into<String>) -> Result<(), LspError> {
        self.ensure_running()?;
        let document = self
            .documents
            .get_mut(uri)
            .ok_or_else(|| LspError::InvalidInput {
                reason: t_with_params("lsp.lifecycle.documentNotOpen", &[("uri", uri)]),
            })?;
        document.text = text.into();
        Ok(())
    }

    /// 处理 shutdown。
    ///
    /// 返回值是 JSON-RPC 响应消息；关闭后不再允许文档变更。
    pub fn shutdown(&mut self, id: JsonRpcId) -> Result<JsonRpcMessage, LspError> {
        self.ensure_running()?;
        self.shutdown = true;
        Ok(JsonRpcMessage {
            id: Some(id),
            method: "shutdown/result".to_string(),
            params: "null".to_string(),
        })
    }

    /// 确保 LSP 可运行。
    ///
    /// 返回值用于阻止未初始化或已关闭状态继续处理文档。
    fn ensure_running(&self) -> Result<(), LspError> {
        if !self.initialized {
            return Err(LspError::InvalidInput {
                reason: t("lsp.lifecycle.notInitialized"),
            });
        }
        if self.shutdown {
            return Err(LspError::InvalidInput {
                reason: t("lsp.lifecycle.closed"),
            });
        }
        Ok(())
    }
}

impl Default for LspLifecycle {
    /// 创建默认生命周期。
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::LspLifecycle;
    use crate::{JsonRpcId, TextDocument};

    /// 校验 LSP 生命周期顺序。
    #[test]
    fn lifecycle_handles_initialize_change_shutdown() {
        let mut lifecycle = LspLifecycle::new();
        lifecycle.initialize(JsonRpcId::Number(1)).unwrap();
        lifecycle
            .did_open(TextDocument::new("file:///a.rs", "rust", "fn main() {}").unwrap())
            .unwrap();
        lifecycle
            .did_change("file:///a.rs", "fn main(){ }")
            .unwrap();
        assert_eq!(
            lifecycle.documents.get("file:///a.rs").unwrap().text,
            "fn main(){ }"
        );
        lifecycle.shutdown(JsonRpcId::Number(2)).unwrap();
        assert!(lifecycle.did_change("file:///a.rs", "").is_err());
    }
}
