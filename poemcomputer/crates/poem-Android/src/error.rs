/// 本 crate 的统一错误。
#[derive(Debug, thiserror::Error)]
pub enum HappyError {
    #[error("base64 解码失败: {0}")]
    Base64(String),
    #[error("协议帧非法: {0}")]
    Frame(String),
    #[error("HTTP 错误: {0}")]
    Http(String),
    /// 服务器返回非 2xx;`message` 取自响应体 `{"error": "..."}`。
    #[error("服务器返回 {status}: {message}")]
    Api {
        status: u16,
        message: String,
        /// 机器可读的 `code`(如 `captcha_invalid`、`2fa_required`),响应体没有时为 `None`。
        code: Option<String>,
        /// 完整的响应体 JSON(非 JSON 时为 `Null`),用于取 `challenge` 等附加字段。
        data: serde_json::Value,
    },
    #[error("{0}")]
    Usage(String),
    #[error("凭据错误: {0}")]
    Credentials(String),
    #[error("连接错误: {0}")]
    Socket(String),
    /// 服务器明确拒绝了登录令牌(Socket.IO `44 Invalid authentication token` 等):令牌已被撤销,重试没有意义。
    #[error("登录令牌已失效")]
    TokenRejected,
    #[error("JSON 错误: {0}")]
    Json(#[from] serde_json::Error),
}

impl From<reqwest::Error> for HappyError {
    fn from(e: reqwest::Error) -> Self {
        HappyError::Http(e.to_string())
    }
}
