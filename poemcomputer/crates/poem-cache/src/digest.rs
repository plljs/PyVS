//! 内容摘要工具。
//!
//! 借鉴 Codex 的 SHA-1 content digest 实现。
//! 用于生成内容哈希缓存键。

use sha1::{Digest, Sha1};

/// 内容哈希。
///
/// SHA-1 哈希值，用于缓存键。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ContentDigest {
    /// 哈希值（20 字节）。
    hash: [u8; 20],
}

impl ContentDigest {
    /// 计算内容的 SHA-1 哈希。
    pub fn from_bytes(bytes: &[u8]) -> Self {
        let mut hasher = Sha1::new();
        hasher.update(bytes);
        let result = hasher.finalize();

        let hash: [u8; 20] = result.into();

        Self { hash }
    }

    /// 计算字符串的 SHA-1 哈希。
    pub fn from_str(s: &str) -> Self {
        Self::from_bytes(s.as_bytes())
    }

    /// 从多个部分计算哈希。
    pub fn from_parts(parts: &[&str]) -> Self {
        let combined = parts.join("\n");
        Self::from_str(&combined)
    }

    /// 获取哈希值。
    pub fn as_bytes(&self) -> &[u8; 20] {
        &self.hash
    }

    /// 获取十六进制表示。
    pub fn to_hex(&self) -> String {
        hex::encode(self.hash)
    }

    /// 获取短哈希（前 12 字符）。
    pub fn to_short_hex(&self) -> String {
        self.to_hex()[..12].to_string()
    }

    /// 从十六进制解析。
    pub fn from_hex(hex: &str) -> Option<Self> {
        let bytes = hex::decode(hex).ok()?;
        let hash: [u8; 20] = bytes.try_into().ok()?;
        Some(Self { hash })
    }
}

impl std::fmt::Display for ContentDigest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.to_hex())
    }
}

/// 缓存键生成器。
///
/// 用于生成基于内容的缓存键。
pub struct CacheKeyGenerator;

impl CacheKeyGenerator {
    /// 生成文件内容缓存键。
    ///
    /// `path` 是文件路径；`content` 是文件内容。
    pub fn for_file_content(path: &str, content: &[u8]) -> String {
        let digest = ContentDigest::from_bytes(content);
        format!("file:{}:{}", path, digest.to_short_hex())
    }

    /// 生成文件路径 + mtime 缓存键。
    ///
    /// `path` 是文件路径；`mtime` 是修改时间。
    pub fn for_file_mtime(path: &str, mtime: i64) -> String {
        format!("file:{}:{}", path, mtime)
    }

    /// 生成 API 响应缓存键。
    ///
    /// `endpoint` 是 API 端点；`params` 是请求参数。
    pub fn for_api_response(endpoint: &str, params: &str) -> String {
        let digest = ContentDigest::from_str(params);
        format!("api:{}:{}", endpoint, digest.to_short_hex())
    }

    /// 生成工具执行缓存键。
    ///
    /// `tool` 是工具名称；`input` 是输入参数。
    pub fn for_tool_execution(tool: &str, input: &str) -> String {
        let digest = ContentDigest::from_str(input);
        format!("tool:{}:{}", tool, digest.to_short_hex())
    }

    /// 生成查询结果缓存键。
    ///
    /// `query` 是查询内容；`context` 是上下文摘要。
    pub fn for_query_result(query: &str, context: &[&str]) -> String {
        let context_digest = ContentDigest::from_parts(context);
        format!("query:{}:{}", query, context_digest.to_short_hex())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_content_digest_basic() {
        let digest = ContentDigest::from_str("hello");
        assert_eq!(digest.to_hex().len(), 40);
        assert_eq!(digest.as_bytes().len(), 20);
    }

    #[test]
    fn test_content_digest_consistency() {
        let d1 = ContentDigest::from_str("test");
        let d2 = ContentDigest::from_str("test");
        assert_eq!(d1, d2);
    }

    #[test]
    fn test_content_digest_different() {
        let d1 = ContentDigest::from_str("test1");
        let d2 = ContentDigest::from_str("test2");
        assert_ne!(d1, d2);
    }

    #[test]
    fn test_content_digest_hex_roundtrip() {
        let digest = ContentDigest::from_str("hello world");
        let hex = digest.to_hex();
        let parsed = ContentDigest::from_hex(&hex).unwrap();
        assert_eq!(digest, parsed);
    }

    #[test]
    fn test_cache_key_generator() {
        let key = CacheKeyGenerator::for_file_content("/path/to/file", b"content");
        assert!(key.starts_with("file:/path/to/file:"));

        let key = CacheKeyGenerator::for_api_response("/api/v1", "param=value");
        assert!(key.starts_with("api:/api/v1:"));

        let key = CacheKeyGenerator::for_tool_execution("grep", "pattern");
        assert!(key.starts_with("tool:grep:"));
    }

    #[test]
    fn test_short_hex() {
        let digest = ContentDigest::from_str("test");
        let short = digest.to_short_hex();
        assert_eq!(short.len(), 12);
    }
}
