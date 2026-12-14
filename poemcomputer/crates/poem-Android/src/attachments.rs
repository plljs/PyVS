//! 手机附件的取回、解密、落盘（协议见手机端 `AttachmentUploader.kt`）。
//!
//! 流程：手机把附件字节按 [`CHUNK_BYTES`] 分块，每块先 base64，再用会话数据密钥
//! （同 [`crate::crypto::encrypt`]：明文是一个 JSON 字符串值）加密，再 base64，
//! 存为 KV `att:<id>:<序号>`；最后写清单 `att:<id>:meta`（同样加密，内容
//! `{name,mime,size,chunks}`）。消息体 `content.attachments:[{id,name,mime,size}]` 只带引用。
//! 电脑端按引用取回分块、解密、拼接、校验大小，落到 `<工作目录>/.poem/attachments/<id>-<文件名>`。
//!
//! 与用户消息文本的内部编码：`ATTACH_PREFIX + 引用JSON + \u{1f} + 正文`，可放在
//! [`crate::session::TARGET_PREFIX`] 编码之后（先拆 target，再拆附件）。

use crate::HappyError;
use crate::crypto;
use crate::http::Http;
use poem_protocol::ContentBlock;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// 单个附件上限（字节）。
pub const MAX_ATTACHMENT_BYTES: u64 = 8 * 1024 * 1024;
/// 每块明文字节数（base64+加密+base64 后约 470KB，低于 512KB）。
pub const CHUNK_BYTES: usize = 256 * 1024;
/// 一条消息最多附件数。
pub const MAX_ATTACHMENTS: usize = 8;
/// 用户消息内部编码里附件引用的前缀。
pub const ATTACH_PREFIX: &str = "\u{1e}att:";
const MAX_NAME_CHARS: usize = 100;

/// 消息体里的附件引用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentRef {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
}

impl AttachmentRef {
    fn to_json(&self) -> Value {
        json!({"id": self.id, "name": self.name, "mime": self.mime, "size": self.size})
    }
}

/// 已落盘的附件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedAttachment {
    pub reference: AttachmentRef,
    pub path: PathBuf,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// 解析消息体 `content.attachments`；缺失、格式不对或 id 不合法的条目被丢弃。
pub fn parse_refs(v: &Value) -> Vec<AttachmentRef> {
    let Some(arr) = v.as_array() else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|a| {
            let id = a["id"].as_str().filter(|s| valid_id(s))?.to_string();
            Some(AttachmentRef {
                id,
                name: a["name"].as_str().unwrap_or("").to_string(),
                mime: a["mime"]
                    .as_str()
                    .unwrap_or("application/octet-stream")
                    .to_string(),
                size: a["size"].as_u64().unwrap_or(0),
            })
        })
        .take(MAX_ATTACHMENTS)
        .collect()
}

/// 把引用编码到文本前面；没有引用就原样返回文本。
pub fn encode_refs(refs: &[AttachmentRef], text: &str) -> String {
    if refs.is_empty() {
        return text.to_string();
    }
    let arr: Vec<Value> = refs.iter().map(AttachmentRef::to_json).collect();
    // JSON 序列化会转义控制字符，所以 \u{1f} 不会出现在 JSON 里。
    format!("{ATTACH_PREFIX}{}\u{1f}{text}", Value::Array(arr))
}

/// 拆出 [`ATTACH_PREFIX`] 编码的附件引用；没有就返回空列表和原文。
pub fn split_attachments(msg: &str) -> (Vec<AttachmentRef>, &str) {
    if let Some((json, text)) = msg
        .strip_prefix(ATTACH_PREFIX)
        .and_then(|r| r.split_once('\u{1f}'))
    {
        if let Ok(v) = serde_json::from_str::<Value>(json) {
            return (parse_refs(&v), text);
        }
    }
    (Vec::new(), msg)
}

/// 清洗文件名：只留最后一段，替换保留字符与控制字符，去掉首尾空格和点，避开 Windows 保留名，限长。
pub fn sanitize_file_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let replaced: String = last
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = replaced.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let mut out: String = trimmed.chars().take(MAX_NAME_CHARS).collect();
    if out.is_empty() {
        return "file".to_string();
    }
    let stem = out.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        out.insert(0, '_');
    }
    out
}

/// 落盘路径：`<dir>/<id>-<清洗后的文件名>`。
pub fn dest_path(dir: &Path, id: &str, name: &str) -> PathBuf {
    dir.join(format!("{id}-{}", sanitize_file_name(name)))
}

/// 附件目录：`<工作目录>/.poem/attachments`。
pub fn attachments_dir(workspace: &Path) -> PathBuf {
    workspace.join(".poem").join("attachments")
}

