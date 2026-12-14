//! 按 MCP server 单独授权：用户同意后，仅该 server 可在沙箱外运行。
//!
//! 授权记录存放在用户级设置文件的顶层 `mcpServerConsents` 对象下，键为 server 指纹。
//! 安全要求：授权只能来自用户级文件；本模块只读取 [`user_settings_file_path`] 指向的文件，
//! 不经过 `load_runtime_config` 的合并，因此工作区/项目配置无法伪造授权。
//! 本模块不读写全局开关 `sandbox.allowUnsandboxedCommands`。
//!
//! 记录只保存指纹和用于展示的 name/command/args/grantedAt，绝不保存 env 的值。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::commands::mutate_json_config_atomic;
use crate::loader::{decode_settings_overlay, user_settings_file_path};
use crate::schema::{ConfigError, McpServerConfig};

/// 顶层授权对象的键名。
const CONSENTS_KEY: &str = "mcpServerConsents";
/// 指纹序列化格式版本，格式变化时递增以避免与旧指纹歧义。
const FINGERPRINT_VERSION: &str = "poem-mcp-server-identity-v1";

/// 参与指纹计算的 MCP server 身份。`env` 的值可能含密钥，只参与哈希，不落盘。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerIdentity {
    pub name: String,
    pub transport: String,
    pub command: String,
    pub args: Vec<String>,
    pub working_directory: Option<String>,
    pub env: Vec<(String, String)>,
}

/// 由 server 配置构造授权身份：加载 `.mcp.json` 服务器、沙箱外运行守卫、`mcp approve` 共用，保证指纹同源。
///
/// stdio 用命令、参数、工作目录、env；远程（http/sse 等）用 URL、headers、authToken
/// （它们的值同样只参与哈希，不落盘）。
pub fn identity_for_server(name: &str, config: &McpServerConfig) -> McpServerIdentity {
    let transport = match config.transport.as_deref() {
        None | Some("stdio") => "stdio".to_string(),
        Some(other) => other.to_string(),
    };
    if transport == "stdio" {
        return McpServerIdentity {
            name: name.to_string(),
            transport,
            command: config.command.clone().unwrap_or_default(),
            args: config.args.clone(),
            working_directory: config.working_directory.clone(),
            env: config
                .env
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        };
    }
    let mut env: Vec<(String, String)> = config
        .headers
        .iter()
        .map(|(k, v)| (format!("header:{k}"), v.clone()))
        .collect();
    if let Some(token) = config.auth_token.as_ref() {
        env.push(("authToken".to_string(), token.clone()));
    }
    McpServerIdentity {
        name: name.to_string(),
        transport,
        command: config.url.clone().unwrap_or_default(),
        args: Vec::new(),
        working_directory: None,
        env,
    }
}

/// 授权状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpConsentState {
    Granted,
    NotGranted,
}

/// 用户级文件中的一条授权记录（不含 env 值）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpConsentRecord {
    pub fingerprint: String,
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub granted_at: String,
}

