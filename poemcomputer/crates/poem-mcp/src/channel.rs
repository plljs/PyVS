//! MCP channel 通知和权限中继纯逻辑。
//!
//! 对齐 TS `channelAllowlist.ts`、`channelPermissions.ts` 和
//! `channelNotification.ts` 中不依赖 React/session/global feature gate 的部分。

use crate::naming::normalize_name_for_mcp;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Mutex;

pub const CHANNEL_MESSAGE_METHOD: &str = "notifications/poem/channel";
pub const CHANNEL_PERMISSION_METHOD: &str = "notifications/poem/channel/permission";
pub const CHANNEL_PERMISSION_REQUEST_METHOD: &str = "notifications/poem/channel/permission_request";
const DEFAULT_CHANNEL_QUEUE_CAPACITY: usize = 256;

/// channel allowlist 条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelAllowlistEntry {
    /// marketplace 名称。
    pub marketplace: String,
    /// plugin 名称。
    pub plugin: String,
}

/// 解析后的 channel session entry。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelEntry {
    /// entry 类型。
    pub kind: ChannelEntryKind,
    /// server 或 plugin 名称。
    pub name: String,
    /// plugin marketplace。
    pub marketplace: Option<String>,
    /// 是否为开发模式 bypass。
    pub dev: bool,
}

/// channel entry 类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelEntryKind {
    /// 裸 MCP server。
    Server,
    /// plugin channel。
    Plugin,
}

/// channel gate 输入上下文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelGateContext {
    /// runtime gate 是否开启。
    pub channels_enabled: bool,
    /// 当前 auth 是否为 OAuth。
    pub has_oauth_token: bool,
    /// 订阅类型。
    pub subscription: SubscriptionType,
    /// org policy 是否启用 channels。
    pub policy_channels_enabled: Option<bool>,
    /// org policy allowlist。
    pub org_allowlist: Option<Vec<ChannelAllowlistEntry>>,
    /// session `--channels` 条目。
    pub session_channels: Vec<ChannelEntry>,
    /// ledger allowlist。
    pub ledger_allowlist: Vec<ChannelAllowlistEntry>,
}

/// 订阅类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubscriptionType {
    /// 个人或未知。
    Individual,
    /// Team。
    Team,
    /// Enterprise。
    Enterprise,
}

impl SubscriptionType {
    /// 是否为受管理组织。
    pub fn is_managed(self) -> bool {
        matches!(self, Self::Team | Self::Enterprise)
    }
}

/// channel gate 结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelGateResult {
    /// 注册 channel handler。
    Register,
    /// 跳过并给出原因。
    Skip {
        /// 跳过类型。
        kind: ChannelGateSkipKind,
        /// 原因。
        reason: String,
    },
}

/// channel gate 跳过原因类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelGateSkipKind {
    /// 未声明 capability。
    Capability,
    /// runtime gate 关闭。
    Disabled,
    /// auth 不满足。
    Auth,
    /// org policy 不满足。
    Policy,
    /// session 未 opt-in。
    Session,
    /// marketplace 不匹配。
    Marketplace,
    /// allowlist 不满足。
    Allowlist,
}

/// channel permission response。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelPermissionResponse {
    /// allow/deny。
    pub behavior: ChannelPermissionBehavior,
    /// 来源 server。
    pub from_server: String,
}

/// channel permission behavior。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelPermissionBehavior {
    /// 允许。
    Allow,
    /// 拒绝。
    Deny,
}

/// 经过验证的入站 channel 消息，排队等待下一个模型轮次。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelInboundMessage {
    pub server: String,
    pub content: String,
    pub meta: HashMap<String, String>,
}

/// 来自 channel 服务器的经过验证的结构化权限响应。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelPermissionReply {
    pub server: String,
    pub request_id: String,
    pub behavior: ChannelPermissionBehavior,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RegisteredChannel {
    permission_relay: bool,
}