fn chunk_key(id: &str, i: usize) -> String {
    format!("att:{id}:{i}")
}

fn meta_key(id: &str) -> String {
    format!("att:{id}:meta")
}

/// 批量读 KV 的来源（真实实现走 `POST /v1/kv/bulk`，测试用内存假实现）。
#[allow(async_fn_in_trait)]
pub trait KvSource {
    /// 返回存在的 key 对应的 `(key, value, version)`；缺的 key 不在结果里。
    async fn bulk(&self, keys: &[String]) -> Result<Vec<(String, String, i64)>, HappyError>;
}

impl KvSource for Http {
    async fn bulk(&self, keys: &[String]) -> Result<Vec<(String, String, i64)>, HappyError> {
        let mut all = Vec::new();
        for part in keys.chunks(100) {
            let v = self
                .post_json("/v1/kv/bulk", &json!({"keys": part}))
                .await?;
            for item in v["values"].as_array().into_iter().flatten() {
                if let (Some(k), Some(val)) = (item["key"].as_str(), item["value"].as_str()) {
                    all.push((
                        k.to_string(),
                        val.to_string(),
                        item["version"].as_i64().unwrap_or(0),
                    ));
                }
            }
        }
        Ok(all)
    }
}

/// 取回并落盘全部引用；每个附件各自成败。`key` 是会话数据密钥。
pub async fn fetch_all(
    http: &Http,
    key: &[u8; 32],
    refs: &[AttachmentRef],
    dir: &Path,
) -> Vec<Result<SavedAttachment, HappyError>> {
    let mut out = Vec::new();
    for r in refs {
        out.push(fetch_and_store(http, key, r, dir).await);
    }
    out
}

fn open_string(key: &[u8; 32], b64_cipher: &str) -> Result<String, HappyError> {
    let bytes = crypto::unb64(b64_cipher)?;
    let v = crypto::decrypt(key, &bytes).ok_or_else(|| HappyError::Frame("附件解密失败".into()))?;
    v.as_str()
        .map(str::to_string)
        .ok_or_else(|| HappyError::Frame("附件块格式不对".into()))
}

