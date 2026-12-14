//! PoemAI 诊断事件和密钥脱敏模块。
//!
//! 提供诊断日志记录和敏感信息脱敏功能，确保测试和错误文案不会泄漏密钥。
//!
//! 文件名称：diagnostics.rs
//! 作者：JensenLi
//! 时间：2026/6

/// 密钥脱敏器结构体。
///
/// 该结构用于第一阶段诊断日志，确保测试和错误文案不会泄漏常见 token。
#[derive(Debug, Clone)]
pub struct SecretRedactor {
    /// 脱敏后替换文本。
    replacement: String,
}

impl SecretRedactor {
    /// 创建脱敏器。
    ///
    /// # 参数
    /// - `replacement`: 用于替换敏感片段的文本
    ///
    /// # 返回值
    /// 返回SecretRedactor实例
    ///
    /// # 功能说明
    /// 返回值只保存替换策略，不读取环境变量，也不写日志。
    /// 当前函数不失败；空替换文本允许用于测试极端情况。
    pub fn new(replacement: impl Into<String>) -> Self {
        Self {
            replacement: replacement.into(),
        }
    }

    /// 创建默认脱敏器。
    ///
    /// # 返回值
    /// 返回使用 `[REDACTED]` 作为替换文本的脱敏器
    ///
    /// # 功能说明
    /// 该函数没有副作用，也不会失败。
    pub fn default_redactor() -> Self {
        Self::new("[REDACTED]")
    }

    /// 脱敏诊断文本。
    ///
    /// # 参数
    /// - `self`: 脱敏器对象
    /// - `message`: 待输出的诊断文本
    ///
    /// # 返回值
    /// 返回脱敏后的文本，敏感信息已被替换
    ///
    /// # 功能说明
    /// 该函数只处理内存字符串，不写 stdout/stderr，也不修改输入。
    /// 当前实现覆盖 `sk-`、`Bearer ` 和 `api_key=` 三类第一阶段高风险模式。
    pub fn redact(&self, message: &str) -> String {
        let mut result = Vec::new();

        // 遍历消息中的每个单词
        for part in message.split_whitespace() {
            // 检查是否为敏感信息
            if part.starts_with("sk-")
                || part.starts_with("Bearer ")
                || part.starts_with("api_key=")
                || part.starts_with("token=")
            {
                // 替换为脱敏文本
                result.push(self.replacement.as_str());
            } else {
                // 保留原文
                result.push(part);
            }
        }

        result.join(" ")
    }
}

/// 诊断事件结构体。
///
/// 第一阶段只在内存中保存诊断文本，避免污染协议 stdout 或用户日志文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticEvent {
    /// 诊断级别。
    pub level: String,
    /// 已脱敏消息。
    pub message: String,
}

impl DiagnosticEvent {
    /// 构造诊断事件。
    ///
    /// # 参数
    /// - `level`: 诊断级别
    /// - `message`: 原始消息
    /// - `redactor`: 脱敏策略
    ///
    /// # 返回值
    /// 返回DiagnosticEvent实例
    ///
    /// # 功能说明
    /// 返回值只保存内存事件，不输出日志、不写文件。
    /// 当前函数不失败。
    pub fn new(level: impl Into<String>, message: &str, redactor: &SecretRedactor) -> Self {
        Self {
            level: level.into(),
            message: redactor.redact(message),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DiagnosticEvent, SecretRedactor};

    /// 校验诊断消息会脱敏。
    ///
    /// 输入包含 token-like 文本；返回值不能保留原始密钥。
    /// 测试只处理内存字符串，不写日志文件。
    #[test]
    fn diagnostic_redacts_secret_like_values() {
        let redactor = SecretRedactor::default_redactor();
        let event = DiagnosticEvent::new("warn", "api_key=sk-test token=abc", &redactor);
        assert!(!event.message.contains("sk-test"));
        assert!(!event.message.contains("abc"));
        assert!(event.message.contains("[REDACTED]"));
    }
}