#[derive(Debug)]
struct ChannelRuntimeState {
    registered: BTreeMap<String, RegisteredChannel>,
    messages: VecDeque<ChannelInboundMessage>,
    permission_replies: VecDeque<ChannelPermissionReply>,
    dropped_messages: u64,
    dropped_permission_replies: u64,
}

/// Session 级别、有界桥接器，从 MCP 通知线程到前端。
#[derive(Debug)]
pub struct ChannelRuntime {
    capacity: usize,
    state: Mutex<ChannelRuntimeState>,
}

impl Default for ChannelRuntime {
    fn default() -> Self {
        Self::new(DEFAULT_CHANNEL_QUEUE_CAPACITY)
    }
}

impl ChannelRuntime {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            state: Mutex::new(ChannelRuntimeState {
                registered: BTreeMap::new(),
                messages: VecDeque::new(),
                permission_replies: VecDeque::new(),
                dropped_messages: 0,
                dropped_permission_replies: 0,
            }),
        }
    }

    pub fn register_server(&self, server: impl Into<String>, permission_relay: bool) {
        if let Ok(mut state) = self.state.lock() {
            state
                .registered
                .insert(server.into(), RegisteredChannel { permission_relay });
        }
    }

    pub fn unregister_server(&self, server: &str) {
        if let Ok(mut state) = self.state.lock() {
            state.registered.remove(server);
        }
    }

    /// 返回服务器是否仍有权推送 Channel 消息。
    pub fn is_registered(&self, server: &str) -> bool {
        self.state
            .lock()
            .map(|state| state.registered.contains_key(server))
            .unwrap_or(false)
    }

    /// 返回服务器是否仍有权进行结构化权限中继。
    pub fn is_permission_relay_registered(&self, server: &str) -> bool {
        self.state
            .lock()
            .ok()
            .and_then(|state| state.registered.get(server).copied())
            .is_some_and(|registration| registration.permission_relay)
    }

    /// 快照支持权限中继的注册信息，用于出站中继。
    pub fn registered_permission_servers(&self) -> Vec<String> {
        self.state
            .lock()
            .map(|state| {
                state
                    .registered
                    .iter()
                    .filter_map(|(server, registration)| {
                        registration.permission_relay.then(|| server.clone())
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn retain_registered_servers(&self, servers: &[String]) {
        if let Ok(mut state) = self.state.lock() {
            state
                .registered
                .retain(|server, _| servers.iter().any(|allowed| allowed == server));
        }
    }

    pub fn handle_notification(
        &self,
        server: &str,
        method: &str,
        params: Option<Value>,
    ) -> Result<bool, String> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "channel runtime lock poisoned".to_string())?;
        let Some(registration) = state.registered.get(server).copied() else {
            return Ok(false);
        };
        match method {
            CHANNEL_MESSAGE_METHOD => {
                let params = params
                    .and_then(|value| value.as_object().cloned())
                    .ok_or_else(|| "channel message params must be an object".to_string())?;
                let content = params
                    .get("content")
                    .and_then(Value::as_str)
                    .filter(|value| !value.trim().is_empty())
                    .ok_or_else(|| {
                        "channel message content must be a non-empty string".to_string()
                    })?
                    .to_string();
                let meta = parse_channel_meta(params.get("meta"))?;
                if state.messages.len() >= self.capacity {
                    state.messages.pop_front();
                    state.dropped_messages = state.dropped_messages.saturating_add(1);
                }
                state.messages.push_back(ChannelInboundMessage {
                    server: server.to_string(),
                    content,
                    meta,
                });
                Ok(true)
            }
            CHANNEL_PERMISSION_METHOD if registration.permission_relay => {
                let params = params
                    .and_then(|value| value.as_object().cloned())
                    .ok_or_else(|| "channel permission params must be an object".to_string())?;
                let request_id = params
                    .get("request_id")
                    .and_then(Value::as_str)
                    .filter(|value| !value.trim().is_empty())
                    .ok_or_else(|| {
                        "channel permission request_id must be a non-empty string".to_string()
                    })?
                    .to_string();
                let behavior = match params.get("behavior").and_then(Value::as_str) {
                    Some("allow") => ChannelPermissionBehavior::Allow,
                    Some("deny") => ChannelPermissionBehavior::Deny,
                    _ => {
                        return Err("channel permission behavior must be allow or deny".to_string());
                    }
                };
                if state.permission_replies.len() >= self.capacity {
                    state.permission_replies.pop_front();
                    state.dropped_permission_replies =
                        state.dropped_permission_replies.saturating_add(1);
                }
                state.permission_replies.push_back(ChannelPermissionReply {
                    server: server.to_string(),
                    request_id,
                    behavior,
                });
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    pub fn drain_messages(&self) -> Vec<ChannelInboundMessage> {
        self.state
            .lock()
            .map(|mut state| state.messages.drain(..).collect())
            .unwrap_or_default()
    }

    pub fn drain_permission_replies(&self) -> Vec<ChannelPermissionReply> {
        self.state
            .lock()
            .map(|mut state| state.permission_replies.drain(..).collect())
            .unwrap_or_default()
    }

    pub fn dropped_counts(&self) -> (u64, u64) {
        self.state
            .lock()
            .map(|state| (state.dropped_messages, state.dropped_permission_replies))
            .unwrap_or_default()
    }
}

fn parse_channel_meta(value: Option<&Value>) -> Result<HashMap<String, String>, String> {
    let Some(value) = value else {
        return Ok(HashMap::new());
    };
    let object = value
        .as_object()
        .ok_or_else(|| "channel message meta must be an object".to_string())?;
    object
        .iter()
        .map(|(key, value)| {
            value
                .as_str()
                .map(|value| (key.clone(), value.to_string()))
                .ok_or_else(|| format!("channel message meta.{key} must be a string"))
        })
        .collect()
}

/// 解析带标签的 channel CLI 条目，不静默接受歧义名称。
pub fn parse_channel_entries(
    raw: &[String],
    development: bool,
) -> Result<Vec<ChannelEntry>, String> {
    raw.iter()
        .map(|entry| {
            if let Some(rest) = entry.strip_prefix("plugin:") {
                let (name, marketplace) = rest.split_once('@').ok_or_else(|| {
                    format!("channel plugin entry must be plugin:name@marketplace: {entry}")
                })?;
                if name.trim().is_empty() || marketplace.trim().is_empty() {
                    return Err(format!(
                        "channel plugin entry must be plugin:name@marketplace: {entry}"
                    ));
                }
                Ok(ChannelEntry {
                    kind: ChannelEntryKind::Plugin,
                    name: name.to_string(),
                    marketplace: Some(marketplace.to_string()),
                    dev: development,
                })
            } else if let Some(name) = entry.strip_prefix("server:") {
                if name.trim().is_empty() {
                    return Err(format!("channel server entry must be server:name: {entry}"));
                }
                Ok(ChannelEntry {
                    kind: ChannelEntryKind::Server,
                    name: name.to_string(),
                    marketplace: None,
                    dev: development,
                })
            } else {
                Err(format!(
                    "channel entry must be tagged plugin:name@marketplace or server:name: {entry}"
                ))
            }
        })
        .collect()
}

/// channel server 摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelClientSummary {
    /// 连接类型。
    pub connection_type: String,
    /// server 名称。
    pub name: String,
    /// experimental capabilities。
    pub experimental_capabilities: HashMap<String, Value>,
}

/// 解析 plugin identifier。
///
/// 支持 `name@marketplace` 和 runtime `plugin:name:server` 的 marketplace 外部传入匹配。
pub fn parse_plugin_identifier(source: &str) -> (String, Option<String>) {
    match source.split_once('@') {
        Some((name, marketplace)) => (name.to_string(), Some(marketplace.to_string())),
        None => (source.to_string(), None),
    }
}

/// 纯 allowlist 检查。
pub fn is_channel_allowlisted(
    plugin_source: Option<&str>,
    allowlist: &[ChannelAllowlistEntry],
) -> bool {
    let Some(plugin_source) = plugin_source else {
        return false;
    };
    let (name, marketplace) = parse_plugin_identifier(plugin_source);
    let Some(marketplace) = marketplace else {
        return false;
    };
    allowlist
        .iter()
        .any(|entry| entry.plugin == name && entry.marketplace == marketplace)
}

/// 获取 effective allowlist。
pub fn effective_channel_allowlist<'a>(
    subscription: SubscriptionType,
    org_list: Option<&'a [ChannelAllowlistEntry]>,
    ledger: &'a [ChannelAllowlistEntry],
) -> (&'a [ChannelAllowlistEntry], &'static str) {
    if subscription.is_managed()
        && let Some(org_list) = org_list
    {
        return (org_list, "org");
    }
    (ledger, "ledger")
}

/// 根据 server 名称匹配 session channel entry。
pub fn find_channel_entry<'a>(
    server_name: &str,
    channels: &'a [ChannelEntry],
) -> Option<&'a ChannelEntry> {
    let parts = server_name.split(':').collect::<Vec<_>>();
    channels.iter().find(|entry| match entry.kind {
        ChannelEntryKind::Server => server_name == entry.name,
        ChannelEntryKind::Plugin => {
            parts.first().copied() == Some("plugin")
                && parts
                    .get(1)
                    .map(|source| parse_plugin_identifier(source).0 == entry.name)
                    .unwrap_or(false)
        }
    })
}

/// Gate MCP server 的 channel 通知路径。
pub fn gate_channel_server(
    server_name: &str,
    experimental_capabilities: &HashMap<String, Value>,
    plugin_source: Option<&str>,
    context: &ChannelGateContext,
) -> ChannelGateResult {
    if !capability_truthy(experimental_capabilities.get("poem/channel")) {
        return skip(
            ChannelGateSkipKind::Capability,
            "server did not declare poem/channel capability",
        );
    }
    if !context.channels_enabled {
        return skip(
            ChannelGateSkipKind::Disabled,
            "channels feature is not currently available",
        );
    }
    if !context.has_oauth_token {
        return skip(
            ChannelGateSkipKind::Auth,
            "channels requires poem.ai authentication (run /login)",
        );
    }
    if context.subscription.is_managed() && context.policy_channels_enabled != Some(true) {
        return skip(
            ChannelGateSkipKind::Policy,
            "channels not enabled by org policy (set channelsEnabled: true in managed settings)",
        );
    }

    let Some(entry) = find_channel_entry(server_name, &context.session_channels) else {
        return skip(
            ChannelGateSkipKind::Session,
            format!("server {server_name} not in --channels list for this session"),
        );
    };

    match entry.kind {
        ChannelEntryKind::Plugin => {
            let actual_marketplace =
                plugin_source.and_then(|source| parse_plugin_identifier(source).1);
            if actual_marketplace.as_deref() != entry.marketplace.as_deref() {
                return skip(
                    ChannelGateSkipKind::Marketplace,
                    format!(
                        "you asked for plugin:{}@{} but the installed {} plugin is from {}",
                        entry.name,
                        entry.marketplace.as_deref().unwrap_or(""),
                        entry.name,
                        actual_marketplace.as_deref().unwrap_or("an unknown source")
                    ),
                );
            }
            if !entry.dev {
                let (allowlist, source) = effective_channel_allowlist(
                    context.subscription,
                    context.org_allowlist.as_deref(),
                    &context.ledger_allowlist,
                );
                let marketplace = entry.marketplace.as_deref().unwrap_or("");
                if !allowlist
                    .iter()
                    .any(|item| item.plugin == entry.name && item.marketplace == marketplace)
                {
                    let reason = if source == "org" {
                        format!(
                            "plugin {}@{} is not on your org's approved channels list (set allowedChannelPlugins in managed settings)",
                            entry.name, marketplace
                        )
                    } else {
                        format!(
                            "plugin {}@{} is not on the approved channels allowlist (use --dangerously-load-development-channels for local dev)",
                            entry.name, marketplace
                        )
                    };
                    return skip(ChannelGateSkipKind::Allowlist, reason);
                }
            }
        }
        ChannelEntryKind::Server => {
            if !entry.dev {
                return skip(
                    ChannelGateSkipKind::Allowlist,
                    format!(
                        "server {} is not on the approved channels allowlist (use --dangerously-load-development-channels for local dev)",
                        entry.name
                    ),
                );
            }
        }
    }

    ChannelGateResult::Register
}

/// 检查可用于权限中继的 connected channel clients。
pub fn filter_permission_relay_clients<F>(
    clients: &[ChannelClientSummary],
    mut is_in_allowlist: F,
) -> Vec<ChannelClientSummary>
where
    F: FnMut(&str) -> bool,
{
    clients
        .iter()
        .filter(|client| {
            client.connection_type == "connected"
                && is_in_allowlist(&client.name)
                && client
                    .experimental_capabilities
                    .contains_key("poem/channel")
                && client
                    .experimental_capabilities
                    .contains_key("poem/channel/permission")
        })
        .cloned()
        .collect()
}

/// 解析 channel permission reply。
///
/// 格式：`^\s*(y|yes|n|no)\s+([a-km-z]{5})\s*$`，大小写不敏感。
pub fn parse_permission_reply(input: &str) -> Option<(ChannelPermissionBehavior, String)> {
    let parts = input.split_whitespace().collect::<Vec<_>>();
    if parts.len() != 2 {
        return None;
    }
    let behavior = match parts[0].to_ascii_lowercase().as_str() {
        "y" | "yes" => ChannelPermissionBehavior::Allow,
        "n" | "no" => ChannelPermissionBehavior::Deny,
        _ => return None,
    };
    let id = parts[1].to_ascii_lowercase();
    if id.len() == 5 && id.chars().all(|ch| ch.is_ascii_lowercase() && ch != 'l') {
        Some((behavior, id))
    } else {
        None
    }
}

/// 从 toolUseID 生成 channel permission 短 ID。
pub fn short_request_id(tool_use_id: &str) -> String {
    let mut candidate = hash_to_id(tool_use_id);
    for salt in 0..10 {
        if !ID_AVOID_SUBSTRINGS
            .iter()
            .any(|bad| candidate.contains(bad))
        {
            return candidate;
        }
        candidate = hash_to_id(&format!("{tool_use_id}:{salt}"));
    }
    candidate
}

/// 截断 tool input preview。
pub fn truncate_for_preview(value: &Value) -> String {
    let Ok(serialized) = serde_json::to_string(value) else {
        return "(unserializable)".to_string();
    };
    if serialized.chars().count() > 200 {
        let prefix = serialized.chars().take(200).collect::<String>();
        format!("{prefix}…")
    } else {
        serialized
    }
}

/// 包装 channel message。
pub fn wrap_channel_message(
    server_name: &str,
    content: &str,
    meta: Option<&HashMap<String, String>>,
) -> String {
    let mut attrs = format!(" source=\"{}\"", escape_xml_attr(server_name));
    if let Some(meta) = meta {
        let mut entries = meta.iter().collect::<Vec<_>>();
        entries.sort_by(|left, right| left.0.cmp(right.0));
        for (key, value) in entries {
            if safe_meta_key(key) {
                attrs.push_str(&format!(" {key}=\"{}\"", escape_xml_attr(value)));
            }
        }
    }
    format!("<channel{attrs}>\n{content}\n</channel>")
}

fn skip(kind: ChannelGateSkipKind, reason: impl Into<String>) -> ChannelGateResult {
    ChannelGateResult::Skip {
        kind,
        reason: reason.into(),
    }
}

fn capability_truthy(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(false)) | None => false,
        Some(_) => true,
    }
}