/// 取回一个附件的全部字节（分块拼接、解密、校验大小）。返回 `(清单里的文件信息, 字节)`。
pub async fn fetch_bytes<S: KvSource>(
    src: &S,
    key: &[u8; 32],
    r: &AttachmentRef,
) -> Result<(AttachmentRef, Vec<u8>), HappyError> {
    let meta_raw = src.bulk(&[meta_key(&r.id)]).await?;
    let (_, meta_val, _) = meta_raw
        .into_iter()
        .find(|(k, _, _)| *k == meta_key(&r.id))
        .ok_or_else(|| HappyError::Http(format!("附件 {} 不存在或还没传完", r.id)))?;
    let meta_json = crypto::decrypt(key, &crypto::unb64(&meta_val)?)
        .ok_or_else(|| HappyError::Frame("附件清单解密失败".into()))?;
    let size = meta_json["size"]
        .as_u64()
        .ok_or_else(|| HappyError::Frame("清单缺 size".into()))?;
    let chunks = meta_json["chunks"]
        .as_u64()
        .ok_or_else(|| HappyError::Frame("清单缺 chunks".into()))? as usize;
    if size > MAX_ATTACHMENT_BYTES {
        return Err(HappyError::Usage(format!(
            "附件超过 {} MB 上限",
            MAX_ATTACHMENT_BYTES / 1024 / 1024
        )));
    }
    if chunks != (size as usize).div_ceil(CHUNK_BYTES) {
        return Err(HappyError::Frame("清单的分块数与大小不符".into()));
    }
    let keys: Vec<String> = (0..chunks).map(|i| chunk_key(&r.id, i)).collect();
    let got = src.bulk(&keys).await?;
    let mut data = Vec::with_capacity(size as usize);
    for k in &keys {
        let (_, val, _) = got
            .iter()
            .find(|(gk, _, _)| gk == k)
            .ok_or_else(|| HappyError::Http(format!("缺少分块 {k}")))?;
        let plain_b64 = open_string(key, val)?;
        data.extend(crypto::unb64(&plain_b64)?);
        if data.len() as u64 > size {
            return Err(HappyError::Frame("附件比清单声明的大".into()));
        }
    }
    if data.len() as u64 != size {
        return Err(HappyError::Frame("附件大小与清单不符".into()));
    }
    let info = AttachmentRef {
        id: r.id.clone(),
        name: meta_json["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(&r.name)
            .to_string(),
        mime: meta_json["mime"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(&r.mime)
            .to_string(),
        size,
    };
    Ok((info, data))
}

/// 取回并写入 `dir`（不存在则创建）。
pub async fn fetch_and_store<S: KvSource>(
    src: &S,
    key: &[u8; 32],
    r: &AttachmentRef,
    dir: &Path,
) -> Result<SavedAttachment, HappyError> {
    let (info, data) = fetch_bytes(src, key, r).await?;
    std::fs::create_dir_all(dir)
        .map_err(|e| HappyError::Usage(format!("无法创建附件目录: {e}")))?;
    let path = dest_path(dir, &info.id, &info.name);
    std::fs::write(&path, &data).map_err(|e| HappyError::Usage(format!("写附件失败: {e}")))?;
    Ok(SavedAttachment {
        reference: info,
        path,
    })
}

fn is_model_image(mime: &str) -> bool {
    matches!(
        mime,
        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
    )
}

/// 把用户文本和已落盘附件合成查询输入：返回 `(prompt, user_content)`。
/// prompt 末尾附本地路径提示；图片同时作为图片块放进 `user_content`（此时 `user_content` 以文本块开头）。
/// 没有图片时 `user_content` 为空（保持原行为，只靠 prompt）。
pub fn compose_query(
    text: &str,
    saved: &[SavedAttachment],
    failures: &[String],
) -> (String, Vec<ContentBlock>) {
    if saved.is_empty() && failures.is_empty() {
        return (text.to_string(), Vec::new());
    }
    let mut prompt = text.to_string();
    if !saved.is_empty() {
        prompt.push_str("\n\n[用户从手机上传了附件，已保存到本机：]");
        for s in saved {
            prompt.push_str(&format!(
                "\n- {} ({}, {} 字节)",
                s.path.display(),
                s.reference.mime,
                s.reference.size
            ));
        }
    }
    for f in failures {
        prompt.push_str(&format!("\n[附件获取失败：{f}]"));
    }
    let mut blocks = Vec::new();
    for s in saved.iter().filter(|s| is_model_image(&s.reference.mime)) {
        if let Ok(bytes) = std::fs::read(&s.path) {
            blocks.push(ContentBlock::Image {
                media_type: s.reference.mime.clone(),
                data: crypto::b64(&bytes),
                detail: None,
            });
        }
    }
    if blocks.is_empty() {
        return (prompt, Vec::new());
    }
    blocks.insert(
        0,
        ContentBlock::Text {
            text: prompt.clone(),
        },
    );
    (prompt, blocks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct Mem(HashMap<String, String>);
    impl KvSource for Mem {
        async fn bulk(&self, keys: &[String]) -> Result<Vec<(String, String, i64)>, HappyError> {
            Ok(keys
                .iter()
                .filter_map(|k| self.0.get(k).map(|v| (k.clone(), v.clone(), 0)))
                .collect())
        }
    }

    const KEY: [u8; 32] = [7u8; 32];

    /// 和手机端 AttachmentUploader 同一套格式。
    fn upload(id: &str, name: &str, mime: &str, data: &[u8], size_claim: Option<u64>) -> Mem {
        let mut m = HashMap::new();
        let chunks: Vec<&[u8]> = data.chunks(CHUNK_BYTES).collect();
        for (i, c) in chunks.iter().enumerate() {
            let sealed = crypto::b64(&crypto::encrypt(&KEY, &Value::String(crypto::b64(c))));
            m.insert(chunk_key(id, i), sealed);
        }
        let meta = json!({"name": name, "mime": mime, "size": size_claim.unwrap_or(data.len() as u64), "chunks": chunks.len()});
        m.insert(meta_key(id), crypto::b64(&crypto::encrypt(&KEY, &meta)));
        Mem(m)
    }

    fn rf(id: &str) -> AttachmentRef {
        AttachmentRef {
            id: id.into(),
            name: "x".into(),
            mime: "text/plain".into(),
            size: 0,
        }
    }

    #[tokio::test]
    async fn multi_chunk_roundtrip() {
        let data: Vec<u8> = (0..CHUNK_BYTES * 2 + 123)
            .map(|i| (i % 251) as u8)
            .collect();
        let kv = upload("a1", "big.bin", "application/octet-stream", &data, None);
        let (info, got) = fetch_bytes(&kv, &KEY, &rf("a1")).await.unwrap();
        assert_eq!(got, data);
        assert_eq!(info.name, "big.bin");
        assert_eq!(info.size, data.len() as u64);
    }

    #[tokio::test]
    async fn wrong_key_and_missing_chunk_fail() {
        let data = vec![1u8; CHUNK_BYTES + 5];
        let kv = upload("a2", "f", "text/plain", &data, None);
        assert!(fetch_bytes(&kv, &[9u8; 32], &rf("a2")).await.is_err());
        let mut kv2 = upload("a3", "f", "text/plain", &data, None);
        kv2.0.remove(&chunk_key("a3", 1));
        assert!(fetch_bytes(&kv2, &KEY, &rf("a3")).await.is_err());
        assert!(fetch_bytes(&kv2, &KEY, &rf("nope")).await.is_err());
    }

    #[tokio::test]
    async fn oversize_is_rejected() {
        let kv = upload(
            "a4",
            "f",
            "text/plain",
            &[1, 2, 3],
            Some(MAX_ATTACHMENT_BYTES + 1),
        );
        assert!(matches!(
            fetch_bytes(&kv, &KEY, &rf("a4")).await,
            Err(HappyError::Usage(_))
        ));
        // 声称的大小与实际不符
        let kv = upload("a5", "f", "text/plain", &[1, 2, 3], Some(10));
        assert!(fetch_bytes(&kv, &KEY, &rf("a5")).await.is_err());
    }

    #[tokio::test]
    async fn stores_file_with_sanitized_name() {
        let kv = upload("a6", "..\\..\\evil:name?.txt", "text/plain", b"hello", None);
        let dir = std::env::temp_dir().join(format!("poem-att-test-{}", std::process::id()));
        let saved = fetch_and_store(&kv, &KEY, &rf("a6"), &dir).await.unwrap();
        assert!(saved.path.starts_with(&dir));
        assert_eq!(
            saved.path.file_name().unwrap().to_str().unwrap(),
            "a6-evil_name_.txt"
        );
        assert_eq!(std::fs::read(&saved.path).unwrap(), b"hello");
        let (prompt, blocks) = compose_query("看这个", &[saved], &[]);
        assert!(prompt.contains("a6-evil_name_.txt"));
        assert!(blocks.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitize_names() {
        assert_eq!(sanitize_file_name("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_file_name("C:\\Users\\me\\a.txt"), "a.txt");
        assert_eq!(sanitize_file_name("C:a.txt"), "C_a.txt");
        assert_eq!(sanitize_file_name("a<b>c|d\"e*f?.txt"), "a_b_c_d_e_f_.txt");
        assert_eq!(sanitize_file_name(".."), "file");
        assert_eq!(sanitize_file_name(""), "file");
        assert_eq!(sanitize_file_name("  . "), "file");
        assert_eq!(sanitize_file_name("con.txt"), "_con.txt");
        assert_eq!(sanitize_file_name("LPT1"), "_LPT1");
        assert_eq!(sanitize_file_name("tab\tname"), "tab_name");
        assert_eq!(
            sanitize_file_name(&"长".repeat(300)).chars().count(),
            MAX_NAME_CHARS
        );
    }

    #[test]
    fn refs_encode_and_coexist_with_target() {
        let refs = parse_refs(&json!([
            {"id": "ab-1", "name": "a.png", "mime": "image/png", "size": 5},
            {"id": "../bad", "name": "x"},
            {"name": "noid"}
        ]));
        assert_eq!(refs.len(), 1);
        let enc = encode_refs(&refs, "正文\n多行");
        assert_eq!(split_attachments(&enc), (refs.clone(), "正文\n多行"));
        let both = format!("{}{}\u{1f}{enc}", crate::session::TARGET_PREFIX, "sess");
        let (target, rest) = crate::session::split_target(&both);
        assert_eq!(target, Some("sess"));
        assert_eq!(split_attachments(rest), (refs, "正文\n多行"));
        assert_eq!(encode_refs(&[], "plain"), "plain");
        assert_eq!(split_attachments("plain"), (vec![], "plain"));
        assert!(parse_refs(&json!("nope")).is_empty());
    }

    #[test]
    fn images_become_content_blocks() {
        let dir = std::env::temp_dir().join(format!("poem-att-img-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("i.png");
        std::fs::write(&p, [1u8, 2, 3]).unwrap();
        let saved = SavedAttachment {
            reference: AttachmentRef {
                id: "i".into(),
                name: "i.png".into(),
                mime: "image/png".into(),
                size: 3,
            },
            path: p,
        };
        let (prompt, blocks) = compose_query("hi", &[saved], &[]);
        assert_eq!(blocks.len(), 2);
        assert!(matches!(&blocks[0], ContentBlock::Text { text } if *text == prompt));
        assert!(
            matches!(&blocks[1], ContentBlock::Image { media_type, data, .. } if media_type == "image/png" && data == "AQID")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