/// 计算 server 指纹：SHA-256 十六进制。
///
/// 输入是一个 JSON 数组 `[版本, name, transport, command, args(保序), working_directory, env]`，
/// 其中 env 按 (键, 值) 排序后编码为 `[[k, v], ...]`。JSON 字符串转义保证字段边界无歧义，
/// `None` 编码为 `null`，与字符串 `"null"` 区分。
pub fn fingerprint(identity: &McpServerIdentity) -> String {
    let mut env: Vec<(&str, &str)> = identity
        .env
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    env.sort();
    let env_value: Vec<Value> = env
        .into_iter()
        .map(|(k, v)| Value::Array(vec![Value::from(k), Value::from(v)]))
        .collect();
    let canonical = Value::Array(vec![
        Value::from(FINGERPRINT_VERSION),
        Value::from(identity.name.as_str()),
        Value::from(identity.transport.as_str()),
        Value::from(identity.command.as_str()),
        Value::Array(
            identity
                .args
                .iter()
                .map(|a| Value::from(a.as_str()))
                .collect(),
        ),
        identity
            .working_directory
            .as_deref()
            .map_or(Value::Null, Value::from),
        Value::Array(env_value),
    ]);
    let digest = Sha256::digest(canonical.to_string().as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// 进程内缓存的文件戳：用于判断用户级文件是否需要重新读取。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
}

struct CacheEntry {
    path: PathBuf,
    stamp: Option<FileStamp>,
    granted: HashSet<String>,
}

/// 授权缓存。生产版使用静态实例；测试可创建独立实例。
pub(crate) struct ConsentCache {
    entry: Mutex<Option<CacheEntry>>,
}

static PRODUCTION_CACHE: ConsentCache = ConsentCache::new();

impl ConsentCache {
    pub(crate) const fn new() -> Self {
        Self {
            entry: Mutex::new(None),
        }
    }

    /// 丢弃缓存，使下一次检查重新读取文件。
    pub(crate) fn invalidate(&self) -> Result<(), String> {
        let mut guard = self.entry.lock().map_err(|_| lock_poisoned())?;
        *guard = None;
        Ok(())
    }

    /// 查询 `fingerprint` 在 `path` 中的授权状态；文件 (mtime, len) 未变时不重新解析。
    pub(crate) fn state(&self, path: &Path, fingerprint: &str) -> Result<McpConsentState, String> {
        // 文件戳与读取都在锁外完成，持锁区间只做比较和赋值。
        let stamp = current_stamp(path)?;
        {
            let guard = self.entry.lock().map_err(|_| lock_poisoned())?;
            if let Some(entry) = guard.as_ref() {
                if entry.path.as_path() == path && entry.stamp == stamp {
                    return Ok(state_of(entry.granted.contains(fingerprint)));
                }
            }
        }
        let granted = read_granted_set(path)?;
        let state = state_of(granted.contains(fingerprint));
        let mut guard = self.entry.lock().map_err(|_| lock_poisoned())?;
        *guard = Some(CacheEntry {
            path: path.to_path_buf(),
            stamp,
            granted,
        });
        Ok(state)
    }
}

fn lock_poisoned() -> String {
    "MCP 授权缓存锁已损坏".to_string()
}

fn state_of(granted: bool) -> McpConsentState {
    if granted {
        McpConsentState::Granted
    } else {
        McpConsentState::NotGranted
    }
}

fn current_stamp(path: &Path) -> Result<Option<FileStamp>, String> {
    match std::fs::metadata(path) {
        Ok(meta) => Ok(Some(FileStamp {
            modified: meta.modified().ok(),
            len: meta.len(),
        })),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("无法读取用户级设置文件元数据".to_string()),
    }
}

/// 读取用户级文件并返回有效授权的指纹集合。文件缺失返回空集合。
fn read_granted_set(path: &Path) -> Result<HashSet<String>, String> {
    let root = read_root(path)?;
    Ok(granted_keys(&root))
}

/// 读取并解析根对象。缺失文件视为空对象；JSON 无效或根非对象返回 Err（不含文件内容）。
fn read_root(path: &Path) -> Result<Value, String> {
    let source = match std::fs::read_to_string(path) {
        Ok(source) => source,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Value::Object(Map::new()));
        }
        Err(_) => return Err("无法读取用户级设置文件".to_string()),
    };
    decode_settings_overlay(&source).map_err(|_| "用户级设置文件 JSON 无效或根不是对象".to_string())
}

fn granted_keys(root: &Value) -> HashSet<String> {
    root.get(CONSENTS_KEY)
        .and_then(Value::as_object)
        .map(|consents| {
            consents
                .iter()
                .filter(|(_, value)| value.is_object())
                .map(|(key, _)| key.clone())
                .collect()
        })
        .unwrap_or_default()
}

fn consent_state_from_path(
    cache: &ConsentCache,
    path: &Path,
    identity: &McpServerIdentity,
) -> Result<McpConsentState, String> {
    cache.state(path, &fingerprint(identity))
}

/// 生产版：查询当前 server 的授权状态，只读用户级文件，带进程内缓存。
pub fn consent_state(identity: &McpServerIdentity) -> Result<McpConsentState, String> {
    consent_state_from_path(&PRODUCTION_CACHE, &user_settings_file_path(), identity)
}

/// 生产版：写入当前 server 的授权到用户级文件，返回该文件路径，并使缓存失效。
pub fn grant_consent(identity: &McpServerIdentity) -> Result<PathBuf, String> {
    let path = user_settings_file_path();
    grant_consent_at(&path, identity)?;
    PRODUCTION_CACHE.invalidate()?;
    Ok(path)
}

/// 生产版：撤销当前 server 的授权，返回用户级文件路径，并使缓存失效。
pub fn revoke_consent(identity: &McpServerIdentity) -> Result<PathBuf, String> {
    let path = user_settings_file_path();
    revoke_consent_at(&path, identity)?;
    PRODUCTION_CACHE.invalidate()?;
    Ok(path)
}

