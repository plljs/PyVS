//! 把服务器的吊销列表（`GET <市场>/api/v1/plugins/revocations?since=<serial>`）同步进本机 source policy。
//!
//! 服务端条目：`{type: "key" | "package", target: <64 位小写 hex>, reason, at}`。
//! * `key`     → `policy.revoked_keys`（该签名密钥签过的任何包都不能再装）
//! * `package` → `policy.revoked_packages`（该包 SHA-256 被撤回）
//!
//! 约束：
//! * 只增不减：服务端的吊销只会合并进本地策略，本模块绝不删除用户手动加的条目；
//! * 吊销优先于固定公钥：若服务器吊销了本机已 pin 的密钥，会先把它从 `keys` 移除，
//!   否则 `Policy::validate` 会因“已吊销的密钥不能再被 pin”而拒绝保存；
//! * 序号 `serial` 单调递增，按“市场来源”分别记在 `plugin-marketplace-revocations.json`，下次只拉增量；
//! * 拉取失败不阻止安装（离线时仍使用已合并进策略的吊销），但会把原因返回给调用方展示；
//! * 条目格式不合法（不是 64 位小写 hex）一律忽略，不会写进策略。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use reqwest::Url;
use serde::{Deserialize, Serialize};

const MAX_ITEMS_PER_SYNC: usize = 5000;

