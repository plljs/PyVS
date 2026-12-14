//! Trusted, persisted host policy and bounded on-demand authorization queue.
use super::*;
use std::{collections::BTreeSet, sync::OnceLock, time::Duration};
use tokio::sync::oneshot;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Rule {
    pub scope: String,
    pub method: String,
    pub resource: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_match: Option<ResourceMatch>,
    pub effect: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease: Option<Lease>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResourceMatch {
    Exact,
    Glob,
}
fn remembered_resource_match(method: &str, resource: &str) -> ResourceMatch {
    if matches!(method, "settings.read" | "settings.describe") && resource == "*" {
        ResourceMatch::Glob
    } else {
        ResourceMatch::Exact
    }
}
/// Leases are scoped to the same workspace and content fingerprint as rules.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Lease {
    pub issued_at: u64,
    pub expires_at: Option<u64>,
    pub session_id: Option<String>,
}
static SESSION_ID: OnceLock<String> = OnceLock::new();
pub fn session_id() -> &'static str {
    SESSION_ID.get_or_init(|| uuid::Uuid::new_v4().to_string())
}
fn unix_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
impl Lease {
    fn active(&self) -> bool {
        let now = unix_seconds();
        self.issued_at <= now
            && self.expires_at.is_none_or(|end| now < end)
            && self
                .session_id
                .as_deref()
                .is_none_or(|session| session == session_id())
    }
}
/// Monotonic deadline also prevents a wall-clock rollback extending an in-flight lease.
#[derive(Clone)]
pub struct Authorization {
    deadline: Option<std::time::Instant>,
    expires_at: Option<u64>,
    issued_at: u64,
}
impl Authorization {
    fn unlimited() -> Self {
        Self {
            deadline: None,
            expires_at: None,
            issued_at: 0,
        }
    }
    pub fn check(&self) -> Result<(), String> {
        if self
            .deadline
            .is_some_and(|end| std::time::Instant::now() >= end)
            || self.expires_at.is_some_and(|end| unix_seconds() >= end)
            || unix_seconds() < self.issued_at
        {
            Err("Plugin permission lease expired; request authorization again".into())
        } else {
            Ok(())
        }
    }
}
fn authorization(
    rules: &[Rule],
    grants: &[String],
    scope: &str,
    method: &str,
    resources: &[String],
) -> Authorization {
    if grants.iter().any(|g| g == scope) {
        return Authorization::unlimited();
    }
    let mut expiry = None;
    let mut issued_at = 0;
    for resource in resources {
        let mut longest = 0;
        let mut permanent = false;
        for rule in rules.iter().filter(|r| {
            r.effect == "allow"
                && r.scope == scope
                && matches(&r.method, method)
                && rule_resource_matches(scope, r, resource)
                && r.lease.as_ref().is_none_or(Lease::active)
        }) {
            match &rule.lease {
                None => permanent = true,
                Some(lease) => {
                    issued_at = issued_at.max(lease.issued_at);
                    match lease.expires_at {
                        None => permanent = true,
                        Some(end) => longest = longest.max(end),
                    }
                }
            }
        }
        if !permanent {
            expiry = Some(expiry.map_or(longest, |value: u64| value.min(longest)));
        }
    }
    Authorization {
        deadline: expiry.map(|end| {
            std::time::Instant::now() + Duration::from_secs(end.saturating_sub(unix_seconds()))
        }),
        expires_at: expiry,
        issued_at,
    }
}
fn resource_matches(scope: &str, pattern: &str, value: &str) -> bool {
    if scope == "host.documents.read" {
        let pattern = workspace::document_resource(pattern);
        let value = workspace::document_resource(value);
        if value.as_bytes().get(1) == Some(&b':') || value.starts_with("//") {
            return matches(&pattern.to_lowercase(), &value.to_lowercase());
        }
    }
    matches(pattern, value)
}
fn rule_resource_matches(scope: &str, rule: &Rule, value: &str) -> bool {
    if rule.resource_match == Some(ResourceMatch::Exact) {
        if scope == "host.documents.read" {
            let pattern = workspace::document_resource(&rule.resource);
            let value = workspace::document_resource(value);
            return if value.as_bytes().get(1) == Some(&b':') || value.starts_with("//") {
                pattern.to_lowercase() == value.to_lowercase()
            } else {
                pattern == value
            };
        }
        return rule.resource == value;
    }
    // Old records cannot distinguish explicit patterns from accidentally persisted literals.
    if rule.effect == "allow" && rule.resource_match.is_none() && rule.resource.contains('*') {
        return false;
    }
    resource_matches(scope, &rule.resource, value)
}
// Encode separators and literal glob characters before constructing permission keys.
fn mcp_resource_component(value: &str) -> String {
    let mut encoded = String::new();
    for character in value.chars() {
        if matches!(character, ':' | '%' | '*') || character.is_control() {
            let mut buffer = [0; 4];
            for byte in character.encode_utf8(&mut buffer).as_bytes() {
                encoded.push_str(&format!("%{byte:02X}"));
            }
        } else {
            encoded.push(character);
        }
    }
    encoded
}
fn decode_mcp_component(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = (*bytes.get(index + 1)? as char).to_digit(16)?;
            let low = (*bytes.get(index + 2)? as char).to_digit(16)?;
            decoded.push((high * 16 + low) as u8);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}