/// 生产版：列出用户级文件中的全部授权记录。
pub fn list_consents() -> Result<Vec<McpConsentRecord>, String> {
    list_consents_at(&user_settings_file_path())
}

/// 指定路径版本的授权查询（无缓存，直接读取）。
pub fn consent_state_at(
    path: &Path,
    identity: &McpServerIdentity,
) -> Result<McpConsentState, String> {
    let root = read_root(path)?;
    let granted = granted_keys(&root).contains(&fingerprint(identity));
    Ok(state_of(granted))
}

/// 指定路径版本的授权写入：读-改-写，只改 `mcpServerConsents.<指纹>`。
pub fn grant_consent_at(path: &Path, identity: &McpServerIdentity) -> Result<(), String> {
    let key = fingerprint(identity);
    let record = serde_json::json!({
        "name": identity.name,
        "command": identity.command,
        "args": identity.args,
        "grantedAt": chrono::Local::now().to_rfc3339(),
    });
    mutate_json_config_atomic(path, |root| {
        let consents = root
            .entry(CONSENTS_KEY.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        let Some(consents) = consents.as_object_mut() else {
            return Err(ConfigError::InvalidField {
                field: CONSENTS_KEY.to_string(),
                reason: "mcpServerConsents 必须是对象".to_string(),
            });
        };
        consents.insert(key, record);
        Ok(())
    })
    .map_err(|error| error.to_string())
}

/// 指定路径版本的授权撤销：只删除 `mcpServerConsents.<指纹>`。文件不存在时直接成功。
pub fn revoke_consent_at(path: &Path, identity: &McpServerIdentity) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    let key = fingerprint(identity);
    mutate_json_config_atomic(path, |root| {
        match root.get_mut(CONSENTS_KEY) {
            None => {}
            Some(value) => {
                let Some(consents) = value.as_object_mut() else {
                    return Err(ConfigError::InvalidField {
                        field: CONSENTS_KEY.to_string(),
                        reason: "mcpServerConsents 必须是对象".to_string(),
                    });
                };
                consents.remove(&key);
            }
        }
        Ok(())
    })
    .map_err(|error| error.to_string())
}

