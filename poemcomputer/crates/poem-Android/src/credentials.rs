//! 配对后得到的凭据及其持久化。
//!
//! 安全：文件含服务器 token 与密钥材料。Unix 下设 0600；Windows 保存后通过 `icacls` 去除
//! 继承 ACL 并只授予当前用户。当前写入后才收紧权限，文件系统上的短暂暴露窗口仍待消除。

use crate::{HappyError, crypto};
use crypto_box::PublicKey;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Credentials {
    pub server_url: String,
    pub token: String,
    /// 手机的内容公钥（base64），用于封装会话 dataKey。
    pub content_public_key: String,
    /// 机器级 dataKey（base64，本地随机）。
    pub machine_key: String,
    /// 模型同步密钥（base64）。旧凭据没有此字段，需重新登录才能启用模型同步。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_key: Option<String>,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("server_url", &"[redacted]")
            .field("token", &"[redacted]")
            .field("content_public_key", &"[redacted]")
            .field("machine_key", &"[redacted]")
            .field("sync_key", &self.sync_key.as_ref().map(|_| "[redacted]"))
            .finish()
    }
}

impl Credentials {
    pub fn new(
        server_url: &str,
        token: &str,
        content_pub: [u8; 32],
        machine_key: [u8; 32],
    ) -> Self {
        Self {
            server_url: server_url.trim_end_matches('/').to_string(),
            token: token.to_string(),
            content_public_key: crypto::b64(&content_pub),
            machine_key: crypto::b64(&machine_key),
            sync_key: None,
        }
    }

    /// 解出 32 字节同步密钥;没有或格式不对返回 `None`。
    pub fn sync_key_bytes(&self) -> Option<[u8; 32]> {
        crypto::unb64(self.sync_key.as_deref()?)
            .ok()?
            .try_into()
            .ok()
    }

    pub fn content_pub(&self) -> Result<PublicKey, HappyError> {
        let b = crypto::unb64(&self.content_public_key)?;
        let arr: [u8; 32] = b
            .try_into()
            .map_err(|_| HappyError::Credentials("content_public_key 长度不是 32".into()))?;
        Ok(PublicKey::from(arr))
    }

    /// 默认存放位置：`<data_dir>/poem/happy/credentials.json`。
    /// 凭据文件位置。环境变量 `POEM_HAPPY_HOME` 非空时用它(目录),方便联调和多账号隔离;
    /// 否则是用户数据目录下的 `poem/happy/credentials.json`。
    pub fn default_path() -> Option<PathBuf> {
        if let Some(home) = std::env::var_os("POEM_HAPPY_HOME").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(home).join("credentials.json"));
        }
        dirs::data_dir().map(|d| d.join("poem").join("happy").join("credentials.json"))
    }

    /// 服务器续期了令牌:只在磁盘上的凭据令牌正好是 [old] 时换成 [new](别的进程/登录已经换过就不动),写回文件。
    /// 返回是否真的换了。
    pub fn renew_token_on_disk(path: &Path, old: &str, new: &str) -> bool {
        let Ok(mut c) = Self::load(path) else {
            return false;
        };
        if c.token != old {
            return false;
        }
        c.token = new.to_string();
        c.save(path).is_ok()
    }

    pub fn save(&self, path: &Path) -> Result<(), HappyError> {
        let io = |e: std::io::Error| HappyError::Credentials(e.to_string());
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
        let file = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let metadata = std::fs::symlink_metadata(path).map_err(io)?;
                if !metadata.file_type().is_file() {
                    return Err(HappyError::Credentials(
                        "凭据路径不是普通文件，拒绝覆盖".into(),
                    ));
                }
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(path)
                    .map_err(io)?
            }
            Err(error) => return Err(io(error)),
        };
        // Tighten access while the file is still empty (new credentials) or
        // before replacing its contents (existing credentials).
        restrict_to_owner(path)?;
        file.set_len(0).map_err(io)?;
        let mut file = file;
        use std::io::Write;
        file.write_all(&serde_json::to_vec_pretty(self)?)
            .map_err(io)?;
        file.sync_all().map_err(io)
    }

    pub fn load(path: &Path) -> Result<Self, HappyError> {
        let bytes = std::fs::read(path).map_err(|e| HappyError::Credentials(e.to_string()))?;
        let mut c: Self = serde_json::from_slice(&bytes)?;
        c.content_pub()?; // 提前校验
        // 旧版本保存的是服务器 IP 地址；同一台服务器，令牌照常有效，只换成官方域名（下次保存时落盘）。
        c.server_url = canonical_server(&c.server_url);
        Ok(c)
    }
}

/// 早期版本把服务器 IP 写死成默认地址；现在统一用域名（云服务器只开放 27197，HTTPS 与 HTTP 共用）。
const LEGACY_SERVERS: [&str; 1] = ["http://43.226.62.254:27197"];
pub const OFFICIAL_SERVER: &str = "https://www.poemai.top:27197";

/// 把旧的 IP 地址换成官方域名；其他地址（用户自建服务器）原样保留。
pub fn canonical_server(server: &str) -> String {
    let trimmed = server.trim().trim_end_matches('/');
    if LEGACY_SERVERS
        .iter()
        .any(|old| old.eq_ignore_ascii_case(trimmed))
    {
        OFFICIAL_SERVER.to_string()
    } else {
        server.to_string()
    }
}

