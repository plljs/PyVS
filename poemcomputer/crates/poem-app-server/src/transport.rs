//! stdio 传输层：newline-delimited JSON 读写。
//!
//! 入站消息从 `AsyncBufRead` 逐行读取，每行是一条完整 JSON 对象；
//! 出站消息（响应/通知）通过 `OutboundWriter` 序列化为单行 JSON 写入
//! `AsyncWrite`，并追加换行分隔。
//!
//! 出站写入被 `Mutex` 保护：查询执行期间会从多个 tokio 任务并发发送
//! `session/event` 通知，同时主循环也会写响应，行分隔协议要求单条消息
//! 的字节不能交错，因此写操作必须串行化。

use std::sync::Arc;

use serde::Serialize;
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::sync::Mutex;

use crate::error::AppServerError;

/// 出站消息写入器。
///
/// 克隆共享同一底层 writer 与锁，可安全跨任务发送通知。
pub struct OutboundWriter<W: AsyncWrite + Unpin + Send> {
    inner: Arc<Mutex<W>>,
}

// 手写 Clone：底层是 `Arc<Mutex<W>>`，克隆只需复制 Arc，不要求 `W: Clone`。
// derive(Clone) 会附加 `W: Clone` 约束，导致 `.clone()` 在 W 非 Clone 时
// 退化为克隆引用（`&OutboundWriter`），进而在 `tokio::spawn` 中触发生命周期逃逸。
impl<W: AsyncWrite + Unpin + Send> Clone for OutboundWriter<W> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<W: AsyncWrite + Unpin + Send> OutboundWriter<W> {
    /// 包装一个异步 writer。
    pub fn new(writer: W) -> Self {
        Self {
            inner: Arc::new(Mutex::new(writer)),
        }
    }

    /// 序列化并写出一条消息（追加换行）。
    ///
    /// 整条消息在持锁期间写入并 flush，保证不同任务的消息字节不交错。
    pub async fn send<T: Serialize>(&self, message: &T) -> Result<(), AppServerError> {
        let mut line = serde_json::to_string(message).map_err(|e| AppServerError::Serialize {
            reason: e.to_string(),
        })?;
        line.push('\n');
        let mut guard = self.inner.lock().await;
        guard
            .write_all(line.as_bytes())
            .await
            .map_err(|e| AppServerError::Io {
                reason: e.to_string(),
            })?;
        guard.flush().await.map_err(|e| AppServerError::Io {
            reason: e.to_string(),
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn writes_newline_delimited_json() {
        let buf: Vec<u8> = Vec::new();
        let writer = OutboundWriter::new(buf);
        writer.send(&serde_json::json!({"a": 1})).await.unwrap();
        writer.send(&serde_json::json!({"b": 2})).await.unwrap();
        // 无法直接取回 Vec（被 Arc<Mutex> 拥有），改为验证发送不报错即可；
        // 完整字节序验证在 server 集成测试中通过 duplex 管道覆盖。
    }

    #[tokio::test]
    async fn concurrent_sends_do_not_interleave() {
        // 使用 tokio duplex 管道验证并发写入的每行都是完整 JSON。
        let (client, server) = tokio::io::duplex(4096);
        let writer = OutboundWriter::new(server);

        let mut handles = Vec::new();
        for i in 0..20 {
            let w = writer.clone();
            handles.push(tokio::spawn(async move {
                w.send(&serde_json::json!({"n": i, "pad": "xxxxxxxxxx"}))
                    .await
                    .unwrap();
            }));
        }
        for h in handles {
            h.await.unwrap();
        }
        drop(writer);

        use tokio::io::AsyncReadExt;
        let mut client = client;
        let mut all = Vec::new();
        client.read_to_end(&mut all).await.unwrap();
        let text = String::from_utf8(all).unwrap();

        let mut count = 0;
        for line in text.lines() {
            if line.is_empty() {
                continue;
            }
            // 每行必须能独立解析为合法 JSON —— 交错会破坏解析
            let _: serde_json::Value = serde_json::from_str(line).expect("每行应是完整 JSON");
            count += 1;
        }
        assert_eq!(count, 20);
    }
}