/// 指定路径版本的授权列表。缺失或非对象的 `mcpServerConsents` 返回空列表。
pub fn list_consents_at(path: &Path) -> Result<Vec<McpConsentRecord>, String> {
    let root = read_root(path)?;
    let Some(consents) = root.get(CONSENTS_KEY).and_then(Value::as_object) else {
        return Ok(Vec::new());
    };
    Ok(consents
        .iter()
        .filter_map(|(key, value)| {
            let object = value.as_object()?;
            let text = |field: &str| {
                object
                    .get(field)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            Some(McpConsentRecord {
                fingerprint: key.clone(),
                name: text("name"),
                command: text("command"),
                args: object
                    .get("args")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| item.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
                granted_at: text("grantedAt"),
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    /// 临时目录，Drop 时删除。
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let unique = format!(
                "poem-mcp-consent-{}-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::SeqCst),
                SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            );
            let path = std::env::temp_dir().join(unique);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn identity() -> McpServerIdentity {
        McpServerIdentity {
            name: "docs".into(),
            transport: "stdio".into(),
            command: "npx".into(),
            args: vec!["-y".into(), "docs-server".into()],
            working_directory: Some("D:/work".into()),
            env: vec![("TOKEN".into(), "sk-secret-value-xyz".into())],
        }
    }

    fn read_json(path: &Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn identity_for_server_binds_stdio_and_remote_definitions() {
        let stdio: McpServerConfig = serde_json::from_str(
            r#"{"type":"stdio","command":"npx","args":["-y","docs"],"env":{"K":"v"}}"#,
        )
        .unwrap();
        let id = identity_for_server("docs", &stdio);
        assert_eq!(
            (id.transport.as_str(), id.command.as_str()),
            ("stdio", "npx")
        );
        // 缺省 type 等同 stdio，指纹一致。
        let implicit: McpServerConfig =
            serde_json::from_str(r#"{"command":"npx","args":["-y","docs"],"env":{"K":"v"}}"#)
                .unwrap();
        assert_eq!(
            fingerprint(&id),
            fingerprint(&identity_for_server("docs", &implicit))
        );
        let remote: McpServerConfig = serde_json::from_str(
            r#"{"type":"http","url":"https://a.example/mcp","headers":{"X":"1"}}"#,
        )
        .unwrap();
        let moved: McpServerConfig = serde_json::from_str(
            r#"{"type":"http","url":"https://b.example/mcp","headers":{"X":"1"}}"#,
        )
        .unwrap();
        let rehead: McpServerConfig = serde_json::from_str(
            r#"{"type":"http","url":"https://a.example/mcp","headers":{"X":"2"}}"#,
        )
        .unwrap();
        let base = fingerprint(&identity_for_server("r", &remote));
        assert_ne!(base, fingerprint(&identity_for_server("r", &moved)));
        assert_ne!(base, fingerprint(&identity_for_server("r", &rehead)));
        assert_ne!(base, fingerprint(&identity_for_server("r", &stdio)));
    }

    #[test]
    fn fingerprint_is_stable_for_same_input() {
        let a = fingerprint(&identity());
        let b = fingerprint(&identity());
        assert_eq!(a, b);
        assert_eq!(a.len(), 64);
        assert!(
            a.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_uppercase())
        );
    }

    #[test]
    fn fingerprint_changes_with_each_field() {
        let base = fingerprint(&identity());
        let variants: Vec<(&str, McpServerIdentity)> = vec![
            (
                "name",
                McpServerIdentity {
                    name: "other".into(),
                    ..identity()
                },
            ),
            (
                "transport",
                McpServerIdentity {
                    transport: "http".into(),
                    ..identity()
                },
            ),
            (
                "command",
                McpServerIdentity {
                    command: "node".into(),
                    ..identity()
                },
            ),
            (
                "args value",
                McpServerIdentity {
                    args: vec!["-y".into(), "x".into()],
                    ..identity()
                },
            ),
            (
                "args order",
                McpServerIdentity {
                    args: vec!["docs-server".into(), "-y".into()],
                    ..identity()
                },
            ),
            (
                "args count",
                McpServerIdentity {
                    args: vec!["-y".into()],
                    ..identity()
                },
            ),
            (
                "cwd none",
                McpServerIdentity {
                    working_directory: None,
                    ..identity()
                },
            ),
            (
                "cwd value",
                McpServerIdentity {
                    working_directory: Some("D:/other".into()),
                    ..identity()
                },
            ),
            (
                "env value",
                McpServerIdentity {
                    env: vec![("TOKEN".into(), "sk-other".into())],
                    ..identity()
                },
            ),
            (
                "env key",
                McpServerIdentity {
                    env: vec![("KEY".into(), "sk-secret-value-xyz".into())],
                    ..identity()
                },
            ),
            (
                "env added",
                McpServerIdentity {
                    env: vec![
                        ("TOKEN".into(), "sk-secret-value-xyz".into()),
                        ("B".into(), "1".into()),
                    ],
                    ..identity()
                },
            ),
        ];
        for (label, variant) in variants {
            assert_ne!(
                base,
                fingerprint(&variant),
                "field change not detected: {label}"
            );
        }
    }

    #[test]
    fn fingerprint_is_unambiguous_across_field_boundaries() {
        let split_a = McpServerIdentity {
            name: "ab".into(),
            transport: "".into(),
            ..identity()
        };
        let split_b = McpServerIdentity {
            name: "a".into(),
            transport: "b".into(),
            ..identity()
        };
        assert_ne!(fingerprint(&split_a), fingerprint(&split_b));

        let args_a = McpServerIdentity {
            args: vec!["a b".into()],
            ..identity()
        };
        let args_b = McpServerIdentity {
            args: vec!["a".into(), "b".into()],
            ..identity()
        };
        assert_ne!(fingerprint(&args_a), fingerprint(&args_b));

        let cwd_none = McpServerIdentity {
            working_directory: None,
            ..identity()
        };
        let cwd_str = McpServerIdentity {
            working_directory: Some("null".into()),
            ..identity()
        };
        assert_ne!(fingerprint(&cwd_none), fingerprint(&cwd_str));
    }

    #[test]
    fn fingerprint_ignores_env_declaration_order() {
        let a = McpServerIdentity {
            env: vec![("A".into(), "1".into()), ("B".into(), "2".into())],
            ..identity()
        };
        let b = McpServerIdentity {
            env: vec![("B".into(), "2".into()), ("A".into(), "1".into())],
            ..identity()
        };
        assert_eq!(fingerprint(&a), fingerprint(&b));
    }

    #[test]
    fn grant_then_read_back_granted() {
        let dir = TempDir::new();
        let path = dir.path("settings.json");
        assert_eq!(
            consent_state_at(&path, &identity()).unwrap(),
            McpConsentState::NotGranted
        );
        grant_consent_at(&path, &identity()).unwrap();
        assert_eq!(
            consent_state_at(&path, &identity()).unwrap(),
            McpConsentState::Granted
        );
    }

    #[test]
    fn revoke_returns_not_granted() {
        let dir = TempDir::new();
        let path = dir.path("settings.json");
        grant_consent_at(&path, &identity()).unwrap();
        revoke_consent_at(&path, &identity()).unwrap();
        assert_eq!(
            consent_state_at(&path, &identity()).unwrap(),
            McpConsentState::NotGranted
        );
        // 撤销不存在的授权或不存在的文件都应成功
        revoke_consent_at(&path, &identity()).unwrap();
        revoke_consent_at(&dir.path("missing.json"), &identity()).unwrap();
        assert!(!dir.path("missing.json").exists());
    }

    #[test]
    fn grant_preserves_other_sections_and_fingerprints() {
        let dir = TempDir::new();
        let path = dir.path("settings.json");
        let initial = serde_json::json!({
            "api": {"baseUrl": "https://example.invalid", "model": "m"},
            "permissions": {"allow": ["Bash(ls)"]},
            "mcpServers": {"x": {"command": "y"}},
            "gui": {"theme": "dark"},
            "mcpServerConsents": {
                "otherfp": {"name": "keep", "command": "c", "args": [], "grantedAt": "2020-01-01T00:00:00+00:00"}
            }
        });
        std::fs::write(&path, serde_json::to_string_pretty(&initial).unwrap()).unwrap();

        grant_consent_at(&path, &identity()).unwrap();
        let after = read_json(&path);
        for section in ["api", "permissions", "mcpServers", "gui"] {
            assert_eq!(
                after[section], initial[section],
                "section {section} changed"
            );
        }
        assert_eq!(
            after[CONSENTS_KEY]["otherfp"],
            initial[CONSENTS_KEY]["otherfp"]
        );
        assert!(after[CONSENTS_KEY].get(fingerprint(&identity())).is_some());

        revoke_consent_at(&path, &identity()).unwrap();
        let after_revoke = read_json(&path);
        assert_eq!(after_revoke[CONSENTS_KEY], initial[CONSENTS_KEY]);
        assert_eq!(after_revoke["api"], initial["api"]);
    }

    #[test]
    fn env_values_never_written_to_file() {
        let dir = TempDir::new();
        let path = dir.path("settings.json");
        grant_consent_at(&path, &identity()).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("sk-secret-value-xyz"));
        assert!(!text.contains("TOKEN"));
        let records = list_consents_at(&path).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].fingerprint, fingerprint(&identity()));
        assert_eq!(records[0].name, "docs");
        assert_eq!(records[0].command, "npx");
        assert_eq!(
            records[0].args,
            vec!["-y".to_string(), "docs-server".to_string()]
        );
        assert!(chrono::DateTime::parse_from_rfc3339(&records[0].granted_at).is_ok());
    }

    #[test]
    fn grant_creates_missing_file() {
        let dir = TempDir::new();
        let path = dir.path("nested").join("settings.json");
        grant_consent_at(&path, &identity()).unwrap();
        assert_eq!(
            consent_state_at(&path, &identity()).unwrap(),
            McpConsentState::Granted
        );
    }

    #[test]
    fn workspace_file_consent_is_not_read() {
        let dir = TempDir::new();
        let user = dir.path("user-settings.json");
        let workspace = dir.path("workspace-settings.json");
        grant_consent_at(&workspace, &identity()).unwrap();
        // 用户级文件没有授权：即使工作区文件有，也必须 NotGranted
        assert_eq!(
            consent_state_at(&user, &identity()).unwrap(),
            McpConsentState::NotGranted
        );
        assert_eq!(
            consent_state_at(&workspace, &identity()).unwrap(),
            McpConsentState::Granted
        );
        assert!(list_consents_at(&user).unwrap().is_empty());
    }

    #[test]
    fn non_object_consents_section_means_not_granted() {
        let dir = TempDir::new();
        let path = dir.path("settings.json");
        std::fs::write(&path, r#"{"mcpServerConsents": ["x"]}"#).unwrap();
        assert_eq!(
            consent_state_at(&path, &identity()).unwrap(),
            McpConsentState::NotGranted
        );
        assert!(list_consents_at(&path).unwrap().is_empty());
        // 非对象的授权段落不允许被静默覆盖
        assert!(grant_consent_at(&path, &identity()).is_err());
        assert_eq!(
            read_json(&path),
            serde_json::json!({"mcpServerConsents": ["x"]})
        );
    }

    #[test]
    fn non_object_root_is_error_and_file_unchanged() {
        let dir = TempDir::new();
        let path = dir.path("settings.json");
        for content in ["[]", "\"text\"", "42"] {
            std::fs::write(&path, content).unwrap();
            assert!(consent_state_at(&path, &identity()).is_err());
            assert!(grant_consent_at(&path, &identity()).is_err());
            assert!(revoke_consent_at(&path, &identity()).is_err());
            assert!(list_consents_at(&path).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), content);
        }
    }

    #[test]
    fn invalid_json_is_error_and_file_unchanged() {
        let dir = TempDir::new();
        let path = dir.path("settings.json");
        let broken = "{\"api\": {";
        std::fs::write(&path, broken).unwrap();
        assert!(consent_state_at(&path, &identity()).is_err());
        assert!(grant_consent_at(&path, &identity()).is_err());
        assert!(revoke_consent_at(&path, &identity()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
        // 错误信息不得包含文件内容
        let message = consent_state_at(&path, &identity()).unwrap_err();
        assert!(!message.contains("api"));
    }

    #[test]
    fn missing_file_is_not_granted() {
        let dir = TempDir::new();
        let path = dir.path("none.json");
        assert_eq!(
            consent_state_at(&path, &identity()).unwrap(),
            McpConsentState::NotGranted
        );
        assert!(list_consents_at(&path).unwrap().is_empty());
    }

    #[test]
    fn cache_observes_external_changes() {
        let dir = TempDir::new();
        let path = dir.path("settings.json");
        let cache = ConsentCache::new();
        let key = fingerprint(&identity());

        // 文件不存在也被缓存为 NotGranted
        assert_eq!(
            cache.state(&path, &key).unwrap(),
            McpConsentState::NotGranted
        );
        assert_eq!(
            cache.state(&path, &key).unwrap(),
            McpConsentState::NotGranted
        );

        // 外部写入（不经过缓存失效）后应立即可见
        grant_consent_at(&path, &identity()).unwrap();
        assert_eq!(cache.state(&path, &key).unwrap(), McpConsentState::Granted);

        // 外部撤销后应立即可见
        revoke_consent_at(&path, &identity()).unwrap();
        assert_eq!(
            cache.state(&path, &key).unwrap(),
            McpConsentState::NotGranted
        );

        // 外部把文件改成无效 JSON 时应 fail closed
        std::fs::write(&path, "{").unwrap();
        assert!(cache.state(&path, &key).is_err());

        // 文件恢复为有效 JSON 后，invalidate 之后重新读取
        std::fs::write(&path, "{}").unwrap();
        grant_consent_at(&path, &identity()).unwrap();
        cache.invalidate().unwrap();
        assert_eq!(cache.state(&path, &key).unwrap(), McpConsentState::Granted);
    }

    #[test]
    fn cache_is_per_path() {
        let dir = TempDir::new();
        let granted_path = dir.path("a.json");
        let other_path = dir.path("b.json");
        grant_consent_at(&granted_path, &identity()).unwrap();
        let cache = ConsentCache::new();
        let key = fingerprint(&identity());
        assert_eq!(
            cache.state(&granted_path, &key).unwrap(),
            McpConsentState::Granted
        );
        assert_eq!(
            cache.state(&other_path, &key).unwrap(),
            McpConsentState::NotGranted
        );
    }

    #[test]
    fn user_level_schema_accepts_mcp_server_consents_key() {
        use crate::loader::load_runtime_config_with_user_settings_path;
        use crate::schema::{ConfigOverrides, EnvConfig};

        let dir = TempDir::new();
        let cwd = dir.path("workspace");
        std::fs::create_dir_all(&cwd).unwrap();
        let user = dir.path("settings.json");
        grant_consent_at(&user, &identity()).unwrap();
        let loaded = load_runtime_config_with_user_settings_path(
            &cwd,
            None,
            EnvConfig::default(),
            ConfigOverrides::default(),
            Some(user.clone()),
        );
        assert!(
            loaded.is_ok(),
            "load_runtime_config rejected mcpServerConsents"
        );
    }
}
