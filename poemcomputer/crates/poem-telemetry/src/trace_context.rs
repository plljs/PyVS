//! W3C TraceContext 传播模块。
//!
//! 实现 W3C TraceContext 规范，支持跨进程追踪。
//! 解析 TRACEPARENT 环境变量，生成和传播 trace-id 和 span-id。

use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicU64, Ordering};

/// W3C TraceContext 版本。
const TRACE_CONTEXT_VERSION: u8 = 0;

/// Trace-ID 长度（字节）。
const TRACE_ID_LEN: usize = 16;

/// Span-ID 长度（字节）。
const SPAN_ID_LEN: usize = 8;

/// Trace flags 长度（字节）。
const TRACE_FLAGS_LEN: usize = 1;

/// W3C TraceContext。
///
/// 包含 trace-id、parent-span-id 和 trace-flags。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceContext {
    /// Trace ID（16 字节，32 字符 hex）。
    pub trace_id: String,
    /// Parent Span ID（8 字节，16 字符 hex）。
    pub parent_span_id: String,
    /// Trace Flags（1 字节，2 字符 hex）。
    pub trace_flags: String,
    /// Tracestate 条目。
    pub trace_state: Vec<(String, String)>,
}

impl TraceContext {
    /// 创建新的 TraceContext。
    ///
    /// 生成随机的 trace-id 和 span-id。
    pub fn new() -> Self {
        Self {
            trace_id: generate_trace_id(),
            parent_span_id: generate_span_id(),
            trace_flags: "01".to_string(), // sampled
            trace_state: Vec::new(),
        }
    }

    /// 从 TRACEPARENT 环境变量解析。
    ///
    /// 格式: `version-trace-id-parent-id-trace-flags`
    /// 例如: `00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01`
    pub fn from_traceparent(traceparent: &str) -> Option<Self> {
        let parts: Vec<&str> = traceparent.split('-').collect();
        if parts.len() != 4 {
            return None;
        }

        // 验证版本
        let version = parts[0];
        if version.len() != 2 || version != "00" {
            return None;
        }

        // 验证 trace-id
        let trace_id = parts[1];
        if trace_id.len() != 32
            || !is_valid_hex(trace_id)
            || trace_id == "00000000000000000000000000000000"
        {
            return None;
        }

        // 验证 parent-span-id
        let parent_span_id = parts[2];
        if parent_span_id.len() != 16
            || !is_valid_hex(parent_span_id)
            || parent_span_id == "0000000000000000"
        {
            return None;
        }

        // 验证 trace-flags
        let trace_flags = parts[3];
        if trace_flags.len() != TRACE_FLAGS_LEN * 2 || !is_valid_hex(trace_flags) {
            return None;
        }

        Some(Self {
            trace_id: trace_id.to_string(),
            parent_span_id: parent_span_id.to_string(),
            trace_flags: trace_flags.to_string(),
            trace_state: Vec::new(),
        })
    }

    /// 从环境变量自动解析。
    ///
    /// 尝试读取 TRACEPARENT 和 TRACESTATE 环境变量。
    pub fn from_env() -> Option<Self> {
        let traceparent = std::env::var("TRACEPARENT").ok()?;
        let ctx = Self::from_traceparent(&traceparent)?;

        // 解析 TRACESTATE
        let trace_state = if let Ok(state) = std::env::var("TRACESTATE") {
            parse_tracestate(&state)
        } else {
            Vec::new()
        };

        Some(Self { trace_state, ..ctx })
    }

    /// 渲染为 TRACEPARENT 字符串。
    pub fn to_traceparent(&self) -> String {
        format!(
            "{:02x}-{}-{}-{}",
            TRACE_CONTEXT_VERSION, self.trace_id, self.parent_span_id, self.trace_flags
        )
    }

    /// 渲染为 TRACESTATE 字符串。
    pub fn to_tracestate(&self) -> String {
        self.trace_state
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(",")
    }

    /// 创建子 Span。
    ///
    /// 生成新的 span-id，保持相同的 trace-id。
    pub fn child_span(&self) -> Self {
        Self {
            trace_id: self.trace_id.clone(),
            parent_span_id: generate_span_id(),
            trace_flags: self.trace_flags.clone(),
            trace_state: self.trace_state.clone(),
        }
    }

    /// 添加 tracestate 条目。
    ///
    /// `key` 是条目键；`value` 是条目值。
    /// 键必须符合 W3C 规范。
    pub fn add_trace_state(&mut self, key: String, value: String) -> bool {
        if !is_valid_tracestate_key(&key) || !is_valid_tracestate_value(&value) {
            return false;
        }
        // 移除已存在的同名条目
        self.trace_state.retain(|(k, _)| k != &key);
        // 添加到头部
        self.trace_state.insert(0, (key, value));
        true
    }

    /// 判断是否采样。
    pub fn is_sampled(&self) -> bool {
        self.trace_flags == "01"
    }

    /// 设置采样标志。
    pub fn set_sampled(&mut self, sampled: bool) {
        self.trace_flags = if sampled { "01" } else { "00" }.to_string();
    }
}

impl Default for TraceContext {
    fn default() -> Self {
        Self::new()
    }
}

/// 生成随机 trace-id。
fn generate_trace_id() -> String {
    generate_id(TRACE_ID_LEN, b"trace")
}

fn generate_span_id() -> String {
    generate_id(SPAN_ID_LEN, b"span")
}