fn legacy_mcp_resource(value: &str) -> Option<String> {
    let mut parts = value.strip_prefix("mcp2:")?.splitn(3, ':');
    let server = decode_mcp_component(parts.next()?)?;
    let kind = parts.next()?;
    let target = decode_mcp_component(parts.next()?)?;
    match kind {
        "list" => Some(format!("mcp:{server}:{target}")),
        "resource" | "prompt" => Some(format!("mcp:{server}:{kind}:{target}")),
        _ => None,
    }
}
fn deny_resource_matches(scope: &str, rule: &Rule, value: &str) -> bool {
    // Preserve legacy restrictions only; ambiguous legacy allows must be reauthorized.
    rule_resource_matches(scope, rule, value)
        || (rule.resource_match != Some(ResourceMatch::Exact)
            && matches!(scope, "host.mcp.resources.read" | "host.mcp.prompts.read")
            && legacy_mcp_resource(value).is_some_and(|legacy| matches(&rule.resource, &legacy)))
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    id: String,
    plugin_id: String,
    plugin_name: String,
    workspace: String,
    scope: String,
    method: String,
    resources: Vec<String>,
    reauthorization: bool,
}
struct Pending {
    request: Request,
    key: String,
    sequence: u64,
    generation: (u64, String),
    reply: oneshot::Sender<String>,
}
static NEXT_REQUEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static PENDING: OnceLock<Mutex<BTreeMap<String, Pending>>> = OnceLock::new();
fn pending() -> &'static Mutex<BTreeMap<String, Pending>> {
    PENDING.get_or_init(Mutex::default)
}
static CATALOG: OnceLock<Value> = OnceLock::new();
pub fn catalog() -> Value {
    catalog_ref().clone()
}
fn catalog_ref() -> &'static Value {
    CATALOG.get_or_init(||json!([
     {"scope":"host.storage.read","methods":["storage.get","storage.readVersioned","storage.migrations.snapshot"],"label":"读取插件工作区数据","resources":"插件内数据键；不允许写入或删除"},
     {"scope":"host.storage.write","methods":["storage.set","storage.remove","storage.compareAndSet","storage.migrations.commit","storage.migrations.recover","storage.migrations.restoreBackup"],"label":"写入和删除插件工作区数据","resources":"插件内数据键；64 个键 / 4 MiB，跨版本保留、按工作区隔离"},
     {"scope":"host.storage.migrate","methods":["storage.migrations.status","storage.migrations.preview","storage.migrations.snapshot","storage.migrations.commit","storage.migrations.recover","storage.migrations.restoreBackup","storage.migrations.releaseBackup"],"label":"显式迁移和恢复插件存储结构","resources":"具体公共数据键或 schema；快照另需读取、替换/删除/恢复另需写入；保留恢复副本，释放备份另需独立权限"},
     {"scope":"host.storage.backup.delete","methods":["storage.migrations.releaseBackup"],"label":"删除插件迁移恢复副本","resources":"backup:版本令牌；独立确认，不删除当前业务数据，删除后失去该恢复副本"},
     {"scope":"host.documents.read","methods":["documents.open"],"label":"读取并预览工作区文件 / PDF","resources":"工作区内文件的规范化绝对路径；支持文件白名单和黑名单"},
     {"scope":"host.navigation.open","methods":["navigation.open"],"label":"在聊天工作区打开网页","resources":"完整 HTTP(S) URL；支持域名路径白名单和黑名单"},
     {"scope":"host.navigation.external","methods":["navigation.external"],"label":"在系统浏览器打开网页","resources":"完整 HTTP(S) URL；与工作区内打开网页独立授权"},
     {"scope":"host.workspace.contribute","methods":["workspace.panels.create","workspace.panels.list","workspace.panels.open","workspace.panels.rename","workspace.panels.remove","workspace.actions.register","workspace.actions.list","workspace.actions.remove","workspace.actions.resolve"],"label":"添加聊天工作区插件入口","resources":"入口按插件内 ID；侧栏面板按会话 ID；执行目标仍需对应的文件、链接、聊天或工具权限"},
     {"scope":"host.commands.manage","methods":["commands.register","commands.list","commands.remove"],"label":"注册和管理动态工作流命令","resources":"注册和删除资源为 command:小写命令名称（ASCII 大小写规范化），支持名称白名单和黑名单；聚合目录资源为 commands:list，与名为 list 的命令资源 command:list 独立；工作流可按声明启动自己的 MCP"},
     {"scope":"host.pages","methods":["pages.create","pages.list","pages.open","pages.remove"],"label":"创建和管理插件子页面","resources":"插件内页面 ID（页面不跨插件共享）"},
     {"scope":"host.ui.settings","methods":["ui.settings"],"label":"打开软件设置页面","resources":"设置页面 ID；不会向插件返回配置或授予设置读写权限"},
     {"scope":"host.plugin.settings","methods":["pluginSettings.read","pluginSettings.write"],"label":"读取和修改插件自身的设置","resources":"仅插件自己的设置文件；不能访问其他插件或软件设置，模型工具无法写入"},
     {"scope":"host.settings.read","methods":["settings.read", "settings.describe"],"label":"读取设置","resources":"设置路径，如 theme、language；* 表示全部设置"},
     {"scope":"host.settings.write","methods":["settings.patch"],"label":"修改设置","resources":"设置作用域:路径，如 workspace:theme、user:*"},
     {"scope":"host.security.manage","methods":["settings.patch"],"label":"修改安全策略与信任配置","resources":"仅受保护的设置路径；需同时授予设置写权限；包括沙箱、执行策略、市场来源/公钥、记忆引擎/跨会话策略/存储目录与服务路由"},
     {"scope":"host.settings.secrets","methods":["settings.read", "settings.patch"],"label":"读取或修改密钥等敏感设置","resources":"需要同时获得对应设置读写权限；默认读取不包含密钥"},
     {"scope":"host.extensions.read","methods":["extensions.list", "skills.list", "skills.load", "mcp.list", "tools.call"],"label":"查看插件 / 加载 Skill","resources":"Skill ID、目录类别；tools.call 仅 Skill 工具，按 input.skill 授权"},
     {"scope":"host.extensions.manage","methods":["extensions.install", "extensions.remove", "extensions.enable", "mcp.connect", "mcp.disconnect", "mcp.reconnect"],"label":"安装卸载扩展 / 连接断开 MCP","resources":"扩展类型:ID；安装时为类型:来源路径"},
     {"scope":"host.chat.delete","methods":["chat.delete"],"label":"删除聊天会话","resources":"会话 ID；独立授权的不可恢复操作"},
     {"scope":"host.chat.read","methods":["chat.list","chat.get","chat.messages"],"label":"读取聊天会话和消息记录","resources":"会话 ID；list 表示会话列表；不允许发送消息或导出"},
     {"scope":"host.chat.write","methods":["chat.create","chat.rename"],"label":"创建和重命名聊天会话","resources":"会话 ID；create 表示新建；不允许调用模型"},
     {"scope":"host.chat.append","methods":["chat.append","chat.update"],"label":"向聊天写入和更新插件消息、工具记录","resources":"会话 ID；消息会带插件来源标签，不会调用模型，也不会被当作模型的回复回放"},
     {"scope":"host.chat.send","methods":["chat.send"],"label":"发送聊天消息和调用 Agent 模型","resources":"会话 ID；可能产生模型用量，与读取聊天独立授权"},
     {"scope":"host.chat.cancel","methods":["chat.cancel"],"label":"取消聊天生成","resources":"会话 ID；不授予读取或发送权限"},
     {"scope":"host.chat.export","methods":["chat.exportMarkdown","chat.copy"],"label":"复制和导出聊天内容","resources":"会话 ID；会向插件返回完整导出内容"},
     {"scope":"host.chat.cards.read","methods":["chat.cards.list"],"label":"读取插件聊天卡片","resources":"会话 ID；仅当前插件的卡片"},
     {"scope":"host.chat.cards.write","methods":["chat.cards.upsert","chat.cards.remove"],"label":"发送和管理插件聊天卡片","resources":"会话 ID；仅当前插件的卡片；不会调用模型"},
     {"scope":"host.agents.read","methods":["agents.list"],"label":"查看 Agent 定义","resources":"agents；可能包含 Agent 系统提示，与运行工具独立授权"},
     {"scope":"host.workspace.read","methods":["workspace.current"],"label":"读取当前聊天工作区位置","resources":"当前工作区；不允许切换会话"},
     {"scope":"host.workspace.open","methods":["workspace.open"],"label":"打开聊天会话工作区","resources":"会话 ID；不允许读取消息或调用模型"},
     {"scope":"host.tools.read","methods":["tools.list","tools.describe"],"label":"查看工具列表与调用说明","resources":"工具目录；不允许执行工具"},
     {"scope":"host.tools.execute","methods":["tools.call"],"label":"执行工具和 Agent 子任务","resources":"工具名称；执行仍遵循宿主原生工具审批"},
     {"scope":"host.mcp.resources.read","methods":["mcp.resources.list","mcp.resources.read","mcp.resources.templates"],"label":"读取 MCP 资源和资源模板","resources":"MCP 服务 ID / URI；可能按需启动服务和访问远程资源"},
     {"scope":"host.mcp.prompts.read","methods":["mcp.prompts.list","mcp.prompts.get"],"label":"读取 MCP 提示模板","resources":"MCP 服务 ID / 提示名称；不允许调用工具"}
    ]))
}
/// Linear wildcard matcher: only '*' has special meaning, matching is case sensitive.
fn matches(pattern: &str, value: &str) -> bool {
    wildcard(pattern, value, false)
}
fn wildcard(pattern: &str, value: &str, prefix: bool) -> bool {
    let (p, v) = (pattern.as_bytes(), value.as_bytes());
    let (mut i, mut j, mut star, mut resume) = (0, 0, None, 0);
    while j < v.len() {
        if i < p.len() && p[i] == b'*' {
            star = Some(i);
            i += 1;
            resume = j;
        } else if i < p.len() && p[i] == v[j] {
            i += 1;
            j += 1;
        } else if let Some(s) = star {
            resume += 1;
            j = resume;
            i = s + 1;
        } else {
            return false;
        }
    }
    if prefix {
        return true;
    }
    while i < p.len() && p[i] == b'*' {
        i += 1;
    }
    i == p.len()
}
fn validate(rules: &[Rule]) -> Result<(), String> {
    if rules.len() > 256 {
        return Err("最多 256 条插件权限规则".into());
    }
    for rule in rules {
        if let Some(lease) = &rule.lease {
            if rule.effect != "allow"
                || lease.issued_at > unix_seconds().saturating_add(30)
                || lease.expires_at.is_none() && lease.session_id.is_none()
                || lease.expires_at.is_some_and(|end| {
                    end <= lease.issued_at || end - lease.issued_at > 30 * 24 * 3600
                })
                || lease
                    .session_id
                    .as_deref()
                    .is_some_and(|id| uuid::Uuid::parse_str(id).is_err())
            {
                return Err(
                    "授权期限无效：仅允许最长 30 天或本次软件运行；黑名单不支持临时期限".into(),
                );
            }
        }
        let legacy_deny = rule.effect == "deny"
            && !poem_plugins::host_contract::legacy_replacements(&rule.scope).is_empty();
        if (!SCOPES.contains(&rule.scope.as_str()) && !legacy_deny)
            || !matches!(rule.effect.as_str(), "allow" | "deny")
            || !poem_plugins::host_contract::METHODS
                .iter()
                .chain(poem_plugins::host_contract::SECONDARY_METHODS)
                .any(|(method, scope)| {
                    (*scope == rule.scope
                        || legacy_deny
                            && poem_plugins::host_contract::legacy_replacements(&rule.scope)
                                .contains(scope))
                        && matches(&rule.method, method)
                })
            || rule.method.chars().any(char::is_control)
            || rule.method.is_empty()
            || rule.resource.is_empty()
            || rule.method.len() > 100
            || rule.resource.len() > 2048
            || rule.resource.chars().any(char::is_control)
        {
            return Err("权限规则无效：请选择权限、操作、资源和允许/拒绝".into());
        }
    }
    Ok(())
}
/// A legacy blacklist remains in its original scope and is evaluated against
/// child scopes. Never expand its wildcard into many rules or silently discard it.
pub(super) fn normalize_store(store: &mut GrantStore) {
    for (key, grants) in &mut store.grants {
        let notice = store.legacy_permissions.entry(key.clone()).or_default();
        grants.retain(|scope| {
            let legacy = poem_plugins::host_contract::LEGACY_SCOPES.contains(&scope.as_str());
            if legacy && !notice.contains(scope) {
                notice.push(scope.clone());
            }
            !legacy
        });
    }
    for (key, rules) in &mut store.policies {
        let notice = store.legacy_permissions.entry(key.clone()).or_default();
        rules.retain(|rule| {
            let legacy = poem_plugins::host_contract::LEGACY_SCOPES.contains(&rule.scope.as_str());
            if legacy && !notice.contains(&rule.scope) {
                notice.push(rule.scope.clone());
            }
            !legacy || rule.effect == "deny"
        });
    }
    store
        .legacy_permissions
        .retain(|_, scopes| !scopes.is_empty());
}
pub fn migration(state: &GuiState, key: &str, declared: &[String]) -> Result<Value, String> {
    let mut legacy = read_grants(&grant_path(state)?)?
        .legacy_permissions
        .remove(key)
        .unwrap_or_default();
    for scope in declared
        .iter()
        .filter(|scope| poem_plugins::host_contract::LEGACY_SCOPES.contains(&scope.as_str()))
    {
        if !legacy.contains(scope) {
            legacy.push(scope.clone());
        }
    }
    Ok(
        json!({"schemaVersion":2,"legacyScopes":legacy,"requiresFreshConsent":!legacy.is_empty(),"legacyAllowPolicy":"discarded_not_inherited","legacyDenyPolicy":"retained_for_child_scopes","message":"旧版宽泛允许不会继承。读取、写入、发送、导出和工具执行须分别重新授权；已有黑名单继续生效。"}),
    )
}
pub fn rules(state: &GuiState, key: &str) -> Result<Vec<Rule>, String> {
    let _guard = GRANT_LOCK
        .lock()
        .map_err(|_| "Plugin grant lock poisoned")?;
    Ok(read_grants(&grant_path(state)?)?
        .policies
        .remove(key)
        .unwrap_or_default())
}
fn save_rules(
    state: &GuiState,
    id: &str,
    key: String,
    new: Vec<Rule>,
    expected: Option<&[Rule]>,
    append: bool,
    expected_generation: Option<&(u64, String)>,
) -> Result<(), String> {
    let guard = GRANT_LOCK
        .lock()
        .map_err(|_| "Plugin grant lock poisoned")?;
    let path = grant_path(state)?;
    let revoked = save_rules_at(
        &path,
        &key,
        new,
        expected,
        append,
        expected_generation.map(|generation| generation.1.as_str()),
    )?;
    drop(guard);
    if revoked {
        invalidate(state, id, &key);
    }
    let _ = state.app_handle.emit(
        "plugin-host-grants-changed",
        json!({"pluginId":id,"revoked":revoked}),
    );
    Ok(())
}
fn permission_snapshot(state: &GuiState, key: &str) -> Result<(Vec<Rule>, Vec<String>), String> {
    let path = grant_path(state)?;
    let _disk_lock = poem_plugins::persistence::exclusive_lock(&path.with_extension("lock"))?;
    let mut store = read_grants(&path)?;
    Ok((
        store.policies.remove(key).unwrap_or_default(),
        store.grants.remove(key).unwrap_or_default(),
    ))
}
fn save_rules_at(
    path: &Path,
    key: &str,
    mut new: Vec<Rule>,
    expected: Option<&[Rule]>,
    append: bool,
    expected_token: Option<&str>,
) -> Result<bool, String> {
    let _disk_lock = poem_plugins::persistence::exclusive_lock(&path.with_extension("lock"))?;
    if let Some(expected) = expected_token {
        if poem_plugins::persistence::revocation_token(path, key)? != expected {
            return Err("Plugin permissions changed while awaiting approval".into());
        }
    }
    let mut store = read_grants(path)?;
    let previous = store.policies.get(key).cloned().unwrap_or_default();
    new = merge_rules(&previous, new, expected, append)?;
    let revoked = previous.iter().any(|r| {
        r.effect == "allow"
            && r.lease
                .as_ref()
                .is_none_or(|lease| lease.session_id.is_some() || lease.active())
            && !new.contains(r)
    }) || new
        .iter()
        .any(|r| r.effect == "deny" && !previous.contains(r));
    store.policies.insert(key.into(), new);
    if revoked {
        poem_plugins::persistence::revoke(path, key)?;
    }
    write_store(path, &store)?;
    Ok(revoked)
}
fn merge_rules(
    previous: &[Rule],
    new: Vec<Rule>,
    expected: Option<&[Rule]>,
    append: bool,
) -> Result<Vec<Rule>, String> {
    if expected.is_some_and(|value| value != previous) {
        return Err("权限规则已被其他窗口修改，请重新加载后再保存".into());
    }
    let mut result = if append {
        previous
            .iter()
            .filter(|rule| {
                rule.lease.as_ref().is_none_or(|lease| {
                    lease.session_id.is_some()
                        || lease.expires_at.is_none_or(|end| unix_seconds() < end)
                })
            })
            .cloned()
            .collect()
    } else {
        vec![]
    };
    for rule in new {
        if !result.contains(&rule) {
            result.push(rule);
        }
    }
    validate(&result)?;
    Ok(result)
}
pub(super) fn write_store(path: &Path, store: &GrantStore) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(store).map_err(|e| e.to_string())?;
    if bytes.len() > 1024 * 1024 {
        return Err("Plugin grant store is too large".into());
    }
    let parent = path.parent().ok_or("Invalid grant path")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    file.write_all(&bytes).map_err(|e| e.to_string())?;
    file.as_file().sync_all().map_err(|e| e.to_string())?;
    file.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}