#[derive(Debug, Clone, Deserialize)]
pub struct RemoteRevocation {
    #[serde(rename = "type")]
    pub kind: String,
    pub target: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RemoteRevocations {
    #[serde(default)]
    pub serial: u64,
    #[serde(default)]
    pub items: Vec<RemoteRevocation>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SerialStore {
    #[serde(default)]
    serials: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MergeOutcome {
    pub keys_added: usize,
    pub packages_added: usize,
    /// 因服务器吊销而从本机已固定公钥里移除的密钥 ID
    pub pinned_keys_removed: Vec<String>,
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

/// 纯函数：把服务端条目合并进策略。返回变更统计；策略不会因此变得不合法。
pub fn merge_into_policy(
    policy: &mut poem_plugins::source_policy::Policy,
    items: &[RemoteRevocation],
) -> MergeOutcome {
    let mut outcome = MergeOutcome::default();
    for item in items.iter().take(MAX_ITEMS_PER_SYNC) {
        let target = item.target.trim().to_ascii_lowercase();
        if !is_sha256_hex(&target) {
            continue;
        }
        match item.kind.as_str() {
            "key" => {
                if policy.keys.remove(&target).is_some() {
                    outcome.pinned_keys_removed.push(target.clone());
                }
                if policy.revoked_keys.len() < 1024 && policy.revoked_keys.insert(target) {
                    outcome.keys_added += 1;
                }
            }
            "package" => {
                if policy.revoked_packages.len() < 1024 && policy.revoked_packages.insert(target) {
                    outcome.packages_added += 1;
                }
            }
            _ => {}
        }
    }
    outcome
}

fn store_path(policy_path: &Path) -> PathBuf {
    policy_path.with_file_name("plugin-marketplace-revocations.json")
}

fn load_serial(path: &Path, origin: &str) -> u64 {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<SerialStore>(&bytes).ok())
        .and_then(|store| store.serials.get(origin).copied())
        .unwrap_or(0)
}

fn save_serial(path: &Path, origin: &str, serial: u64) -> Result<(), String> {
    let mut store = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<SerialStore>(&bytes).ok())
        .unwrap_or_default();
    store.serials.insert(origin.to_string(), serial);
    let bytes = serde_json::to_vec(&store).map_err(|error| error.to_string())?;
    poem_config::private_file::write_atomic(path, &bytes).map_err(|error| error.to_string())
}

/// 吊销接口地址：`<站点根>/api/v1/plugins/revocations?since=<serial>`。
/// `base` 是已规范化的插件接口地址（以 `/plugins` 结尾）。
pub fn revocations_url(base: &Url, since: u64) -> Url {
    let mut url = base.clone();
    let path = base.path().trim_end_matches('/');
    url.set_path(&format!("{path}/revocations"));
    url.set_query(None);
    if since > 0 {
        url.query_pairs_mut()
            .append_pair("since", &since.to_string());
    }
    url
}

/// 把已拉到的吊销数据合并进策略并落盘；返回统计。
/// `serial` 倒退（比本地小）视为服务器被回滚/重置：全量重新合并，不丢弃本地已有条目。
pub fn apply(
    policy_path: &Path,
    origin: &str,
    data: &RemoteRevocations,
) -> Result<MergeOutcome, String> {
    let snapshot = poem_plugins::source_policy::snapshot(policy_path)?;
    let mut policy = snapshot.policy.clone();
    let outcome = merge_into_policy(&mut policy, &data.items);
    if outcome != MergeOutcome::default() {
        poem_plugins::source_policy::save(policy_path, &snapshot.revision, &policy)?;
    }
    save_serial(&store_path(policy_path), origin, data.serial)?;
    Ok(outcome)
}

/// 同步一次。`fetch` 由调用方提供（便于测试，也复用市场 HTTP 客户端的重定向与大小限制）。
pub async fn sync<F, Fut>(policy_path: &Path, base: &Url, fetch: F) -> Result<MergeOutcome, String>
where
    F: FnOnce(Url) -> Fut,
    Fut: std::future::Future<Output = Result<RemoteRevocations, String>>,
{
    let origin = base.origin().ascii_serialization();
    let since = load_serial(&store_path(policy_path), &origin);
    let data = fetch(revocations_url(base, since)).await?;
    apply(policy_path, &origin, &data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_plugins::source_policy::Policy;

    fn hex(c: char) -> String {
        std::iter::repeat(c).take(64).collect()
    }
    fn item(kind: &str, target: &str) -> RemoteRevocation {
        RemoteRevocation {
            kind: kind.into(),
            target: target.into(),
        }
    }

    #[test]
    fn merges_keys_and_packages_and_ignores_junk() {
        let mut policy = Policy::default();
        let outcome = merge_into_policy(
            &mut policy,
            &[
                item("key", &hex('a')),
                item("package", &hex('b')),
                item("package", &hex('b')),
                item("key", "not-hex"),
                item("key", &"A".repeat(64)),
                item("weird", &hex('c')),
                item("package", &hex('1')[..63]),
            ],
        );
        assert_eq!(
            outcome.keys_added, 1,
            "大写 hex 被规范成小写，与已有的 a…a 相同，所以只算一个"
        );
        assert_eq!(outcome.packages_added, 1);
        assert!(policy.revoked_keys.contains(&hex('a')));
        assert!(policy.revoked_packages.contains(&hex('b')));
        assert!(policy.validate().is_ok());
    }

    #[test]
    fn revoked_pinned_key_is_unpinned_so_policy_stays_valid() {
        let mut policy = Policy::default();
        let key_hex = "a32cd6d44accda31a42214c4386658fdfb151727bd265167abb6b8a5c06feafe";
        let id = "15d972682c5ea7d41514ecc1578e2780afd969aa47c1df4ba652ed5142b95fd6";
        policy.keys.insert(id.into(), key_hex.into());
        assert!(policy.validate().is_ok());
        let outcome = merge_into_policy(&mut policy, &[item("key", id)]);
        assert_eq!(outcome.pinned_keys_removed, vec![id.to_string()]);
        assert!(policy.keys.is_empty());
        assert!(policy.revoked_keys.contains(id));
        assert!(
            policy.validate().is_ok(),
            "不先移除已固定公钥的话，validate 会报“已吊销的密钥不能再被固定”"
        );
        assert!(
            policy.signing_key(Some(id), &[]).is_err(),
            "被吊销的密钥必须不能再用于验签"
        );
    }

    #[test]
    fn never_removes_user_entries_and_respects_capacity() {
        let mut policy = Policy::default();
        policy.revoked_packages.insert(hex('9'));
        policy.revoked_sources.insert(hex('8'));
        merge_into_policy(&mut policy, &[item("package", &hex('b'))]);
        assert!(policy.revoked_packages.contains(&hex('9')));
        assert!(policy.revoked_sources.contains(&hex('8')));
        let mut full = Policy::default();
        for i in 0..1024u32 {
            full.revoked_packages.insert(format!("{i:064x}"));
        }
        let outcome = merge_into_policy(&mut full, &[item("package", &hex('f'))]);
        assert_eq!(outcome.packages_added, 0);
        assert!(full.validate().is_ok());
    }

    #[test]
    fn url_carries_since_only_when_known() {
        let base = Url::parse("https://m.example.com/api/v1/plugins").unwrap();
        assert_eq!(
            revocations_url(&base, 0).as_str(),
            "https://m.example.com/api/v1/plugins/revocations"
        );
        assert_eq!(
            revocations_url(&base, 7).as_str(),
            "https://m.example.com/api/v1/plugins/revocations?since=7"
        );
    }

    #[test]
    fn apply_persists_policy_and_serial_per_origin() {
        let dir = tempfile::tempdir().unwrap();
        let policy_path = dir.path().join("policy.json");
        let data = RemoteRevocations {
            serial: 3,
            items: vec![item("package", &hex('d'))],
        };
        let outcome = apply(&policy_path, "https://a.example.com", &data).unwrap();
        assert_eq!(outcome.packages_added, 1);
        let saved = poem_plugins::source_policy::snapshot(&policy_path).unwrap();
        assert!(saved.policy.revoked_packages.contains(&hex('d')));
        assert!(saved.policy.check_package(&hex('d')).is_err());
        assert_eq!(
            load_serial(&store_path(&policy_path), "https://a.example.com"),
            3
        );
        assert_eq!(
            load_serial(&store_path(&policy_path), "https://b.example.com"),
            0,
            "不同市场互不影响"
        );
        // 重复应用不再改动策略
        let again = apply(&policy_path, "https://a.example.com", &data).unwrap();
        assert_eq!(again, MergeOutcome::default());
    }

    #[tokio::test]
    async fn sync_requests_incremental_and_surfaces_fetch_failure() {
        let dir = tempfile::tempdir().unwrap();
        let policy_path = dir.path().join("policy.json");
        let base = Url::parse("https://m.example.com/api/v1/plugins").unwrap();
        let seen = std::sync::Mutex::new(Vec::<String>::new());
        let first = sync(&policy_path, &base, |url| {
            seen.lock().unwrap().push(url.to_string());
            async {
                Ok(RemoteRevocations {
                    serial: 5,
                    items: vec![item("key", &hex('e'))],
                })
            }
        })
        .await
        .unwrap();
        assert_eq!(first.keys_added, 1);
        let second = sync(&policy_path, &base, |url| {
            seen.lock().unwrap().push(url.to_string());
            async { Err("offline".to_string()) }
        })
        .await;
        assert_eq!(second, Err("offline".to_string()));
        let urls = seen.lock().unwrap().clone();
        assert!(urls[0].ends_with("/revocations"));
        assert!(urls[1].ends_with("/revocations?since=5"));
        // 失败后本地吊销仍然生效
        let saved = poem_plugins::source_policy::snapshot(&policy_path).unwrap();
        assert!(saved.policy.revoked_keys.contains(&hex('e')));
    }
}