fn generate_id(length: usize, domain: &[u8]) -> String {
    static SEQUENCE: AtomicU64 = AtomicU64::new(1);
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);

    let mut hasher = Sha256::new();
    hasher.update(timestamp.as_nanos().to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    hasher.update(sequence.to_le_bytes());
    hasher.update(domain);

    let result = hasher.finalize();
    hex_encode(&result[..length])
}

/// 十六进制编码。
fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

/// 验证十六进制字符串。
fn is_valid_hex(s: &str) -> bool {
    s.chars().all(|c| c.is_ascii_hexdigit())
}

/// 解析 TRACESTATE 字符串。
///
/// 格式: `key1=value1,key2=value2,...`
fn parse_tracestate(state: &str) -> Vec<(String, String)> {
    state
        .split(',')
        .filter_map(|entry| {
            let parts: Vec<&str> = entry.splitn(2, '=').collect();
            if parts.len() == 2 {
                Some((parts[0].to_string(), parts[1].to_string()))
            } else {
                None
            }
        })
        .collect()
}

/// 验证 tracestate 键。
///
/// W3C 规范：
/// - 键最多 256 字符
/// - 小写字母、数字、下划线、短横线、点、斜杠、@
/// - 不能以数字开头（除非是 vendor 键）
fn is_valid_tracestate_key(key: &str) -> bool {
    if key.len() > 256 || key.is_empty() {
        return false;
    }

    // vendor 键格式: vendor@key
    if key.contains('@') {
        let parts: Vec<&str> = key.splitn(2, '@').collect();
        if parts.len() != 2 {
            return false;
        }
        return is_valid_vendor_key(parts[0]) && is_valid_system_key(parts[1]);
    }

    is_valid_system_key(key)
}

/// 验证系统键。
fn is_valid_system_key(key: &str) -> bool {
    if key.is_empty() {
        return false;
    }
    // 不能以数字开头
    if key
        .chars()
        .next()
        .is_some_and(|character| character.is_ascii_digit())
    {
        return false;
    }
    key.chars().all(|c| {
        c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-' || c == '.' || c == '/'
    })
}

/// 验证 vendor 键前缀。
fn is_valid_vendor_key(vendor: &str) -> bool {
    if vendor.is_empty() {
        return false;
    }
    vendor
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// 验证 tracestate 值。
///
/// W3C 规范：
/// - 值最多 256 字符
/// - 不能包含逗号或等号
fn is_valid_tracestate_value(value: &str) -> bool {
    if value.len() > 256 || value.is_empty() {
        return false;
    }
    !value.contains(',') && !value.contains('=')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验 TraceContext 创建。
    #[test]
    fn trace_context_creation() {
        let ctx = TraceContext::new();
        assert_eq!(ctx.trace_id.len(), 32);
        assert_eq!(ctx.parent_span_id.len(), 16);
        assert_eq!(ctx.trace_flags.len(), 2);
        assert!(ctx.is_sampled());
    }

    /// 校验 TRACEPARENT 解析。
    #[test]
    fn traceparent_parsing() {
        let traceparent = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
        let ctx = TraceContext::from_traceparent(traceparent).unwrap();
        assert_eq!(ctx.trace_id, "4bf92f3577b34da6a3ce929d0e0e4736");
        assert_eq!(ctx.parent_span_id, "00f067aa0ba902b7");
        assert!(ctx.is_sampled());
    }

    /// 校验无效 TRACEPARENT 拒绝。
    #[test]
    fn invalid_traceparent_rejected() {
        // 版本错误
        assert!(TraceContext::from_traceparent("01-abc-def-01").is_none());
        // 长度错误
        assert!(TraceContext::from_traceparent("00-abc-def-01").is_none());
        // 全零 trace-id
        assert!(
            TraceContext::from_traceparent(
                "00-00000000000000000000000000000000-00f067aa0ba902b7-01"
            )
            .is_none()
        );
    }

    /// 校验 TRACEPARENT 渲染。
    #[test]
    fn traceparent_rendering() {
        let ctx = TraceContext::new();
        let traceparent = ctx.to_traceparent();
        assert!(traceparent.starts_with("00-"));
        assert_eq!(traceparent.len(), 55);
    }

    /// 校验子 Span 创建。
    #[test]
    fn child_span_creation() {
        let parent = TraceContext::new();
        let child = parent.child_span();
        assert_eq!(child.trace_id, parent.trace_id);
        assert_ne!(child.parent_span_id, parent.parent_span_id);
    }

    /// 校验 tracestate 添加。
    #[test]
    fn tracestate_add() {
        let mut ctx = TraceContext::new();
        assert!(ctx.add_trace_state("key".to_string(), "value".to_string()));
        assert_eq!(ctx.trace_state.len(), 1);
        assert_eq!(ctx.trace_state[0].0, "key");
    }

    /// 校验无效 tracestate 键拒绝。
    #[test]
    fn invalid_tracestate_key_rejected() {
        let mut ctx = TraceContext::new();
        // 数字开头
        assert!(!ctx.add_trace_state("123key".to_string(), "value".to_string()));
        // 包含逗号
        assert!(!ctx.add_trace_state("key".to_string(), "val,ue".to_string()));
    }

    /// 校验 TRACESTATE 解析。
    #[test]
    fn tracestate_parsing() {
        let state = "key1=value1,key2=value2";
        let entries = parse_tracestate(state);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0], ("key1".to_string(), "value1".to_string()));
    }

    /// 校验采样标志。
    #[test]
    fn sampled_flag() {
        let mut ctx = TraceContext::new();
        assert!(ctx.is_sampled());
        ctx.set_sampled(false);
        assert!(!ctx.is_sampled());
        assert_eq!(ctx.trace_flags, "00");
    }
}