static EPOCH: OnceLock<Mutex<BTreeMap<String, u64>>> = OnceLock::new();
pub(super) fn generation(state: &GuiState, key: &str) -> Result<(u64, String), String> {
    Ok((
        epoch(key),
        format!(
            "{}:{}",
            poem_plugins::persistence::revocation_token(&grant_path(state)?, key)?,
            poem_plugins::source_policy::snapshot(&poem_plugins::source_policy::default_path())?
                .revision
        ),
    ))
}
pub(super) fn epoch(key: &str) -> u64 {
    EPOCH
        .get_or_init(Mutex::default)
        .lock()
        .map(|map| *map.get(key).unwrap_or(&0))
        .unwrap_or(u64::MAX)
}
fn revoke_access(_id: &str, key: &str) -> Vec<String> {
    if let Ok(mut map) = EPOCH.get_or_init(Mutex::default).lock() {
        let value = map.entry(key.into()).or_default();
        *value = value.wrapping_add(1);
    }
    if let Ok(mut queue) = pending().lock() {
        queue.retain(|_, p| p.key != key);
    }
    scheduler::shared().cancel_scope(key);
    tasks::cancel_identity(key)
}
pub(super) fn cancel_pending_owner(state: &GuiState, id: &str) {
    if let Ok(mut queue) = pending().lock() {
        queue.retain(|_, entry| entry.request.plugin_id != id);
    }
    let _ = state
        .app_handle
        .emit("plugin-host-permission-requested", json!({"refresh":true}));
}
pub(super) fn invalidate(state: &GuiState, id: &str, key: &str) {
    let sessions = revoke_access(id, key);
    if let Some(query) = state
        .runtime
        .active_query_context()
        .filter(|q| sessions.contains(&q.session_id))
    {
        if state.runtime.cancel_query() {
            let _ = crate::events::emit_query_event(
                &state.app_handle,
                "cancelled",
                json!({"sessionId":query.session_id,"assistantMessageId":query.assistant_message_id,"message":"Plugin permission revoked"}),
            );
            let _ = crate::events::emit_query_event(
                &state.app_handle,
                "finished",
                json!({"sessionId":query.session_id}),
            );
        }
    }
    let _ = state
        .app_handle
        .emit("plugin-host-permission-requested", json!({"refresh":true}));
}
#[tauri::command(async)]
pub fn reset_plugin_host_permissions(
    plugin_id: String,
    revision: String,
    state: State<'_, GuiState>,
) -> Result<(), String> {
    let (p, c) = plugin(&state, &plugin_id)?;
    let key = fingerprint(&p, &c);
    if key != revision {
        return Err("Plugin or workspace changed; reload permissions".into());
    }
    let guard = GRANT_LOCK
        .lock()
        .map_err(|_| "Plugin grant lock poisoned")?;
    let path = grant_path(&state)?;
    let disk_lock = poem_plugins::persistence::exclusive_lock(&path.with_extension("lock"))?;
    let mut store = read_grants(&path)?;
    store.grants.remove(&key);
    store.policies.remove(&key);
    store.legacy_permissions.remove(&key);
    poem_plugins::persistence::revoke(&path, &key)?;
    write_store(&path, &store)?;
    drop(disk_lock);
    drop(guard);
    invalidate(&state, &plugin_id, &key);
    let _ = state.app_handle.emit(
        "plugin-host-grants-changed",
        json!({"pluginId":plugin_id,"revoked":true}),
    );
    Ok(())
}