/// 只允许当前用户读写凭据文件。失败即报错：凭据含服务器 token，宁可登录失败也不留宽松权限。
fn restrict_to_owner(path: &Path) -> Result<(), HappyError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| HappyError::Credentials(e.to_string()))
    }
    #[cfg(windows)]
    {
        // 去掉继承的 ACL，只授予当前用户完全控制。
        let user = std::env::var("USERNAME")
            .map_err(|_| HappyError::Credentials("无法确定当前用户名 (USERNAME)".into()))?;
        use std::os::windows::process::CommandExt;
        let out = std::process::Command::new("icacls")
            .creation_flags(0x0800_0000)
            .arg(path)
            .args(["/inheritance:r", "/grant:r"])
            .arg(format!("{user}:F"))
            .output()
            .map_err(|e| HappyError::Credentials(format!("运行 icacls 失败: {e}")))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(HappyError::Credentials(format!(
                "icacls 收紧权限失败: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )))
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_load_roundtrip() {
        let dir =
            std::env::temp_dir().join(format!("poem-android-test-{}", crate::envelope::new_id()));
        let path = dir.join("c.json");
        let c = Credentials::new("https://example.com/", "tok", [1; 32], [2; 32]);
        assert_eq!(c.server_url, "https://example.com");
        c.save(&path).unwrap();
        assert_eq!(Credentials::load(&path).unwrap(), c);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn old_credentials_json_has_no_sync_key() {
        let json = format!(
            r#"{{"server_url":"http://x","token":"t","content_public_key":"{}","machine_key":"{}"}}"#,
            crypto::b64(&[1; 32]),
            crypto::b64(&[2; 32])
        );
        let c: Credentials = serde_json::from_str(&json).unwrap();
        assert_eq!(c.sync_key, None);
        assert_eq!(c.sync_key_bytes(), None);
    }

    #[test]
    fn rejects_bad_public_key() {
        let mut c = Credentials::new("http://x", "t", [1; 32], [2; 32]);
        c.content_public_key = crypto::b64(&[1, 2, 3]);
        assert!(c.content_pub().is_err());
    }

    #[test]
    fn debug_output_redacts_tokens_and_key_material() {
        let mut credentials = Credentials::new(
            "https://relay.example",
            "bearer-token-value",
            [0x11; 32],
            [0x22; 32],
        );
        credentials.sync_key = Some(crypto::b64(&[0x33; 32]));
        let debug = format!("{credentials:?}");
        let public_key = crypto::b64(&[0x11; 32]);
        let machine_key = crypto::b64(&[0x22; 32]);
        let sync_key = credentials.sync_key.as_deref().unwrap();
        for secret in [
            "bearer-token-value",
            public_key.as_str(),
            machine_key.as_str(),
            sync_key,
        ] {
            assert!(!debug.contains(secret));
        }
        assert!(debug.contains("[redacted]"));
    }

    #[cfg(unix)]
    #[test]
    fn save_restricts_permissions_before_writing_credentials() {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            std::env::temp_dir().join(format!("poem-android-mode-{}", crate::envelope::new_id()));
        let path = dir.join("credentials.json");
        let credentials =
            Credentials::new("https://example.com", "sensitive-token", [4; 32], [5; 32]);
        credentials.save(&path).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(Credentials::load(&path).is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod renew_tests {
    use super::*;

    #[test]
    fn renews_only_when_the_stored_token_is_the_old_one() {
        let dir = std::env::temp_dir().join(format!("poem-renew-{}", std::process::id()));
        let path = dir.join("credentials.json");
        let mut c = Credentials::new("http://x", "old.tok.en", [1; 32], [2; 32]);
        c.sync_key = Some("keep-me".into());
        c.save(&path).unwrap();
        // 磁盘上已经是别的令牌(用户刚重新登录):不动它
        assert!(!Credentials::renew_token_on_disk(
            &path,
            "stale.tok.en",
            "new.tok.en"
        ));
        assert_eq!(Credentials::load(&path).unwrap().token, "old.tok.en");
        // 正是旧令牌:换掉,其余字段保持不变
        assert!(Credentials::renew_token_on_disk(
            &path,
            "old.tok.en",
            "new.tok.en"
        ));
        let after = Credentials::load(&path).unwrap();
        assert_eq!(after.token, "new.tok.en");
        assert_eq!(after.sync_key.as_deref(), Some("keep-me"));
        // 文件不存在:返回 false,不 panic
        assert!(!Credentials::renew_token_on_disk(
            &dir.join("nope.json"),
            "a",
            "b"
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn canonical_server_replaces_only_the_legacy_ip() {
        assert_eq!(
            canonical_server("http://43.226.62.254:27197"),
            OFFICIAL_SERVER
        );
        assert_eq!(
            canonical_server("http://43.226.62.254:27197/"),
            OFFICIAL_SERVER
        );
        assert_eq!(
            canonical_server("https://relay.example.com"),
            "https://relay.example.com"
        );
        assert_eq!(
            canonical_server("http://43.226.62.254:8080"),
            "http://43.226.62.254:8080"
        );
    }
}