fn hash_to_id(input: &str) -> String {
    let mut hash = 0x811c9dc5u32;
    for byte in input.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x01000193);
    }
    let mut output = String::with_capacity(5);
    for _ in 0..5 {
        output.push(ID_ALPHABET[(hash % 25) as usize] as char);
        hash /= 25;
    }
    output
}

fn safe_meta_key(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn escape_xml_attr(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

const ID_ALPHABET: &[u8; 25] = b"abcdefghijkmnopqrstuvwxyz";

const ID_AVOID_SUBSTRINGS: &[&str] = &[
    "fuck", "shit", "cunt", "cock", "dick", "twat", "piss", "crap", "bitch", "whore", "ass", "tit",
    "cum", "fag", "dyke", "nig", "kike", "rape", "nazi", "damn", "poo", "pee", "wank", "anus",
];

#[allow(dead_code)]
fn normalized_plugin_runtime_name(server_name: &str) -> String {
    let parts = server_name.split(':').collect::<Vec<_>>();
    if parts.first().copied() == Some("plugin") {
        parts
            .get(1)
            .map(|name| normalize_name_for_mcp(name))
            .unwrap_or_default()
    } else {
        normalize_name_for_mcp(server_name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_permission_reply_spec() {
        assert_eq!(
            parse_permission_reply(" yes tbxkq "),
            Some((ChannelPermissionBehavior::Allow, "tbxkq".to_string()))
        );
        assert_eq!(
            parse_permission_reply("NO ABCDE"),
            Some((ChannelPermissionBehavior::Deny, "abcde".to_string()))
        );
        assert!(parse_permission_reply("yes lbcde").is_none());
        assert!(parse_permission_reply("yes").is_none());
    }

    #[test]
    fn short_request_id_is_stable_and_letter_only() {
        let id = short_request_id("toolu_abc123");
        assert_eq!(id, short_request_id("toolu_abc123"));
        assert_eq!(id.len(), 5);
        assert!(id.chars().all(|ch| ch.is_ascii_lowercase() && ch != 'l'));
    }

    #[test]
    fn truncates_preview_at_200_chars() {
        let value = json!({"text":"x".repeat(300)});
        let preview = truncate_for_preview(&value);
        assert_eq!(preview.chars().count(), 201);
        assert!(preview.ends_with('…'));
    }

    #[test]
    fn wraps_channel_message_with_safe_meta_only() {
        let meta = HashMap::from([
            ("thread_id".to_string(), "a&b".to_string()),
            ("bad-key".to_string(), "ignored".to_string()),
        ]);
        let wrapped = wrap_channel_message("slack", "hello", Some(&meta));
        assert_eq!(
            wrapped,
            r#"<channel source="slack" thread_id="a&amp;b">
hello
</channel>"#
        );
    }

    #[test]
    fn allowlist_checks_plugin_source() {
        let allowlist = vec![ChannelAllowlistEntry {
            marketplace: "poemai".to_string(),
            plugin: "slack".to_string(),
        }];
        assert!(is_channel_allowlisted(Some("slack@poemai"), &allowlist));
        assert!(!is_channel_allowlisted(Some("slack@evil"), &allowlist));
        assert!(!is_channel_allowlisted(Some("slack"), &allowlist));
    }

    #[test]
    fn gate_registers_allowed_plugin_channel() {
        let context = ChannelGateContext {
            channels_enabled: true,
            has_oauth_token: true,
            subscription: SubscriptionType::Individual,
            policy_channels_enabled: None,
            org_allowlist: None,
            session_channels: vec![ChannelEntry {
                kind: ChannelEntryKind::Plugin,
                name: "slack".to_string(),
                marketplace: Some("poemai".to_string()),
                dev: false,
            }],
            ledger_allowlist: vec![ChannelAllowlistEntry {
                marketplace: "poemai".to_string(),
                plugin: "slack".to_string(),
            }],
        };
        let caps = HashMap::from([("poem/channel".to_string(), json!({}))]);
        assert_eq!(
            gate_channel_server("plugin:slack:server", &caps, Some("slack@poemai"), &context),
            ChannelGateResult::Register
        );
    }

    #[test]
    fn gate_rejects_missing_capability_and_unlisted_server() {
        let context = ChannelGateContext {
            channels_enabled: true,
            has_oauth_token: true,
            subscription: SubscriptionType::Individual,
            policy_channels_enabled: None,
            org_allowlist: None,
            session_channels: Vec::new(),
            ledger_allowlist: Vec::new(),
        };
        assert!(matches!(
            gate_channel_server("slack", &HashMap::new(), None, &context),
            ChannelGateResult::Skip {
                kind: ChannelGateSkipKind::Capability,
                ..
            }
        ));
        let caps = HashMap::from([("poem/channel".to_string(), json!({}))]);
        assert!(matches!(
            gate_channel_server("slack", &caps, None, &context),
            ChannelGateResult::Skip {
                kind: ChannelGateSkipKind::Session,
                ..
            }
        ));
    }

    #[test]
    fn filter_permission_relay_requires_both_capabilities() {
        let clients = vec![
            ChannelClientSummary {
                connection_type: "connected".to_string(),
                name: "slack".to_string(),
                experimental_capabilities: HashMap::from([
                    ("poem/channel".to_string(), json!({})),
                    ("poem/channel/permission".to_string(), json!({})),
                ]),
            },
            ChannelClientSummary {
                connection_type: "connected".to_string(),
                name: "sms".to_string(),
                experimental_capabilities: HashMap::from([("poem/channel".to_string(), json!({}))]),
            },
        ];
        let filtered = filter_permission_relay_clients(&clients, |name| name == "slack");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "slack");
    }

    #[test]
    fn tagged_cli_entries_are_strict_and_preserve_development_scope() {
        let entries = parse_channel_entries(
            &[
                "plugin:slack@poemai".to_string(),
                "server:local-channel".to_string(),
            ],
            true,
        )
        .unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().all(|entry| entry.dev));
        assert!(parse_channel_entries(&["slack".to_string()], false).is_err());
        assert!(parse_channel_entries(&["plugin:slack".to_string()], false).is_err());
        assert!(find_channel_entry("plugin:slack@poemai:messages", &entries).is_some());
    }

    #[test]
    fn channel_runtime_only_queues_registered_valid_notifications() {
        let runtime = ChannelRuntime::new(1);
        assert!(
            !runtime
                .handle_notification(
                    "slack",
                    CHANNEL_MESSAGE_METHOD,
                    Some(json!({"content":"ignored"})),
                )
                .unwrap()
        );
        runtime.register_server("slack", true);
        runtime
            .handle_notification(
                "slack",
                CHANNEL_MESSAGE_METHOD,
                Some(json!({"content":"first"})),
            )
            .unwrap();
        runtime
            .handle_notification(
                "slack",
                CHANNEL_MESSAGE_METHOD,
                Some(json!({"content":"second","meta":{"thread_id":"42"}})),
            )
            .unwrap();
        runtime
            .handle_notification(
                "slack",
                CHANNEL_PERMISSION_METHOD,
                Some(json!({"request_id":"abcde","behavior":"allow"})),
            )
            .unwrap();

        let messages = runtime.drain_messages();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].content, "second");
        assert_eq!(
            messages[0].meta.get("thread_id").map(String::as_str),
            Some("42")
        );
        assert_eq!(runtime.dropped_counts(), (1, 0));
        assert_eq!(
            runtime.drain_permission_replies(),
            vec![ChannelPermissionReply {
                server: "slack".to_string(),
                request_id: "abcde".to_string(),
                behavior: ChannelPermissionBehavior::Allow,
            }]
        );
        assert!(
            runtime
                .handle_notification(
                    "slack",
                    CHANNEL_MESSAGE_METHOD,
                    Some(json!({"content":"bad","meta":{"thread_id":42}})),
                )
                .is_err()
        );
    }
}