fn paths(value: &Value, prefix: &str, out: &mut Vec<String>) {
    if let Some(map) = value.as_object().filter(|m| !m.is_empty()) {
        for (key, value) in map {
            let path = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };
            paths(value, &path, out);
        }
    } else {
        out.push(prefix.into());
    }
}
fn setting_keys(params: &Value) -> Result<Vec<String>, String> {
    poem_plugins::host_contract::settings_selection_keys(params)
}
fn resources_for_scope(scope: &str, method: &str, p: &Value) -> Result<Vec<String>, String> {
    if scope == "host.extensions.read" && method == "tools.call" {
        if !p
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|name| name.eq_ignore_ascii_case("Skill"))
        {
            return Err("Extension read authorization only applies to the Skill tool".into());
        }
        return resources(
            "skills.load",
            &json!({"id":p.get("input").and_then(|input|input.get("skill")).cloned().unwrap_or(Value::Null)}),
        );
    }
    resources(method, p)
}
fn resources(method: &str, p: &Value) -> Result<Vec<String>, String> {
    let get = |key: &str| p.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
    let result = match method {
        method if method.starts_with("storage.migrations.") => {
            storage_migrations::resources(method, p)?
        }
        "documents.open" => vec![workspace::document_resource(&text(p, "path")?)],
        "navigation.open" | "navigation.external" => vec![text(p, "url")?],
        "workspace.actions.register" | "workspace.actions.remove" | "workspace.actions.resolve" => {
            vec![text(p, "id")?]
        }
        "commands.register" | "commands.remove" => {
            vec![format!("command:{}", text(p, "name")?.to_ascii_lowercase())]
        }
        "commands.list" => vec!["commands:list".into()],
        "settings.read" | "settings.describe" => setting_keys(p)?,
        "storage.get"
        | "storage.readVersioned"
        | "storage.set"
        | "storage.remove"
        | "storage.compareAndSet" => vec![text(p, "key")?],
        "mcp.resources.list" | "mcp.resources.templates" | "mcp.prompts.list" => vec![format!(
            "mcp2:{}:list:{}",
            mcp_resource_component(&text(p, "id")?),
            mcp_resource_component(method)
        )],
        "mcp.resources.read" => vec![format!(
            "mcp2:{}:resource:{}",
            mcp_resource_component(&text(p, "id")?),
            mcp_resource_component(&text(p, "uri")?)
        )],
        "mcp.prompts.get" => vec![format!(
            "mcp2:{}:prompt:{}",
            mcp_resource_component(&text(p, "id")?),
            mcp_resource_component(&text(p, "name")?)
        )],
        "settings.patch" => {
            let updates = p
                .get("updates")
                .filter(|v| v.is_object())
                .ok_or("updates must be an object")?;
            let declared_scope = p
                .get("scope")
                .and_then(Value::as_str)
                .unwrap_or("workspace");
            let scope = if updates.get("default_work_directory").is_some()
                || updates.get("memory_local_services").is_some()
            {
                "user"
            } else {
                declared_scope
            };
            if !matches!(scope, "workspace" | "user") {
                return Err("Unknown settings scope".into());
            }
            let mut keys = vec![];
            paths(updates, "", &mut keys);
            keys.into_iter().map(|k| format!("{scope}:{k}")).collect()
        }
        "ui.settings" => vec![get("tab")],
        // Always the calling plugin's own settings; there is no plugin-chosen target.
        "pluginSettings.read" | "pluginSettings.write" => vec!["self".into()],
        "pages.create" | "pages.open" | "pages.remove" => vec![text(p, "id")?],
        "tools.call" => vec![text(p, "name")?],
        "tools.list" => vec!["list".into()],
        "extensions.install" => vec![format!(
            "{}:{}",
            p.get("kind").and_then(Value::as_str).unwrap_or("plugin"),
            text(p, "source")?
        )],
        "extensions.remove" | "extensions.enable" => {
            vec![format!("{}:{}", text(p, "kind")?, text(p, "id")?)]
        }
        "skills.load" => vec![text(p, "id")?],
        "mcp.connect" | "mcp.disconnect" | "mcp.reconnect" => {
            vec![format!("mcp:{}", text(p, "id")?)]
        }
        "workspace.panels.create"
        | "workspace.panels.list"
        | "workspace.panels.open"
        | "workspace.panels.rename"
        | "workspace.panels.remove"
        | "chat.cards.upsert"
        | "chat.cards.list"
        | "chat.cards.remove"
        | "chat.copy"
        | "chat.exportMarkdown"
        | "chat.delete"
        | "chat.messages"
        | "chat.send"
        | "chat.append"
        | "chat.update"
        | "chat.cancel"
        | "chat.get"
        | "chat.rename"
        | "workspace.open" => {
            vec![text(p, "sessionId")?]
        }
        _ => vec![method.split('.').next_back().unwrap_or("*").into()],
    };
    if result.is_empty()
        || result.len() > 256
        || result
            .iter()
            .any(|r| r.trim().is_empty() || r.len() > 2048 || r.chars().any(char::is_control))
    {
        return Err("Too many permission resources".into());
    }
    Ok(result
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect())
}
fn decision(
    rules: &[Rule],
    grants: &[String],
    scope: &str,
    method: &str,
    resources: &[String],
) -> &'static str {
    let applicable = |r: &&Rule| {
        (r.scope == scope
            || r.effect == "deny"
                && poem_plugins::host_contract::legacy_replacements(&r.scope).contains(&scope))
            && matches(&r.method, method)
    };
    // A full settings read overlaps every narrower blacklist: never bypass it with '*'.
    if rules.iter().filter(applicable).any(|r| {
        r.effect == "deny"
            && resources.iter().any(|v| {
                deny_resource_matches(scope, r, v)
                    || (matches!(
                        method,
                        "settings.read" | "settings.describe" | "settings.patch"
                    ) && (v == "*"
                        || (if r.resource_match == Some(ResourceMatch::Exact) {
                            r.resource.starts_with(&format!("{v}."))
                        } else {
                            wildcard(&r.resource, &format!("{v}."), true)
                        })
                        || v.starts_with(&format!("{}.", r.resource))))
            })
    }) {
        return "deny";
    }
    if resources.iter().all(|v| {
        rules.iter().filter(applicable).any(|r| {
            r.effect == "allow"
                && r.lease.as_ref().is_none_or(Lease::active)
                && rule_resource_matches(scope, r, v)
        })
    }) || grants.iter().any(|g| g == scope)
    {
        "allow"
    } else {
        "ask"
    }
}
struct RemovePending(String);
impl Drop for RemovePending {
    fn drop(&mut self) {
        if let Ok(mut map) = pending().lock() {
            map.remove(&self.0);
        }
    }
}
async fn authorize_inner(
    state: &GuiState,
    id: &str,
    scope: &str,
    method: &str,
    params: &Value,
) -> Result<Authorization, String> {
    let (installed, context) = plugin(state, id)?;
    ensure_enabled(&installed, &context)?;
    let requested = requested(&installed);
    if !requested.iter().any(|s| s == scope) {
        return Err(format!("Plugin manifest must declare {scope}"));
    }
    let key = fingerprint(&installed, &context);
    let resources = resources_for_scope(scope, method, params)?;
    let initial_generation = generation(state, &key)?;
    let (current_rules, current_grants) = permission_snapshot(state, &key)?;
    match decision(&current_rules, &current_grants, scope, method, &resources) {
        "allow" => {
            return Ok(authorization(
                &current_rules,
                &current_grants,
                scope,
                method,
                &resources,
            ));
        }
        "deny" => return Err(format!("Plugin permission denied by blacklist: {method}")),
        _ => {}
    }
    let id_request = uuid::Uuid::new_v4().to_string();
    let request = Request {
        id: id_request.clone(),
        plugin_id: id.into(),
        plugin_name: installed.manifest.id.clone(),
        workspace: context.workspace_root.display().to_string(),
        scope: scope.into(),
        method: method.into(),
        resources,
        reauthorization: installed.manifest.permissions.iter().any(|legacy| {
            poem_plugins::host_contract::legacy_replacements(legacy).contains(&scope)
        }),
    };
    let (tx, rx) = oneshot::channel();
    {
        let mut map = pending().lock().map_err(|_| "Permission queue poisoned")?;
        if map.len() >= 32 || map.values().filter(|p| p.request.plugin_id == id).count() >= 8 {
            return Err("Too many pending plugin permissions".into());
        }
        map.insert(
            id_request.clone(),
            Pending {
                request: request.clone(),
                key: key.clone(),
                generation: initial_generation.clone(),
                sequence: NEXT_REQUEST.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                reply: tx,
            },
        );
    }
    let _cleanup = RemovePending(id_request);
    let _ = state
        .app_handle
        .emit("plugin-host-permission-requested", &request);
    let answer = tokio::time::timeout(Duration::from_secs(300), rx)
        .await
        .map_err(|_| "Plugin permission request timed out")?
        .map_err(|_| "Plugin permission request cancelled")?;
    let (current, current_context) = plugin(state, id)?;
    ensure_enabled(&current, &current_context)?;
    if fingerprint(&current, &current_context) != key {
        return Err("Plugin or workspace changed while awaiting permission".into());
    }
    if generation(state, &key)? != initial_generation {
        return Err("Plugin permissions changed while awaiting approval".into());
    }
    if !matches!(answer.as_str(), "allow" | "allow_once") {
        return Err("Plugin permission denied by user".into());
    }
    if decision(&rules(state, &key)?, &[], scope, method, &request.resources) == "deny" {
        return Err("Plugin permission revoked while awaiting approval".into());
    }
    if answer == "allow_once" {
        return Ok(Authorization::unlimited());
    }
    let (rules, grants) = permission_snapshot(state, &key)?;
    let receipt = authorization(&rules, &grants, scope, method, &request.resources);
    receipt.check()?;
    Ok(receipt)
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditEntry {
    plugin_id: String,
    identity: String,
    method: String,
    scope: String,
    allowed: bool,
    reason: String,
    resource_count: usize,
    timestamp: u64,
}
static AUDIT: OnceLock<Mutex<std::collections::VecDeque<AuditEntry>>> = OnceLock::new();
pub async fn authorize(
    state: &GuiState,
    id: &str,
    scope: &str,
    method: &str,
    params: &Value,
) -> Result<Authorization, String> {
    let identity = plugin(state, id)
        .map(|(p, c)| fingerprint(&p, &c))
        .unwrap_or_default();
    let result = authorize_inner(state, id, scope, method, params).await;
    if let Ok(mut log) = AUDIT.get_or_init(Mutex::default).lock() {
        if log.len() >= 200 {
            log.pop_front();
        }
        log.push_back(AuditEntry {
            plugin_id: id.into(),
            identity,
            reason: audit_reason(&result.as_ref().map(|_| ()).map_err(Clone::clone)).into(),
            method: method.into(),
            scope: scope.into(),
            allowed: result.is_ok(),
            resource_count: resources_for_scope(scope, method, params)
                .map(|r| r.len())
                .unwrap_or(0),
            timestamp: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
        });
    }
    result
}
fn audit_reason(result: &Result<(), String>) -> &'static str {
    match result {
        Ok(()) => "authorized",
        Err(error) if error.contains("manifest") => "manifest_missing",
        Err(error) if error.contains("blacklist") => "blacklist",
        Err(error) if error.contains("denied by user") => "user_denied",
        Err(error) if error.contains("changed") || error.contains("revoked") => "context_changed",
        Err(error) if error.contains("timed out") => "timeout",
        Err(error) if error.contains("cancelled") => "cancelled",
        Err(_) => "rejected",
    }
}
#[tauri::command(async)]
pub fn list_plugin_permission_audit(
    plugin_id: String,
    state: State<'_, GuiState>,
) -> Result<Vec<AuditEntry>, String> {
    let (p, c) = plugin(&state, &plugin_id)?;
    let identity = fingerprint(&p, &c);
    Ok(AUDIT
        .get_or_init(Mutex::default)
        .lock()
        .map_err(|_| "Permission audit lock poisoned")?
        .iter()
        .rev()
        .filter(|entry| entry.plugin_id == plugin_id && entry.identity == identity)
        .cloned()
        .collect())
}
pub fn recheck(
    state: &GuiState,
    id: &str,
    key: &str,
    scope: &str,
    method: &str,
    params: &Value,
) -> Result<(), String> {
    let (p, c) = plugin(state, id)?;
    ensure_enabled(&p, &c)?;
    if fingerprint(&p, &c) != key {
        return Err("Plugin or workspace changed during authorization".into());
    }
    if decision(
        &rules(state, key)?,
        &[],
        scope,
        method,
        &resources_for_scope(scope, method, params)?,
    ) == "deny"
    {
        return Err("Plugin permission revoked during authorization".into());
    }
    Ok(())
}
pub fn select_settings(mut value: Value, params: &Value) -> Result<Value, String> {
    let keys = setting_keys(params)?;
    if keys == ["*"] {
        return Ok(value);
    }
    fn selected(value: &Value, prefix: &str, keys: &[String]) -> Option<Value> {
        if keys
            .iter()
            .any(|key| prefix == key || prefix.starts_with(&format!("{key}.")))
        {
            return Some(value.clone());
        }
        if !prefix.is_empty()
            && !keys
                .iter()
                .any(|key| key.starts_with(&format!("{prefix}.")))
        {
            return None;
        }
        match value {
            Value::Object(map) => Some(Value::Object(
                map.iter()
                    .filter_map(|(key, value)| {
                        let path = if prefix.is_empty() {
                            key.clone()
                        } else {
                            format!("{prefix}.{key}")
                        };
                        selected(value, &path, keys).map(|value| (key.clone(), value))
                    })
                    .collect(),
            )),
            Value::Array(items) => Some(Value::Array(
                items
                    .iter()
                    .enumerate()
                    .map(|(i, value)| {
                        selected(value, &format!("{prefix}.{i}"), keys).unwrap_or(Value::Null)
                    })
                    .collect(),
            )),
            _ => None,
        }
    }
    value = if let Some(config) = value.get("config") {
        json!({"config":selected(config,"",&keys).unwrap_or(json!({}))})
    } else {
        selected(&value, "", &keys).unwrap_or(json!({}))
    };
    Ok(value)
}
#[tauri::command]
pub fn list_plugin_host_permission_requests() -> Result<Vec<Request>, String> {
    let queue = pending().lock().map_err(|_| "Permission queue poisoned")?;
    let mut ordered = queue.values().collect::<Vec<_>>();
    ordered.sort_by_key(|item| item.sequence);
    Ok(ordered
        .into_iter()
        .map(|item| item.request.clone())
        .collect())
}
#[tauri::command(async)]
pub fn set_plugin_host_rules(
    plugin_id: String,
    rules: Vec<Rule>,
    revision: Option<String>,
    expected_rules: Option<Vec<Rule>>,
    state: State<'_, GuiState>,
) -> Result<(), String> {
    let (p, c) = plugin(&state, &plugin_id)?;
    if rules.iter().any(|r| {
        !requested(&p).contains(&r.scope)
            && !(r.effect == "deny"
                && !poem_plugins::host_contract::legacy_replacements(&r.scope).is_empty())
    }) {
        return Err("Plugin must declare each rule's scope".into());
    }
    let key = fingerprint(&p, &c);
    if revision.is_some_and(|r| r != key) {
        return Err("Plugin or workspace changed; reload permissions".into());
    }
    save_rules(
        &state,
        &plugin_id,
        key,
        rules,
        expected_rules.as_deref(),
        false,
        None,
    )
}
#[tauri::command(async)]
pub fn respond_plugin_host_permission(
    request_id: String,
    decision: String,
    state: State<'_, GuiState>,
) -> Result<(), String> {
    if !matches!(
        decision.as_str(),
        "allow_once"
            | "allow_always"
            | "allow_session"
            | "allow_15m"
            | "allow_1h"
            | "deny_once"
            | "deny_always"
    ) {
        return Err("Invalid permission decision".into());
    }
    let item = pending()
        .lock()
        .map_err(|_| "Permission queue poisoned")?
        .remove(&request_id)
        .ok_or("Permission request expired")?;
    let (p, c) = plugin(&state, &item.request.plugin_id)?;
    ensure_enabled(&p, &c)?;
    if fingerprint(&p, &c) != item.key {
        return Err("Plugin or workspace changed".into());
    }
    if generation(&state, &item.key)? != item.generation {
        return Err("Plugin permissions changed while awaiting approval".into());
    }
    if decision.ends_with("always")
        || matches!(
            decision.as_str(),
            "allow_session" | "allow_15m" | "allow_1h"
        )
    {
        let mut list = vec![];
        for resource in &item.request.resources {
            list.push(Rule {
                scope: item.request.scope.clone(),
                method: item.request.method.clone(),
                resource: resource.clone(),
                resource_match: Some(remembered_resource_match(&item.request.method, resource)),
                lease: match decision.as_str() {
                    "allow_session" => Some(Lease {
                        issued_at: unix_seconds(),
                        expires_at: None,
                        session_id: Some(session_id().into()),
                    }),
                    "allow_15m" | "allow_1h" => Some(Lease {
                        issued_at: unix_seconds(),
                        expires_at: Some(
                            unix_seconds() + if decision == "allow_15m" { 900 } else { 3600 },
                        ),
                        session_id: None,
                    }),
                    _ => None,
                },
                effect: if decision.starts_with("allow") {
                    "allow"
                } else {
                    "deny"
                }
                .into(),
            });
        }
        save_rules(
            &state,
            &item.request.plugin_id,
            item.key,
            list,
            None,
            true,
            Some(&item.generation),
        )?;
    }
    let _ = item.reply.send(
        if decision == "allow_once" {
            "allow_once"
        } else if decision.starts_with("allow") {
            "allow"
        } else {
            "deny"
        }
        .into(),
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    #[test]
    fn exact_resource_rules_do_not_expand_literal_stars_and_legacy_allows_need_consent() {
        let literal = "https://example.test/report*";
        let mut rule = Rule {
            scope: "host.navigation.external".into(),
            method: "navigation.external".into(),
            resource: literal.into(),
            resource_match: Some(remembered_resource_match("navigation.external", literal)),
            effect: "allow".into(),
            lease: None,
        };
        assert!(rule_resource_matches(&rule.scope, &rule, literal));
        assert!(!rule_resource_matches(
            &rule.scope,
            &rule,
            "https://example.test/report-private"
        ));
        rule.resource_match = None;
        assert!(!rule_resource_matches(&rule.scope, &rule, literal));
        rule.effect = "deny".into();
        assert!(rule_resource_matches(
            &rule.scope,
            &rule,
            "https://example.test/report-private"
        ));
        rule.effect = "allow".into();
        rule.resource_match = Some(ResourceMatch::Glob);
        assert!(rule_resource_matches(
            &rule.scope,
            &rule,
            "https://example.test/report-private"
        ));
        assert_eq!(
            remembered_resource_match("settings.read", "*"),
            ResourceMatch::Glob
        );
        assert_eq!(
            remembered_resource_match("storage.get", "*"),
            ResourceMatch::Exact
        );
        let json = serde_json::to_value(&rule).unwrap();
        assert_eq!(json["resourceMatch"], "glob");
        assert_eq!(serde_json::from_value::<Rule>(json).unwrap(), rule);
        rule.scope = "host.documents.read".into();
        rule.resource = r"D:\Private\*".into();
        rule.resource_match = Some(ResourceMatch::Exact);
        assert!(rule_resource_matches(&rule.scope, &rule, "d:/private/*"));
        assert!(!rule_resource_matches(
            &rule.scope,
            &rule,
            "d:/private/passwords"
        ));
    }
    #[test]
    fn wildcard_literal_star_targets_follow_glob_semantics() {
        fn reference(pattern: &[u8], value: &[u8]) -> bool {
            match pattern.split_first() {
                None => value.is_empty(),
                Some((&b'*', rest)) => (0..=value.len()).any(|n| reference(rest, &value[n..])),
                Some((head, rest)) => value.first() == Some(head) && reference(rest, &value[1..]),
            }
        }
        assert!(super::matches("*secret", "*prefix-secret"));
        let mut values = vec![String::new()];
        for _ in 0..4 {
            let old = values.clone();
            for word in old {
                for c in ['a', 'b', '*'] {
                    values.push(format!("{word}{c}"));
                }
            }
            values.sort();
            values.dedup();
        }
        for pattern in &values {
            for value in &values {
                assert_eq!(
                    super::matches(pattern, value),
                    reference(pattern.as_bytes(), value.as_bytes()),
                    "pattern={pattern:?} value={value:?}"
                );
            }
        }
        let deny = Rule {
            resource_match: Some(ResourceMatch::Glob),
            lease: None,
            scope: "host.tools.execute".into(),
            method: "tools.call".into(),
            resource: "*secret".into(),
            effect: "deny".into(),
        };
        assert_eq!(
            decision(
                &[deny],
                &["host.tools.execute".into()],
                "host.tools.execute",
                "tools.call",
                &["*prefix-secret".into()]
            ),
            "deny"
        );
    }
    use super::*;
    #[test]
    fn mcp_resource_rules_are_unambiguous_and_legacy_denies_survive() {
        let a = resources(
            "mcp.resources.read",
            &json!({"id":"a","uri":"b:resource:c"}),
        )
        .unwrap();
        let b = resources(
            "mcp.resources.read",
            &json!({"id":"a:resource:b","uri":"c"}),
        )
        .unwrap();
        assert_ne!(a, b);
        let allow = Rule {
            resource_match: Some(ResourceMatch::Glob),
            scope: "host.mcp.resources.read".into(),
            method: "mcp.resources.read".into(),
            resource: a[0].clone(),
            effect: "allow".into(),
            lease: None,
        };
        assert_eq!(
            decision(&[allow.clone()], &[], &allow.scope, &allow.method, &a),
            "allow"
        );
        assert_eq!(
            decision(&[allow.clone()], &[], &allow.scope, &allow.method, &b),
            "ask"
        );
        let literal =
            resources("mcp.prompts.get", &json!({"id":"server","name":"review*"})).unwrap();
        let other = resources(
            "mcp.prompts.get",
            &json!({"id":"server","name":"review-private"}),
        )
        .unwrap();
        assert!(!matches(&literal[0], &other[0]));
        let legacy = "mcp:a:resource:b:resource:c";
        let mut old = allow.clone();
        old.resource = legacy.into();
        assert_eq!(
            decision(&[old.clone()], &[], &old.scope, &old.method, &a),
            "ask"
        );
        old.effect = "deny".into();
        assert_eq!(
            decision(
                &[old.clone()],
                &[old.scope.clone()],
                &old.scope,
                &old.method,
                &a
            ),
            "deny"
        );
        assert_eq!(
            decision(&[old.clone()], &[], &old.scope, &old.method, &b),
            "deny"
        );
        for value in ["a:b", "a%3Ab", "中文*%:", "line\nbreak"] {
            assert_eq!(
                decode_mcp_component(&mcp_resource_component(value)).as_deref(),
                Some(value)
            );
        }
    }
    #[test]
    fn skill_tool_secondary_resources_use_actual_skill_identity() {
        let params =
            json!({"name":"sKiLl","input":{"skill":"publisher:review","args":"private prompt"}});
        assert_eq!(
            resources_for_scope("host.tools.execute", "tools.call", &params).unwrap(),
            vec!["sKiLl"]
        );
        assert_eq!(
            resources_for_scope("host.extensions.read", "tools.call", &params).unwrap(),
            vec!["publisher:review"]
        );
        for input in [
            json!({}),
            json!({"skill":""}),
            json!({"skill":"bad\nname"}),
            json!({"skill":42}),
        ] {
            assert!(
                resources_for_scope(
                    "host.extensions.read",
                    "tools.call",
                    &json!({"name":"Skill","input":input})
                )
                .is_err()
            );
        }
        assert!(
            resources_for_scope(
                "host.extensions.read",
                "tools.call",
                &json!({"name":"Read","input":{"skill":"review"}})
            )
            .is_err()
        );
        let rule = Rule {
            resource_match: Some(ResourceMatch::Glob),
            scope: "host.extensions.read".into(),
            method: "tools.call".into(),
            resource: "publisher:review".into(),
            effect: "allow".into(),
            lease: None,
        };
        assert!(validate(&[rule.clone()]).is_ok());
        assert_eq!(
            decision(
                &[rule.clone()],
                &[],
                "host.extensions.read",
                "tools.call",
                &["publisher:review".into()]
            ),
            "allow"
        );
        assert_ne!(
            decision(
                &[rule],
                &[],
                "host.extensions.read",
                "tools.call",
                &["other:review".into()]
            ),
            "allow"
        );
    }
    #[test]
    fn secondary_permission_rules_cover_settings_and_explicit_migration_keys() {
        for (method, scope) in poem_plugins::host_contract::SECONDARY_METHODS {
            let item = Rule {
                resource_match: Some(ResourceMatch::Glob),
                scope: (*scope).into(),
                method: (*method).into(),
                resource: "*".into(),
                effect: "allow".into(),
                lease: None,
            };
            assert!(validate(&[item]).is_ok(), "{scope} must support {method}");
        }
        assert_eq!(resources("storage.migrations.commit",&json!({"expectedRevision":"initial","fromVersion":0,"toVersion":1,"changes":[{"key":"draft","value":null},{"key":"old","remove":true}]})).unwrap(),vec!["draft","old"]);
        assert!(
            resources(
                "storage.migrations.snapshot",
                &json!({"keys":["__host_pages"]})
            )
            .is_err()
        );
    }
    #[test]
    fn legacy_permissions_discard_allow_but_keep_blacklist_for_child_scopes() {
        let mut store = GrantStore::default();
        store.grants.insert(
            "owner".into(),
            vec![
                "host.chat".into(),
                "host.tools".into(),
                "host.storage".into(),
                "host.settings.read".into(),
            ],
        );
        let old_allow = Rule {
            resource_match: Some(ResourceMatch::Glob),
            scope: "host.chat".into(),
            method: "*".into(),
            resource: "*".into(),
            effect: "allow".into(),
            lease: None,
        };
        let old_deny = Rule {
            resource_match: Some(ResourceMatch::Glob),
            scope: "host.chat".into(),
            method: "chat.send".into(),
            resource: "private-session".into(),
            effect: "deny".into(),
            lease: None,
        };
        store
            .policies
            .insert("owner".into(), vec![old_allow, old_deny.clone()]);
        normalize_store(&mut store);
        assert_eq!(store.grants["owner"], vec!["host.settings.read"]);
        assert_eq!(store.policies["owner"], vec![old_deny]);
        assert_eq!(store.legacy_permissions["owner"].len(), 3);
        assert_eq!(
            decision(
                &store.policies["owner"],
                &store.grants["owner"],
                "host.chat.send",
                "chat.send",
                &["other-session".into()]
            ),
            "ask"
        );
        assert_eq!(
            decision(
                &store.policies["owner"],
                &["host.chat.send".into()],
                "host.chat.send",
                "chat.send",
                &["private-session".into()]
            ),
            "deny"
        );
        assert!(validate(&store.policies["owner"]).is_ok());
        let before = serde_json::to_value(&store).unwrap();
        normalize_store(&mut store);
        assert_eq!(serde_json::to_value(&store).unwrap(), before);
    }
    #[test]
    fn legacy_wildcard_blacklist_does_not_expand_or_cross_permission_families() {
        let deny = Rule {
            resource_match: Some(ResourceMatch::Glob),
            scope: "host.tools".into(),
            method: "*".into(),
            resource: "*".into(),
            effect: "deny".into(),
            lease: None,
        };
        assert_eq!(
            decision(
                &[deny.clone()],
                &["host.tools.execute".into()],
                "host.tools.execute",
                "tools.call",
                &["Read".into()]
            ),
            "deny"
        );
        assert_eq!(
            decision(
                &[deny.clone()],
                &["host.mcp.prompts.read".into()],
                "host.mcp.prompts.read",
                "mcp.prompts.get",
                &["mcp:a:prompt:p".into()]
            ),
            "deny"
        );
        assert_eq!(
            decision(
                &[deny],
                &["host.chat.send".into()],
                "host.chat.send",
                "chat.send",
                &["session".into()]
            ),
            "allow"
        );
        assert_eq!(
            resources("storage.readVersioned", &json!({"key":"theme"})).unwrap(),
            vec!["theme"]
        );
        assert_eq!(
            resources(
                "storage.compareAndSet",
                &json!({"key":"theme","expectedVersion":"v1"})
            )
            .unwrap(),
            vec!["theme"]
        );
    }
    #[test]
    fn expired_and_previous_application_leases_never_authorize() {
        let mut temporary = rule("allow", "theme");
        let now = unix_seconds();
        temporary.lease = Some(Lease {
            issued_at: now - 20,
            expires_at: Some(now - 1),
            session_id: None,
        });
        assert_eq!(
            decision(
                &[temporary.clone()],
                &[],
                "host.settings.read",
                "settings.read",
                &["theme".into()]
            ),
            "ask"
        );
        temporary.lease = Some(Lease {
            issued_at: now,
            expires_at: None,
            session_id: Some(uuid::Uuid::new_v4().to_string()),
        });
        assert_eq!(
            decision(
                &[temporary.clone()],
                &[],
                "host.settings.read",
                "settings.read",
                &["theme".into()]
            ),
            "ask"
        );
        temporary.lease.as_mut().unwrap().session_id = Some(session_id().into());
        assert_eq!(
            decision(
                &[temporary],
                &[],
                "host.settings.read",
                "settings.read",
                &["theme".into()]
            ),
            "allow"
        );
    }
    #[test]
    fn lease_receipt_uses_coverage_and_monotonic_deadline() {
        let now = unix_seconds();
        let mut temporary = rule("allow", "theme");
        temporary.lease = Some(Lease {
            issued_at: now,
            expires_at: Some(now + 60),
            session_id: None,
        });
        let receipt = authorization(
            &[temporary.clone()],
            &[],
            "host.settings.read",
            "settings.read",
            &["theme".into()],
        );
        assert_eq!(receipt.expires_at, Some(now + 60));
        assert!(receipt.check().is_ok());
        let permanent = rule("allow", "theme");
        assert!(
            authorization(
                &[temporary, permanent],
                &[],
                "host.settings.read",
                "settings.read",
                &["theme".into()]
            )
            .expires_at
            .is_none()
        );
        let expired = Authorization {
            deadline: Some(std::time::Instant::now()),
            expires_at: Some(now + 60),
            issued_at: now,
        };
        assert!(expired.check().is_err());
    }
    #[test]
    fn leased_blacklists_and_unbounded_timed_grants_are_rejected() {
        let now = unix_seconds();
        let mut invalid = rule("deny", "*");
        invalid.lease = Some(Lease {
            issued_at: now,
            expires_at: Some(now + 60),
            session_id: None,
        });
        assert!(validate(&[invalid.clone()]).is_err());
        invalid.effect = "allow".into();
        invalid.lease.as_mut().unwrap().expires_at = Some(now + 31 * 86400);
        assert!(validate(&[invalid]).is_err());
    }
    #[test]
    fn process_rule_writer_fixture() {
        let Some(path) = std::env::var_os("POEM_GRANT_FIXTURE_PATH") else {
            return;
        };
        let worker = std::env::var("POEM_GRANT_FIXTURE_WORKER").unwrap();
        for index in 0..10 {
            save_rules_at(
                Path::new(&path),
                "owner",
                vec![Rule {
                    resource_match: Some(ResourceMatch::Glob),
                    lease: None,
                    scope: "host.settings.read".into(),
                    method: "settings.read".into(),
                    resource: format!("field.{worker}.{index}"),
                    effect: "allow".into(),
                }],
                None,
                true,
                None,
            )
            .unwrap();
        }
    }
    #[test]
    fn independent_process_rule_appends_preserve_every_rule_and_detect_stale_edit() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("grants.json");
        let workers: Vec<_> = (0..4)
            .map(|worker| {
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "commands::plugin_host::policy::tests::process_rule_writer_fixture",
                        "--nocapture",
                    ])
                    .env("POEM_GRANT_FIXTURE_PATH", &path)
                    .env("POEM_GRANT_FIXTURE_WORKER", worker.to_string())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::piped())
                    .spawn()
                    .unwrap()
            })
            .collect();
        for worker in workers {
            let output = worker.wait_with_output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let store = read_grants(&path).unwrap();
        assert_eq!(store.policies["owner"].len(), 40);
        assert!(save_rules_at(&path, "owner", vec![], Some(&[]), false, None).is_err());
        assert_eq!(read_grants(&path).unwrap().policies["owner"].len(), 40);
        let before = poem_plugins::persistence::revocation_token(&path, "owner").unwrap();
        assert!(save_rules_at(&path, "owner", vec![], None, false, None).unwrap());
        assert_ne!(
            before,
            poem_plugins::persistence::revocation_token(&path, "owner").unwrap()
        );
        assert!(read_grants(&path).unwrap().policies["owner"].is_empty());
        assert!(save_rules_at(&path, "owner", vec![], None, true, Some(&before)).is_err());
    }
    /// Smallest params each registered method accepts at normalization time.
    fn minimal_host_params(method: &str) -> Value {
        let uuid = "00000000-0000-4000-8000-000000000000";
        match method {
            "commands.register" => json!({"name":"review","content":"Review the change"}),
            "commands.remove" => json!({"name":"review","expectedRevision":uuid}),
            "chat.delete"
            | "chat.messages"
            | "chat.cancel"
            | "chat.copy"
            | "chat.exportMarkdown"
            | "chat.get"
            | "workspace.open"
            | "workspace.panels.list"
            | "chat.cards.list" => json!({"sessionId":"session-1"}),
            "chat.rename" => json!({"sessionId":"session-1","title":"Renamed"}),
            "chat.send" => json!({"sessionId":"session-1","prompt":"hello"}),
            "chat.append" => json!({"sessionId":"session-1","text":"hello"}),
            "chat.update" => {
                json!({"sessionId":"session-1","messageId":"message-1","text":"hello"})
            }
            "workspace.panels.create" => {
                json!({"sessionId":"session-1","id":"panel-1","title":"Panel","html":"<p>x</p>"})
            }
            "workspace.panels.rename" => {
                json!({"sessionId":"session-1","id":"panel-1","title":"Panel"})
            }
            "workspace.panels.open" | "workspace.panels.remove" => {
                json!({"sessionId":"session-1","id":"panel-1"})
            }
            "chat.cards.upsert" => {
                json!({"sessionId":"session-1","id":"card-1","title":"Card","body":"body"})
            }
            "chat.cards.remove" => json!({"sessionId":"session-1","id":"card-1"}),
            "workspace.actions.register" => {
                json!({"id":"action-1","title":"Action","target":{"type":"plugin"}})
            }
            "workspace.actions.remove" => json!({"id":"action-1"}),
            "workspace.actions.resolve" => json!({"id":"action-1","revision":"r1"}),
            "documents.open" => json!({"path":"notes.md"}),
            "navigation.open" | "navigation.external" => json!({"url":"https://example.com/"}),
            "storage.get" | "storage.readVersioned" | "storage.remove" => {
                json!({"key":"public.key"})
            }
            "storage.set" => json!({"key":"public.key","value":1}),
            "storage.compareAndSet" => {
                json!({"key":"public.key","expectedRevision":"initial","value":1})
            }
            "storage.migrations.snapshot" => json!({"keys":["public.key"]}),
            "storage.migrations.commit" => {
                json!({"expectedRevision":"initial","fromVersion":1,"toVersion":2,"changes":[]})
            }
            "storage.migrations.recover"
            | "storage.migrations.restoreBackup"
            | "storage.migrations.releaseBackup" => {
                json!({"confirm":true,"preview":{"revision":"initial","pending":false,"backup_available":true,"keys":[],"from_version":1,"to_version":2,"journal_id":null}})
            }
            "ui.settings" => json!({"tab":"general"}),
            "settings.patch" => json!({"updates":{}}),
            "pluginSettings.write" => json!({"values":{"enabled":true}}),
            "skills.install" | "mcp.install" | "extensions.install" => {
                json!({"source":"plugin.pvix"})
            }
            "skills.load"
            | "skills.remove"
            | "mcp.remove"
            | "mcp.connect"
            | "mcp.disconnect"
            | "mcp.reconnect"
            | "mcp.resources.list"
            | "mcp.resources.templates"
            | "mcp.prompts.list"
            | "pages.open"
            | "pages.remove" => json!({"id":"item-1"}),
            "extensions.remove" => json!({"kind":"plugin","id":"item-1"}),
            "extensions.enable" => json!({"kind":"plugin","id":"item-1","enabled":true}),
            "skills.enable" | "mcp.enable" => json!({"id":"item-1","enabled":true}),
            "mcp.resources.read" => json!({"id":"item-1","uri":"file:///x"}),
            "mcp.prompts.get" => json!({"id":"item-1","name":"prompt-1"}),
            "tools.call" => json!({"sessionId":"session-1","name":"Read"}),
            "pages.create" => json!({"id":"page-1","title":"Page","html":"<p>x</p>"}),
            _ => json!({}),
        }
    }
    #[test]
    fn catalog_primary_scopes_match_actual_dispatch() {
        for (method, scope) in poem_plugins::host_contract::METHODS {
            let (canonical, _) = super::super::normalize_component_request(
                (*method).into(),
                minimal_host_params(method),
            )
            .unwrap();
            assert!(
                catalog()
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| entry["scope"] == *scope
                        && entry["methods"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|name| name == &canonical)),
                "missing catalog method {method}"
            );
        }

        for entry in catalog().as_array().unwrap() {
            let scope = entry["scope"].as_str().unwrap();
            if matches!(scope, "host.settings.secrets" | "host.security.manage") {
                continue;
            }
            for method in entry["methods"].as_array().unwrap() {
                assert!(
                    poem_plugins::host_contract::scope_supports_method(
                        scope,
                        method.as_str().unwrap()
                    ),
                    "catalog disagrees for {method}"
                );
            }
        }
    }
    #[test]
    fn revocation_closes_pending_prompts_and_cancels_native_tasks() {
        let key = uuid::Uuid::new_v4().to_string();
        let owner = uuid::Uuid::new_v4().to_string();
        let request_id = uuid::Uuid::new_v4().to_string();
        let (tx, mut rx) = oneshot::channel();
        let (control, _) =
            tasks::begin(&owner, &key, "tool", "tools.call", &json!({"name":"Read"})).unwrap();
        let other = uuid::Uuid::new_v4().to_string();
        let (unrelated, _) =
            tasks::begin(&owner, &other, "tool", "tools.call", &json!({})).unwrap();
        let (remove, _) =
            tasks::begin(&owner, &key, "remove", "extensions.remove", &json!({})).unwrap();
        let (enable, _) =
            tasks::begin(&owner, &key, "enable", "extensions.enable", &json!({})).unwrap();
        pending().lock().unwrap().insert(
            request_id.clone(),
            Pending {
                request: Request {
                    id: request_id.clone(),
                    plugin_id: owner.clone(),
                    plugin_name: owner.clone(),
                    workspace: "test".into(),
                    scope: "host.tools.execute".into(),
                    method: "tools.call".into(),
                    resources: vec!["Read".into()],
                    reauthorization: false,
                },
                key: key.clone(),
                sequence: 0,
                generation: (0, String::new()),
                reply: tx,
            },
        );
        let before = epoch(&key);
        revoke_access(&owner, &key);
        assert_ne!(epoch(&key), before);
        assert!(!pending().lock().unwrap().contains_key(&request_id));
        assert!(rx.try_recv().is_err());
        assert!(control.is_cancelled());
        assert!(remove.is_cancelled());
        assert!(enable.is_cancelled());
        assert!(
            !unrelated.is_cancelled(),
            "another workspace/content identity of the same plugin must remain active"
        );
        tasks::finish(&key, "tool", &Err("revoked".into()));
        tasks::finish(&key, "remove", &Err("revoked".into()));
        tasks::finish(&key, "enable", &Err("revoked".into()));
        tasks::finish(&other, "tool", &Err("fixture complete".into()));
    }
    #[test]
    fn windows_file_rules_ignore_slashes_and_case_without_affecting_unix() {
        let item = Rule {
            resource_match: Some(ResourceMatch::Glob),
            lease: None,
            scope: "host.documents.read".into(),
            method: "documents.open".into(),
            resource: r"D:\Private\*".into(),
            effect: "deny".into(),
        };
        assert_eq!(
            decision(
                &[item],
                &["host.documents.read".into()],
                "host.documents.read",
                "documents.open",
                &["d:/private/file.md".into()]
            ),
            "deny"
        );
        let item = Rule {
            resource_match: Some(ResourceMatch::Glob),
            lease: None,
            scope: "host.documents.read".into(),
            method: "documents.open".into(),
            resource: "/Private/*".into(),
            effect: "deny".into(),
        };
        assert_eq!(
            decision(
                &[item],
                &[],
                "host.documents.read",
                "documents.open",
                &["/private/file.md".into()]
            ),
            "ask"
        );
    }
    #[test]
    fn remembering_rules_deduplicates_and_stale_editors_cannot_overwrite() {
        let old = vec![rule("allow", "theme")];
        let new = vec![rule("deny", "api.*")];
        let merged = merge_rules(&old, new.clone(), None, true).unwrap();
        assert_eq!(merged.len(), 2);
        assert_eq!(
            merge_rules(&merged, new.clone(), None, true).unwrap().len(),
            2
        );
        assert!(merge_rules(&merged, new, Some(&old), false).is_err());
    }
    #[test]
    fn rules_reject_scope_method_mismatch_and_controls() {
        let mut item = Rule {
            resource_match: Some(ResourceMatch::Glob),
            lease: None,
            scope: "host.chat.read".into(),
            method: "settings.patch".into(),
            resource: "*".into(),
            effect: "allow".into(),
        };
        assert!(validate(&[item.clone()]).is_err());
        item.method = "chat.*".into();
        assert!(validate(&[item.clone()]).is_ok());
        item.method = "chat.send\n".into();
        assert!(validate(&[item]).is_err());
    }
    #[test]
    fn describe_cannot_bypass_child_setting_blacklist() {
        let item = Rule {
            resource_match: Some(ResourceMatch::Glob),
            lease: None,
            scope: "host.settings.read".into(),
            method: "settings.*".into(),
            resource: "api_profiles.*".into(),
            effect: "deny".into(),
        };
        assert_eq!(
            decision(
                &[item],
                &["host.settings.read".into()],
                "host.settings.read",
                "settings.describe",
                &["*".into()]
            ),
            "deny"
        );
    }
    #[test]
    fn empty_and_control_resources_are_invalid() {
        assert!(resources("ui.settings", &json!({})).is_err());
        assert!(resources("chat.messages", &json!({"sessionId":"id\n"})).is_err());
    }
    #[test]
    fn audit_never_includes_raw_request_contents() {
        assert_eq!(
            audit_reason(&Err(
                "Plugin permission denied by user: secret-message".into()
            )),
            "user_denied"
        );
        assert_eq!(audit_reason(&Ok(())), "authorized");
    }
    fn rule(effect: &str, resource: &str) -> Rule {
        Rule {
            resource_match: Some(ResourceMatch::Glob),
            lease: None,
            scope: "host.settings.read".into(),
            method: "settings.read".into(),
            resource: resource.into(),
            effect: effect.into(),
        }
    }
    #[test]
    fn workspace_extensions_use_scoped_resources() {
        assert_eq!(
            resources("commands.register", &json!({"name":"review"})).unwrap(),
            vec!["command:review"]
        );
        assert_eq!(
            resources("commands.remove", &json!({"name":"review"})).unwrap(),
            vec!["command:review"]
        );
        assert_eq!(
            resources("commands.register", &json!({"name":"Office"})).unwrap(),
            vec!["command:office"]
        );
        assert_eq!(
            resources("commands.remove", &json!({"name":"OFFICE"})).unwrap(),
            vec!["command:office"]
        );
        assert_eq!(
            resources("commands.register", &json!({"name":"list"})).unwrap(),
            vec!["command:list"]
        );
        assert_eq!(
            resources("commands.list", &json!({})).unwrap(),
            vec!["commands:list"]
        );
        assert_ne!(
            resources("commands.register", &json!({"name":"list"})).unwrap(),
            resources("commands.list", &json!({})).unwrap()
        );
        assert_eq!(
            resources("documents.open", &json!({"path":r"\\?\D:\work\report.pdf"})).unwrap(),
            vec!["D:/work/report.pdf"]
        );
        assert_eq!(
            resources(
                "navigation.external",
                &json!({"url":"https://example.com/docs"})
            )
            .unwrap(),
            vec!["https://example.com/docs"]
        );
        assert_eq!(
            resources("workspace.actions.register", &json!({"id":"report"})).unwrap(),
            vec!["report"]
        );
        let rule = Rule {
            resource_match: Some(ResourceMatch::Glob),
            lease: None,
            scope: "host.documents.read".into(),
            method: "documents.open".into(),
            resource: "D:/work/private/*".into(),
            effect: "deny".into(),
        };
        assert_eq!(
            decision(
                &[rule],
                &["host.documents.read".into()],
                "host.documents.read",
                "documents.open",
                &["D:/work/private/report.pdf".into()]
            ),
            "deny"
        );
    }
    #[test]
    fn session_and_mcp_mutations_use_specific_resource_rules() {
        for method in ["chat.get", "chat.rename", "workspace.open"] {
            assert_eq!(
                resources(method, &json!({"sessionId":"session-a"})).unwrap(),
                vec!["session-a"]
            );
            assert!(resources(method, &json!({})).is_err());
        }
        assert_eq!(
            resources("mcp.reconnect", &json!({"id":"server-a"})).unwrap(),
            vec!["mcp:server-a"]
        );
        assert_eq!(
            resources("extensions.remove", &json!({"kind":"skill","id":"skill-a"})).unwrap(),
            vec!["skill:skill-a"]
        );
        let deny = Rule {
            resource_match: Some(ResourceMatch::Glob),
            lease: None,
            scope: "host.chat".into(),
            method: "chat.rename".into(),
            resource: "session-a".into(),
            effect: "deny".into(),
        };
        assert_eq!(
            decision(
                &[deny],
                &["host.chat.write".into()],
                "host.chat.write",
                "chat.rename",
                &["session-a".into()]
            ),
            "deny"
        );
    }
    #[test]
    fn blacklist_overrides_grant_and_whitelist() {
        assert_eq!(
            decision(
                &[rule("allow", "*"), rule("deny", "api.*")],
                &["host.settings.read".into()],
                "host.settings.read",
                "settings.read",
                &["api.key".into()]
            ),
            "deny"
        );
    }
    #[test]
    fn full_read_cannot_bypass_narrow_blacklist() {
        assert_eq!(
            decision(
                &[rule("deny", "api.*")],
                &[],
                "host.settings.read",
                "settings.read",
                &["*".into()]
            ),
            "deny"
        );
        assert_eq!(
            decision(
                &[rule("deny", "api.key")],
                &[],
                "host.settings.read",
                "settings.read",
                &["api".into()]
            ),
            "deny"
        );
    }
    #[test]
    fn whitelist_is_method_and_resource_scoped() {
        let r = vec![rule("allow", "appearance.*")];
        assert_eq!(
            decision(
                &r,
                &[],
                "host.settings.read",
                "settings.read",
                &["appearance.theme".into()]
            ),
            "allow"
        );
        assert_eq!(
            decision(
                &r,
                &[],
                "host.settings.read",
                "settings.read",
                &["api".into()]
            ),
            "ask"
        );
        assert_eq!(
            decision(
                &r,
                &[],
                "host.settings.read",
                "settings.patch",
                &["appearance.theme".into()]
            ),
            "ask"
        );
    }
    #[test]
    fn settings_selection_never_returns_other_branches() {
        assert_eq!(
            select_settings(
                json!({"api":{"key":"secret"},"appearance":{"theme":"dark","font":14}}),
                &json!({"keys":["appearance.theme"]})
            )
            .unwrap(),
            json!({"appearance":{"theme":"dark"}})
        );
    }
    #[test]
    fn write_resources_include_scope_and_each_modified_path() {
        assert_eq!(
            resources(
                "settings.patch",
                &json!({"scope":"user","updates":{"appearance":{"theme":"dark"},"language":"zh"}})
            )
            .unwrap(),
            vec!["user:appearance.theme", "user:language"]
        );
    }
    #[test]
    fn array_selection_does_not_leak_sibling_profiles_or_fields() {
        assert_eq!(select_settings(json!({"config":{"profiles":[{"name":"one","secret":"x"},{"name":"two","secret":"y"}]}}),&json!({"keys":["profiles.0.name"]})).unwrap(),json!({"config":{"profiles":[{"name":"one"},null]}}));
    }
    #[test]
    fn wildcard_blacklist_allows_unrelated_setting_roots() {
        let r = rule("deny", "profiles.*.secret");
        assert_eq!(
            decision(
                &[r.clone()],
                &[],
                "host.settings.read",
                "settings.read",
                &["language".into()]
            ),
            "ask"
        );
        assert_eq!(
            decision(
                &[r],
                &[],
                "host.settings.read",
                "settings.read",
                &["profiles.0".into()]
            ),
            "deny"
        );
    }
    #[test]
    fn snapshots_filter_config_without_leaking_metadata() {
        assert_eq!(
            select_settings(
                json!({"config":{"theme":"dark","api_key":"secret"},"sources":["private"]}),
                &json!({"keys":["theme"]})
            )
            .unwrap(),
            json!({"config":{"theme":"dark"}})
        );
    }
    #[test]
    fn global_only_settings_are_authorized_as_user_writes() {
        assert_eq!(
            resources(
                "settings.patch",
                &json!({"scope":"workspace","updates":{"default_work_directory":"D:/project"}})
            )
            .unwrap(),
            vec!["user:default_work_directory"]
        );
    }
    #[test]
    fn replacing_parent_cannot_bypass_nested_write_blacklist() {
        let r = Rule {
            resource_match: Some(ResourceMatch::Glob),
            lease: None,
            scope: "host.settings.write".into(),
            method: "settings.patch".into(),
            resource: "workspace:api.key".into(),
            effect: "deny".into(),
        };
        assert_eq!(
            decision(
                &[r],
                &["host.settings.write".into()],
                "host.settings.write",
                "settings.patch",
                &["workspace:api".into()]
            ),
            "deny"
        );
    }
    #[test]
    fn wildcard_and_validation_boundaries() {
        assert!(matches("mcp:*", "mcp:demo"));
        assert!(!matches("Read", "read"));
        assert!(!matches("a*b", "abc"));
        assert!(setting_keys(&json!({"keys":["*"]})).is_err());
        assert!(validate(&[rule("unknown", "*")]).is_err());
    }
}
