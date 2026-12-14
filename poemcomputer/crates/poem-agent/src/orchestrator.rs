//! Agent编排器模块。
//!
//! 提供多Agent协作的编排功能，支持fork子代理、团队列表、消息传递和批量运行。
//!
//! 文件名称：orchestrator.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::AgentError;
use crate::agent::*;
use crate::memory::{AgentMemory, AgentMemorySnapshot};
use poem_i18n::{t, t_with_params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Agent 编排器。
///
/// 编排器支持 fork subagent、team 列表、消息传递和 swarm 批量运行边界。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AgentOrchestrator {
    /// 运行表。
    runs: BTreeMap<AgentId, AgentRun>,
    /// 生命周期事件。
    events: Vec<AgentLifecycleEvent>,
    /// 通信协议。
    protocol: CommunicationProtocol,
    /// 全局消息计数。
    message_count: u64,
    /// Channel storage without mailbox delivery or automatic subscriptions.
    channel_archive_posts: Vec<AgentChannelArchivePost>,
    /// Channel existence and reader history outlive active subscriptions/posts.
    channel_registry: BTreeMap<String, AgentChannelMetadata>,
    main_reports: Vec<AgentMainReport>,
}

/// A child-authored report for its owning main conversation, never user consent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentMainReport {
    pub message_id: String,
    pub sender: AgentId,
    pub content: String,
}

/// Durable channel identity. Historical readers are not active subscribers.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AgentChannelMetadata {
    pub member_ids: BTreeSet<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// None means unknown for legacy channels, not a fabricated migration time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at_ms: Option<u64>,
    /// With a known creation time, None identifies the main conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by: Option<AgentId>,
    /// Missing per-Agent settings preserve legacy all-post notifications.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub notification_subscriptions: BTreeMap<AgentId, AgentChannelSubscriptions>,
}

/// Notification choices, separate from channel membership and read permission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentChannelSubscriptions {
    pub channel_posts: bool,
    pub thread_roots: BTreeSet<String>,
}

fn valid_post_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Stable production receipt identity, shared by publishing and legacy recovery.
pub fn channel_recipient_message_id(post_id: &str, recipient: &AgentId) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"poem.agent-channel-recipient.v1\0");
    hash.update(post_id.as_bytes());
    hash.update(b"\0");
    hash.update(recipient.as_str().as_bytes());
    format!(
        "agent-channel:{post_id}:{}:{:x}",
        recipient.as_str(),
        hash.finalize()
    )
}

pub(crate) fn channel_parent(topic: &str, content: &str) -> Option<Option<String>> {
    let (header, _) = content.split_once('\n')?;
    let author = header
        .strip_prefix(&format!("[Agent channel #{topic} from "))?
        .strip_suffix(']')?;
    match author.split_once(" reply_to=") {
        Some((author, id)) if !author.is_empty() && valid_post_id(id) => Some(Some(id.to_string())),
        Some(_) => None,
        None if !author.is_empty() => Some(None),
        None => None,
    }
}

fn channel_thread_root<'a>(
    topic: &str,
    post_id: &str,
    archives: &[AgentChannelArchivePost],
    runs: impl Iterator<Item = &'a AgentRun>,
) -> Result<String, AgentError> {
    let mut parents = BTreeMap::<String, Option<String>>::new();
    let mut include = |id: &str, content: &str| -> Result<(), AgentError> {
        if !valid_post_id(id) {
            return Ok(());
        }
        if let Some(parent) = channel_parent(topic, content) {
            if parents.get(id).is_some_and(|existing| existing != &parent) {
                return Err(AgentError::InvalidInput {
                    reason: "conflicting channel reply ancestry".into(),
                });
            }
            parents.insert(id.to_string(), parent);
        }
        Ok(())
    };
    for post in archives.iter().filter(|post| post.topic == topic) {
        include(&post.post_id, &post.content)?;
    }
    for run in runs {
        for record in &run.pending_message_history {
            if let Some(id) = record
                .message_id
                .strip_prefix("agent-channel:")
                .and_then(|value| value.split(':').next())
            {
                include(id, &record.content)?;
            }
        }
        for message in &run.outbox {
            if message.from != run.spec.id || message.to.as_str() != topic {
                continue;
            }
            if let MessageType::Custom(id) = &message.message_type {
                if let Some(id) = id
                    .strip_prefix("agent-channel:")
                    .and_then(|value| value.strip_suffix(":outbox"))
                {
                    include(id, &message.content)?;
                }
            }
        }
    }
    let mut current = post_id;
    let mut visited = BTreeSet::new();
    loop {
        if !visited.insert(current) {
            return Err(AgentError::InvalidInput {
                reason: "channel reply ancestry contains a cycle".into(),
            });
        }
        let parent = parents
            .get(current)
            .ok_or_else(|| AgentError::InvalidInput {
                reason: "post does not identify a thread in this channel".into(),
            })?;
        match parent.as_deref() {
            Some(parent) if parents.contains_key(parent) => current = parent,
            _ => return Ok(current.to_string()), // Same partial-root rule as the thread directory.
        }
    }
}

pub(crate) fn valid_registered_channel(topic: &str) -> bool {
    topic.starts_with("channel-")
        && topic.len() <= 64
        && topic.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
}

/// A channel post retained independently of individual Agent mailboxes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentChannelArchivePost {
    pub post_id: String,
    pub topic: String,
    pub sender: Option<AgentId>,
    pub content: String,
    /// Proven current/former readers, not notification recipients.
    pub member_ids: BTreeSet<AgentId>,
    pub created_at_ms: u64,
    /// Absent on old/silent posts. Never serialize the default: old journal
    /// checksums include a typed reserialization of these records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<AgentChannelPostDelivery>,
    /// First verified publication commit for a backfilled ordinary legacy post.
    /// Recovery validates this provenance against the original journal evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_source_sequence: Option<u64>,
}

/// Original queue acceptance, not the recipients' current acknowledgement state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentChannelPostDelivery {
    pub recipients: BTreeMap<AgentId, String>,
    pub retained_outgoing_copy: bool,
}

impl AgentChannelArchivePost {
    pub(crate) fn validate(&self) -> Result<(), AgentError> {
        let header_prefix = format!(
            "[Agent channel #{} from {}",
            self.topic,
            self.sender.as_ref().map_or("main", AgentId::as_str)
        );
        let valid_envelope = self.content.split_once('\n').is_some_and(|(header, body)| {
            let Some(suffix) = header.strip_prefix(&header_prefix) else {
                return false;
            };
            let valid_suffix = suffix == "]"
                || suffix
                    .strip_prefix(" reply_to=")
                    .and_then(|id| id.strip_suffix(']'))
                    .is_some_and(|id| {
                        id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
                    });
            valid_suffix && !body.trim().is_empty() && body.len() <= 32_768
        });
        if self.post_id.len() != 64
            || !self.post_id.bytes().all(|byte| byte.is_ascii_hexdigit())
            || !self.topic.starts_with("channel-")
            || self.topic.len() > 64
            || !self.topic.bytes().all(|byte| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(byte, b'.' | b'_' | b'-')
            })
            || self
                .sender
                .as_ref()
                .is_some_and(|sender| !self.member_ids.contains(sender))
            || !valid_envelope
            || self
                .legacy_source_sequence
                .is_some_and(|sequence| sequence == 0 || self.delivery.is_none())
            || self.delivery.as_ref().is_some_and(|delivery| {
                delivery.recipients.len() > 32
                    || (delivery.retained_outgoing_copy && self.sender.is_none())
                    || (self.legacy_source_sequence.is_none()
                        && delivery.retained_outgoing_copy != self.sender.is_some())
                    || (delivery.recipients.is_empty()
                        && self.sender.is_none()
                        && self.member_ids.is_empty())
                    || delivery.recipients.iter().any(|(recipient, message_id)| {
                        let prefix =
                            format!("agent-channel:{}:{}:", self.post_id, recipient.as_str());
                        !self.member_ids.contains(recipient)
                            || self.sender.as_ref() == Some(recipient)
                            || !message_id.strip_prefix(&prefix).is_some_and(|suffix| {
                                suffix.len() == 64
                                    && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
                            })
                    })
            })
        {
            return Err(AgentError::InvalidInput {
                reason: "invalid archived channel post".into(),
            });
        }
        Ok(())
    }
}

/// Agent 编排器快照。
///
/// 快照用于跨进程恢复团队运行状态、消息队列、生命周期事件和输出摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentOrchestratorSnapshot {
    /// 快照格式版本。
    pub version: u32,
    /// Agent 运行记录。
    pub runs: Vec<AgentRun>,
    /// 生命周期事件。
    pub events: Vec<AgentLifecycleEvent>,
    /// 通信协议。
    pub protocol: CommunicationProtocol,
    /// 全局消息计数。
    pub message_count: u64,
    // Empty must be omitted: old journal checksums are over reserialized snapshots.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channel_archive_posts: Vec<AgentChannelArchivePost>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub channel_registry: BTreeMap<String, AgentChannelMetadata>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub main_reports: Vec<AgentMainReport>,
}

/// Agent 团队状态快照。
///
/// 该快照把团队编排状态和共享记忆绑定在同一个恢复单元中，用于跨进程恢复时
/// 同步消息队列、生命周期事件、Agent 输出摘要和 Team memory。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentTeamSnapshot {
    /// 快照格式版本。
    pub version: u32,
    /// 编排器状态。
    pub orchestrator: AgentOrchestratorSnapshot,
    /// 团队共享记忆。
    pub memory: AgentMemorySnapshot,
}

impl AgentOrchestratorSnapshot {
    pub fn channel_thread_root(&self, topic: &str, post_id: &str) -> Result<String, AgentError> {
        channel_thread_root(
            topic,
            post_id,
            &self.channel_archive_posts,
            self.runs.iter(),
        )
    }

    pub fn channel_notification_enabled(
        &self,
        topic: &str,
        agent: &AgentId,
        thread_root: Option<&str>,
    ) -> bool {
        self.channel_registry
            .get(topic)
            .and_then(|metadata| metadata.notification_subscriptions.get(agent))
            .map_or(true, |settings| {
                thread_root.map_or(settings.channel_posts, |root| {
                    settings.thread_roots.contains(root)
                })
            })
    }
}

impl AgentOrchestrator {
    pub(crate) fn record_main_report(&mut self, report: AgentMainReport) -> Result<(), AgentError> {
        let run = self
            .runs
            .get(&report.sender)
            .ok_or_else(|| AgentError::NotFound {
                id: report.sender.as_str().into(),
            })?;
        if run.is_terminal() || run.control_parent.is_some() {
            return Err(AgentError::InvalidInput { reason: "only an active direct child may report to main; nested children must report to their parent".into() });
        }
        if let Some(existing) = self
            .main_reports
            .iter()
            .find(|existing| existing.message_id == report.message_id)
        {
            return if existing == &report {
                Ok(())
            } else {
                Err(AgentError::InvalidInput {
                    reason: "main report invocation has different input".into(),
                })
            };
        }
        if self.main_reports.len() >= 256
            || report.content.trim().is_empty()
            || report.content.len() > 32_768
        {
            return Err(AgentError::InvalidInput { reason:"main reports require nonempty text up to 32 KiB and at most 256 retained reports".into() });
        }
        self.main_reports.push(report);
        Ok(())
    }

    pub(crate) fn channel_thread_root(
        &self,
        topic: &str,
        post_id: &str,
    ) -> Result<String, AgentError> {
        channel_thread_root(
            topic,
            post_id,
            &self.channel_archive_posts,
            self.runs.values(),
        )
    }

    pub(crate) fn channel_notification_enabled(
        &self,
        topic: &str,
        agent: &AgentId,
        thread_root: Option<&str>,
    ) -> bool {
        self.channel_registry
            .get(topic)
            .and_then(|metadata| metadata.notification_subscriptions.get(agent))
            .map_or(true, |settings| {
                thread_root.map_or(settings.channel_posts, |root| {
                    settings.thread_roots.contains(root)
                })
            })
    }

    pub(crate) fn set_channel_subscriptions(
        &mut self,
        topic: &str,
        agent: AgentId,
        settings: Option<AgentChannelSubscriptions>,
    ) -> Result<(), AgentError> {
        if let Some(settings) = &settings {
            if settings.thread_roots.len() > 128
                || settings
                    .thread_roots
                    .iter()
                    .any(|root| !valid_post_id(root))
            {
                return Err(AgentError::InvalidInput {
                    reason: "channel subscriptions accept at most 128 thread roots".into(),
                });
            }
            for root in &settings.thread_roots {
                if self.channel_thread_root(topic, root)? != *root {
                    return Err(AgentError::InvalidInput {
                        reason: "thread_roots must identify discussion roots, not replies".into(),
                    });
                }
            }
        }
        self.record_channel_members(topic, std::iter::once(agent.clone()).collect())?;
        let subscriptions = &mut self
            .channel_registry
            .get_mut(topic)
            .expect("registered channel")
            .notification_subscriptions;
        if let Some(settings) = settings {
            subscriptions.insert(agent, settings);
        } else {
            subscriptions.remove(&agent);
        }
        Ok(())
    }
    pub(crate) fn set_channel_description(
        &mut self,
        topic: &str,
        description: String,
    ) -> Result<(), AgentError> {
        if description.len() > 512 {
            return Err(AgentError::InvalidInput {
                reason: "channel description exceeds 512 UTF-8 bytes".into(),
            });
        }
        self.record_channel_members(topic, BTreeSet::new())?;
        self.channel_registry
            .get_mut(topic)
            .expect("registered channel")
            .description = Some(description);
        Ok(())
    }

    pub(crate) fn initialize_channel_creation(
        &mut self,
        topic: &str,
        creator: Option<AgentId>,
    ) -> Result<(), AgentError> {
        let metadata =
            self.channel_registry
                .get_mut(topic)
                .ok_or_else(|| AgentError::InvalidInput {
                    reason: "channel must be registered before recording creation".into(),
                })?;
        if metadata.created_at_ms.is_none() {
            metadata.created_at_ms = Some(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| AgentError::InvalidInput {
                        reason: "channel clock is before UNIX epoch".into(),
                    })?
                    .as_millis() as u64,
            );
            metadata.created_by = creator;
        }
        Ok(())
    }

    pub(crate) fn channel_is_registered(&self, topic: &str) -> bool {
        self.channel_registry.contains_key(topic)
    }

    pub(crate) fn record_channel_members(
        &mut self,
        topic: &str,
        members: BTreeSet<AgentId>,
    ) -> Result<(), AgentError> {
        if !valid_registered_channel(topic)
            || members.iter().any(|id| id.as_str().trim().is_empty())
        {
            return Err(AgentError::InvalidInput {
                reason: "invalid durable channel metadata".into(),
            });
        }
        self.channel_registry
            .entry(topic.to_string())
            .or_default()
            .member_ids
            .extend(members);
        Ok(())
    }

    pub(crate) fn channel_archive_posts(&self) -> &[AgentChannelArchivePost] {
        &self.channel_archive_posts
    }

    pub(crate) fn retain_channel_archive_post(
        &mut self,
        post: AgentChannelArchivePost,
    ) -> Result<(), AgentError> {
        post.validate()?;
        if post.member_ids.is_empty() && !self.channel_is_registered(&post.topic) {
            return Err(AgentError::InvalidInput {
                reason: "empty-reader archive requires a registered channel".into(),
            });
        }
        self.channel_archive_posts.push(post);
        Ok(())
    }

    /// Membership evidence from existing subscriptions and validated post copies.
    /// This never enrolls readers or treats archive readers as queued recipients.
    pub(crate) fn channel_member_ids(&self, topic: &str) -> BTreeSet<AgentId> {
        let prefix = format!("[Agent channel #{topic} from ");
        let has_topic = |message_id: &str, content: &str| {
            let Some(digest) = message_id
                .strip_prefix("agent-channel:")
                .and_then(|rest| rest.split(':').next())
            else {
                return false;
            };
            digest.len() == 64
                && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
                && content
                    .split_once('\n')
                    .is_some_and(|(header, _)| header.starts_with(&prefix) && header.ends_with(']'))
        };
        let mut members = self.runs.values().filter(|run| {
            run.spec.subscriptions.iter().any(|sub|sub==topic)
                || run.pending_message_history.iter().any(|record|has_topic(&record.message_id,&record.content))
                || run.outbox.iter().any(|message|matches!(&message.message_type,MessageType::Custom(id)
                    if message.from==run.spec.id && message.to.as_str()==topic && id.ends_with(":outbox") && has_topic(id,&message.content)))
        }).map(|run|run.spec.id.clone()).collect::<BTreeSet<_>>();
        for post in self
            .channel_archive_posts
            .iter()
            .filter(|post| post.topic == topic)
        {
            members.extend(post.member_ids.iter().cloned());
        }
        if let Some(metadata) = self.channel_registry.get(topic) {
            members.extend(metadata.member_ids.iter().cloned());
        }
        members
    }

    /// 创建编排器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置通信协议。
    pub fn with_protocol(mut self, protocol: CommunicationProtocol) -> Self {
        self.protocol = protocol;
        self
    }

    /// 获取指定 Agent 运行记录的可变引用。
    pub fn get_run_mut(&mut self, id: &AgentId) -> Option<&mut AgentRun> {
        self.runs.get_mut(id)
    }

    /// fork 一个 Agent。
    ///
    /// `spec` 是 Agent 定义；`allow` 表达权限是否允许。
    pub fn fork(&mut self, spec: AgentSpec, allow: bool) -> Result<(), AgentError> {
        if !allow {
            return Err(AgentError::PermissionDenied);
        }
        if spec.role.trim().is_empty() || spec.prompt.trim().is_empty() {
            return Err(AgentError::InvalidInput {
                reason: t_with_params("agent.roleAndPromptCannotBeEmpty", &[]),
            });
        }
        let id = spec.id.clone();
        let is_backgrounded = spec.background;
        self.events
            .push(AgentLifecycleEvent::Created { id: id.clone() });
        self.runs.insert(
            id,
            AgentRun {
                spec,
                status: AgentStatus::Idle,
                output: String::new(),
                inbox: Vec::new(),
                outbox: Vec::new(),
                pending_messages: Vec::new(),
                pending_message_history: Vec::new(),
                is_backgrounded,
                started_at_ms: None,
                finished_at_ms: None,
                error: None,
                completed_subtasks: 0,
                total_subtasks: 0,
                control_parent: None,
                control_depth: 0,
                control_tokens_used: 0,
                control_cost_microusd: 0,
                control_budget_reservations: BTreeMap::new(),
                control_message_ids: BTreeSet::new(),
            },
        );
        Ok(())
    }

    /// 获取指定 Agent 运行记录。
    pub fn get_run(&self, id: &AgentId) -> Option<&AgentRun> {
        self.runs.get(id)
    }

    /// 标记指定 Agent 已启动。
    ///
    /// `id` 是 Agent ID；`cancelled` 和 `timeout` 控制启动边界的取消超时。
    /// 本方法不执行真实模型运行，也不会合成输出或自动完成。TS
    /// `runAsyncAgentLifecycle` 只有在消息流产出可 `finalizeAgentTool` 的结果后才会
    /// `completeAgentTask`；Rust 侧完成必须由调用方根据真实 runtime 结果显式调用
    /// `mark_finished` 或 `mark_failed`。
    pub fn run(
        &mut self,
        id: &AgentId,
        cancelled: bool,
        timeout: Duration,
    ) -> Result<(), AgentError> {
        if cancelled {
            return Err(AgentError::Cancelled);
        }
        let started_at = Instant::now();
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;

        let run = self.runs.get_mut(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;

        run.status = AgentStatus::Running;
        run.started_at_ms = Some(now_ms);
        self.events
            .push(AgentLifecycleEvent::Started { id: id.clone() });

        if started_at.elapsed() > timeout {
            run.status = AgentStatus::Failed;
            run.error = Some(t_with_params("agent.timeout", &[]));
            run.finished_at_ms = Some(now_ms);
            self.events.push(AgentLifecycleEvent::Failed {
                id: id.clone(),
                error: t_with_params("agent.timeout", &[]),
            });
            return Err(AgentError::TimedOut);
        }

        Ok(())
    }

    /// 发送消息给 Agent。
    pub fn send_message(
        &mut self,
        from: &AgentId,
        to: &AgentId,
        content: impl Into<String>,
        message_type: MessageType,
    ) -> Result<(), AgentError> {
        if !self.runs.contains_key(from) {
            return Err(AgentError::NotFound {
                id: from.as_str().to_string(),
            });
        }
        if !self.runs.contains_key(to) {
            return Err(AgentError::NotFound {
                id: to.as_str().to_string(),
            });
        }

        self.message_count += 1;
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;

        let message = AgentMessage {
            from: from.clone(),
            to: to.clone(),
            content: content.into(),
            message_type,
            timestamp_ms: now_ms,
        };

        // 记录发送者的 outbox
        if let Some(sender) = self.runs.get_mut(from) {
            sender.outbox.push(message.clone());
        }

        // 根据协议处理消息
        match &self.protocol {
            CommunicationProtocol::Direct => {
                if let Some(receiver) = self.runs.get_mut(to) {
                    receiver.inbox.push(message);
                }
            }
            CommunicationProtocol::Broadcast => {
                for (id, run) in self.runs.iter_mut() {
                    if id != from {
                        run.inbox.push(message.clone());
                    }
                }
            }
            CommunicationProtocol::RequestResponse => {
                if let Some(receiver) = self.runs.get_mut(to) {
                    receiver.inbox.push(message);
                }
            }
            CommunicationProtocol::PubSub { topic } => {
                for (id, run) in self.runs.iter_mut() {
                    if id != from && run.spec.subscriptions.iter().any(|sub| sub == topic) {
                        // 通过 topic 标记消息来源，便于接收方过滤
                        let mut topic_message = message.clone();
                        topic_message.content = format!("[topic:{}] {}", topic, message.content);
                        run.inbox.push(topic_message);
                    }
                }
            }
        }

        self.events.push(AgentLifecycleEvent::MessageSent {
            id: from.clone(),
            to: to.clone(),
        });
        Ok(())
    }

    /// 读取 Agent 的收件箱。
    pub fn read_inbox(&mut self, id: &AgentId) -> Result<Vec<AgentMessage>, AgentError> {
        let run = self.runs.get_mut(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        Ok(std::mem::take(&mut run.inbox))
    }

    /// 为后台 Agent 排队一条 resume 用户消息。
    ///
    /// 对齐 TS `queuePendingMessage`：消息只进入运行状态，不追加到可视 transcript；
    /// 后续由 `drain_pending_messages` 在安全的 tool-round 边界一次性取走。
    pub fn queue_pending_message(
        &mut self,
        id: &AgentId,
        content: impl Into<String>,
    ) -> Result<(), AgentError> {
        let message_id = format!("legacy-pending-{}-{}", now_ms(), self.message_count);
        self.queue_pending_message_with_id(id, message_id, content)
    }

    /// 使用调用方提供的消息 ID 为后台 Agent 排队恢复消息。
    ///
    /// 显式 ID 便于重试、租约和确认流程在快照恢复后保持幂等。
    pub fn queue_pending_message_with_id(
        &mut self,
        id: &AgentId,
        message_id: impl Into<String>,
        content: impl Into<String>,
    ) -> Result<(), AgentError> {
        let message_id = message_id.into();
        let content = content.into();
        if content.trim().is_empty() {
            return Err(AgentError::InvalidInput {
                reason: t_with_params("agent.pendingMessageCannotBeEmpty", &[]),
            });
        }
        let run = self.runs.get_mut(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        run.pending_messages.push(content.clone());
        run.pending_message_history.push(PendingAgentMessageRecord {
            message_id,
            content,
            queued_at_ms: now_ms(),
            drained_at_ms: None,
            delivery_attempts: 0,
            leased_at_ms: None,
            acked_at_ms: None,
        });
        Ok(())
    }

    /// 租约下一条尚未确认的恢复消息，并递增投递尝试次数。
    ///
    /// 返回 `None` 表示当前没有待投递消息；调用方应在处理成功后确认。
    pub fn lease_next_pending_message(
        &mut self,
        id: &AgentId,
    ) -> Result<Option<PendingAgentMessageDelivery>, AgentError> {
        let run = self.runs.get_mut(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        let now = now_ms();
        let Some(record) = run
            .pending_message_history
            .iter_mut()
            .find(|record| record.acked_at_ms.is_none())
        else {
            return Ok(None);
        };
        record.delivery_attempts = record.delivery_attempts.saturating_add(1);
        record.leased_at_ms = Some(now);
        Ok(Some(PendingAgentMessageDelivery {
            message_id: record.message_id.clone(),
            content: record.content.clone(),
            attempt: record.delivery_attempts,
        }))
    }

    /// Lease a bounded batch for a running query without redelivering messages
    /// already injected into that query. Leases remain pending until success.
    pub fn lease_pending_messages_for_query(
        &mut self,
        id: &AgentId,
        delivered: &std::collections::BTreeSet<String>,
    ) -> Result<Vec<PendingAgentMessageDelivery>, AgentError> {
        let run = self.runs.get_mut(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if run.status != AgentStatus::Running {
            return Ok(Vec::new());
        }
        let now = now_ms();
        Ok(run
            .pending_message_history
            .iter_mut()
            .filter(|record| {
                record.acked_at_ms.is_none() && !delivered.contains(&record.message_id)
            })
            .take(32)
            .map(|record| {
                record.delivery_attempts = record.delivery_attempts.saturating_add(1);
                record.leased_at_ms = Some(now);
                PendingAgentMessageDelivery {
                    message_id: record.message_id.clone(),
                    content: record.content.clone(),
                    attempt: record.delivery_attempts,
                }
            })
            .collect())
    }

    /// Read the delivery receipt for one pending message without exposing its body.
    pub fn pending_message_status(
        &self,
        id: &AgentId,
        message_id: &str,
    ) -> Result<Option<PendingAgentMessageStatus>, AgentError> {
        let run = self.runs.get(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        Ok(run
            .pending_message_history
            .iter()
            .find(|record| record.message_id == message_id)
            .map(|record| PendingAgentMessageStatus {
                message_id: record.message_id.clone(),
                queued_at_ms: record.queued_at_ms,
                delivery_attempts: record.delivery_attempts,
                leased_at_ms: record.leased_at_ms,
                acked_at_ms: record.acked_at_ms,
            }))
    }

    /// 确认指定恢复消息；重复确认保持幂等，并从待处理队列移除消息。
    pub fn ack_pending_message(
        &mut self,
        id: &AgentId,
        message_id: &str,
    ) -> Result<(), AgentError> {
        let run = self.runs.get_mut(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        let record = run
            .pending_message_history
            .iter_mut()
            .find(|record| record.message_id == message_id)
            .ok_or_else(|| AgentError::NotFound {
                id: format!("{}:{message_id}", id.as_str()),
            })?;
        if record.acked_at_ms.is_some() {
            return Ok(());
        }
        if record.leased_at_ms.is_none() {
            return Err(AgentError::InvalidInput {
                reason: format!(
                    "pending message {}:{} cannot be acknowledged before delivery",
                    id.as_str(),
                    message_id
                ),
            });
        }
        let now = now_ms();
        record.acked_at_ms = Some(now);
        record.drained_at_ms = Some(now);
        if let Some(index) = run
            .pending_messages
            .iter()
            .position(|content| content == &record.content)
        {
            run.pending_messages.remove(index);
        }
        Ok(())
    }

    /// 返回并确认当前尚未确认的全部恢复消息。
    ///
    /// 这是批量 drain 入口；消息不会进入可视 transcript，且会记录投递完成时间。
    pub fn drain_pending_messages(&mut self, id: &AgentId) -> Result<Vec<String>, AgentError> {
        let run = self.runs.get_mut(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        let messages = std::mem::take(&mut run.pending_messages);
        let drained_at_ms = now_ms();
        for record in run
            .pending_message_history
            .iter_mut()
            .filter(|record| record.acked_at_ms.is_none())
        {
            record.drained_at_ms = Some(drained_at_ms);
            record.acked_at_ms = Some(drained_at_ms);
        }
        Ok(messages)
    }

    /// 将前台运行的 Agent 转入后台。
    ///
    /// 对齐 TS `backgroundAgentTask`：只有存在且尚未后台化的 local agent 会被更新；
    /// 已后台化的 agent 返回 `Ok(false)`，调用方可据此避免重复通知/信号。
    pub fn background_agent(&mut self, id: &AgentId) -> Result<bool, AgentError> {
        let run = self.runs.get_mut(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if run.is_backgrounded {
            return Ok(false);
        }
        run.is_backgrounded = true;
        self.events
            .push(AgentLifecycleEvent::Backgrounded { id: id.clone() });
        Ok(true)
    }

    /// 返回 Agent 是否已后台化。
    pub fn is_backgrounded(&self, id: &AgentId) -> Result<bool, AgentError> {
        let run = self.runs.get(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        Ok(run.is_backgrounded)
    }

    /// 获取 pending resume 消息数量。
    pub fn pending_message_count(&self, id: &AgentId) -> Result<usize, AgentError> {
        let run = self.runs.get(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        Ok(run.pending_messages.len())
    }

    /// 获取 Agent 的未读消息数。
    pub fn unread_count(&self, id: &AgentId) -> Result<usize, AgentError> {
        let run = self.runs.get(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        Ok(run.inbox.len())
    }

    /// 订阅指定 topic。
    pub fn subscribe(&mut self, id: &AgentId, topic: impl Into<String>) -> Result<(), AgentError> {
        let topic = topic.into();
        if topic.trim().is_empty() {
            return Err(AgentError::InvalidInput {
                reason: t("agent.subscribeTopicCannotBeEmpty").to_string(),
            });
        }
        let run = self.runs.get_mut(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if !run.spec.subscriptions.iter().any(|sub| sub == &topic) {
            run.spec.subscriptions.push(topic);
        }
        Ok(())
    }

    /// 取消订阅指定 topic，返回是否移除了订阅。
    pub fn unsubscribe(&mut self, id: &AgentId, topic: &str) -> Result<bool, AgentError> {
        let run = self.runs.get_mut(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        let before = run.spec.subscriptions.len();
        run.spec.subscriptions.retain(|sub| sub != topic);
        Ok(before != run.spec.subscriptions.len())
    }

    /// 广播消息给所有 Agent。
    pub fn broadcast(
        &mut self,
        from: &AgentId,
        content: impl Into<String>,
        message_type: MessageType,
    ) -> Result<(), AgentError> {
        let content = content.into();
        let receivers: Vec<AgentId> = self.runs.keys().filter(|k| *k != from).cloned().collect();
        for to in receivers {
            self.send_message(from, &to, content.clone(), message_type.clone())?;
        }
        Ok(())
    }

    /// 取消指定 Agent。
    pub fn cancel(&mut self, id: &AgentId) -> Result<(), AgentError> {
        let run = self.runs.get_mut(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if run.is_terminal() {
            return Ok(());
        }
        run.status = AgentStatus::Cancelled;
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        run.finished_at_ms = Some(now_ms);
        self.events
            .push(AgentLifecycleEvent::Cancelled { id: id.clone() });
        Ok(())
    }

    /// 取消所有 Agent。
    pub fn cancel_all(&mut self) -> Result<(), AgentError> {
        let ids: Vec<AgentId> = self.runs.keys().cloned().collect();
        for id in ids {
            self.cancel(&id)?;
        }
        Ok(())
    }

    /// 更新 Agent 进度。
    pub fn update_progress(
        &mut self,
        id: &AgentId,
        completed: usize,
        total: usize,
    ) -> Result<(), AgentError> {
        let run = self.runs.get_mut(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        run.completed_subtasks = completed;
        run.total_subtasks = total;
        let percent = run.progress_percent();
        self.events.push(AgentLifecycleEvent::ProgressUpdated {
            id: id.clone(),
            percent,
        });
        Ok(())
    }

    /// 标记 Agent 失败。
    pub fn mark_failed(
        &mut self,
        id: &AgentId,
        error: impl Into<String>,
    ) -> Result<(), AgentError> {
        let run = self.runs.get_mut(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        let error_msg = error.into();
        run.status = AgentStatus::Failed;
        run.error = Some(error_msg.clone());
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        run.finished_at_ms = Some(now_ms);
        self.events.push(AgentLifecycleEvent::Failed {
            id: id.clone(),
            error: error_msg,
        });
        Ok(())
    }

    /// 标记 Agent 完成。
    pub fn mark_finished(&mut self, id: &AgentId) -> Result<(), AgentError> {
        let run = self.runs.get_mut(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        run.status = AgentStatus::Finished;
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        run.finished_at_ms = Some(now_ms);
        self.events
            .push(AgentLifecycleEvent::Finished { id: id.clone() });
        Ok(())
    }

    /// 将已完成的 Agent 重新打开为运行态；只接受 `Finished`，并清除结束时间。
    /// 启动预算（`started_at_ms`）保持不变，重开不会重置墙钟预算。
    pub fn reopen_finished(&mut self, id: &AgentId) -> Result<(), AgentError> {
        let run = self.runs.get_mut(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if run.status != AgentStatus::Finished {
            return Err(AgentError::InvalidInput {
                reason: format!("only completed agents can be reopened: {}", id.as_str()),
            });
        }
        run.status = AgentStatus::Running;
        run.finished_at_ms = None;
        self.events
            .push(AgentLifecycleEvent::Started { id: id.clone() });
        Ok(())
    }

    /// 返回 team 快照。
    ///
    /// 返回值按 Agent ID 排序。
    pub fn team(&self) -> Vec<AgentRun> {
        self.runs.values().cloned().collect()
    }

    /// 获取指定 Agent。
    pub fn get(&self, id: &AgentId) -> Option<&AgentRun> {
        self.runs.get(id)
    }

    /// 更新 Agent 的输出文本。
    ///
    /// 对齐 TS `localAgentTask` 在完成时写入 output 的行为。
    pub fn update_output(
        &mut self,
        id: &AgentId,
        output: impl Into<String>,
    ) -> Result<(), AgentError> {
        let run = self.runs.get_mut(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        run.output = output.into();
        Ok(())
    }

    /// 获取运行中的 Agent 列表。
    pub fn running(&self) -> Vec<&AgentRun> {
        self.runs.values().filter(|r| r.is_running()).collect()
    }

    /// 获取已完成的 Agent 列表。
    pub fn finished(&self) -> Vec<&AgentRun> {
        self.runs.values().filter(|r| r.is_terminal()).collect()
    }

    /// Agent 数量。
    pub fn count(&self) -> usize {
        self.runs.len()
    }

    /// 运行中的 Agent 数量。
    pub fn running_count(&self) -> usize {
        self.runs.values().filter(|r| r.is_running()).count()
    }

    /// 是否所有 Agent 都已完成。
    pub fn all_finished(&self) -> bool {
        self.runs.values().all(|r| r.is_terminal())
    }

    /// 获取生命周期事件。
    pub fn events(&self) -> &[AgentLifecycleEvent] {
        &self.events
    }

    /// 返回生命周期事件游标之后的一页事件。
    ///
    /// `cursor` 是已消费事件数，`limit` 限制单页大小，便于客户端增量同步。
    pub fn events_after(
        &self,
        cursor: u64,
        limit: usize,
    ) -> Result<AgentLifecycleEventPage, AgentError> {
        if limit == 0 || limit > 1_000 {
            return Err(AgentError::InvalidInput {
                reason: "Agent event page limit must be between 1 and 1000".to_string(),
            });
        }
        let total = self.events.len() as u64;
        if cursor > total {
            return Err(AgentError::InvalidInput {
                reason: format!("Agent event cursor {cursor} exceeds event count {total}"),
            });
        }
        let end = (cursor as usize)
            .saturating_add(limit)
            .min(self.events.len());
        Ok(AgentLifecycleEventPage {
            cursor,
            next_cursor: end as u64,
            total_events: total,
            events: self.events[cursor as usize..end].to_vec(),
        })
    }

    /// Authorize a caller and project events from this same immutable state.
    /// Only active callers may observe descendants; the main conversation sees
    /// all registered Agents, including terminal history. Returns the visible
    /// set with the page so hosts can redact out-of-scope message endpoints.
    pub fn events_after_for_caller(
        &self,
        cursor: u64,
        limit: usize,
        caller: Option<&AgentId>,
    ) -> Result<(AgentLifecycleEventPage, BTreeSet<AgentId>), AgentError> {
        let visible = if let Some(caller) = caller {
            if !self.runs.get(caller).is_some_and(|run| !run.is_terminal()) {
                return Err(AgentError::InvalidInput {
                    reason: "Agent event caller is missing or terminal".into(),
                });
            }
            let mut children = BTreeMap::<&AgentId, Vec<&AgentId>>::new();
            for run in self.runs.values() {
                if let Some(parent) = &run.control_parent {
                    children.entry(parent).or_default().push(&run.spec.id);
                }
            }
            let mut visited = BTreeSet::from([caller.clone()]);
            let mut visible = BTreeSet::new();
            let mut pending = vec![caller];
            while let Some(parent) = pending.pop() {
                if let Some(ids) = children.get(parent) {
                    for id in ids {
                        if visited.insert((*id).clone()) {
                            visible.insert((*id).clone());
                            pending.push(id);
                        }
                    }
                }
            }
            visible
        } else {
            self.runs.keys().cloned().collect()
        };
        Ok((
            self.events_after_for_agents(cursor, limit, &visible)?,
            visible,
        ))
    }

    /// Return a bounded lifecycle-event page for a caller-visible Agent set.
    ///
    /// The cursor and total count are measured over the filtered stream, so callers do not
    /// learn how many lifecycle events belong to other Agent branches. Only the requested
    /// page is cloned; large prompts and outputs in AgentRun records are never copied here.
    pub fn events_after_for_agents(
        &self,
        cursor: u64,
        limit: usize,
        visible_agents: &BTreeSet<AgentId>,
    ) -> Result<AgentLifecycleEventPage, AgentError> {
        if limit == 0 || limit > 1_000 {
            return Err(AgentError::InvalidInput {
                reason: "Agent event page limit must be between 1 and 1000".to_string(),
            });
        }
        let belongs_to_visible_agent = |event: &AgentLifecycleEvent| match event {
            AgentLifecycleEvent::Created { id }
            | AgentLifecycleEvent::Started { id }
            | AgentLifecycleEvent::ProgressUpdated { id, .. }
            | AgentLifecycleEvent::Finished { id }
            | AgentLifecycleEvent::Failed { id, .. }
            | AgentLifecycleEvent::Cancelled { id }
            | AgentLifecycleEvent::Backgrounded { id }
            | AgentLifecycleEvent::MessageReceived { id, .. }
            | AgentLifecycleEvent::MessageSent { id, .. } => visible_agents.contains(id),
        };
        let total_events = self
            .events
            .iter()
            .filter(|event| belongs_to_visible_agent(event))
            .count() as u64;
        if cursor > total_events {
            return Err(AgentError::InvalidInput {
                reason: format!(
                    "Agent event cursor {cursor} exceeds visible event count {total_events}"
                ),
            });
        }
        let events = self
            .events
            .iter()
            .filter(|event| belongs_to_visible_agent(event))
            .skip(cursor as usize)
            .take(limit)
            .cloned()
            .collect::<Vec<_>>();
        let next_cursor = cursor.saturating_add(events.len() as u64);
        Ok(AgentLifecycleEventPage {
            cursor,
            next_cursor,
            total_events,
            events,
        })
    }

    /// 返回每个 Agent 的收件箱、发件箱和恢复消息审计快照。
    pub fn mailbox_snapshots(&self) -> Vec<AgentMailboxSnapshot> {
        self.runs
            .values()
            .map(|run| AgentMailboxSnapshot {
                agent_id: run.spec.id.clone(),
                unread: run.inbox.clone(),
                sent: run.outbox.clone(),
                pending: run.pending_messages.clone(),
                pending_history: run.pending_message_history.clone(),
            })
            .collect()
    }

    /// 获取总消息数。
    pub fn message_count(&self) -> u64 {
        self.message_count
    }

    /// 创建可持久化编排器快照。
    ///
    /// 返回值按 Agent ID 排序，便于稳定 JSON 输出和恢复审计。
    pub fn snapshot(&self) -> AgentOrchestratorSnapshot {
        AgentOrchestratorSnapshot {
            version: 1,
            runs: self.team(),
            events: self.events.clone(),
            protocol: self.protocol.clone(),
            message_count: self.message_count,
            channel_archive_posts: self.channel_archive_posts.clone(),
            channel_registry: self.channel_registry.clone(),
            main_reports: self.main_reports.clone(),
        }
    }

    /// 创建包含 Team memory 的团队快照。
    pub fn team_snapshot(&self, memory: &AgentMemory) -> AgentTeamSnapshot {
        AgentTeamSnapshot {
            version: 1,
            orchestrator: self.snapshot(),
            memory: memory.snapshot(),
        }
    }

    /// 从快照恢复编排器。
    ///
    /// 恢复会校验版本、Agent ID 非空以及重复 ID；不会重新运行模型或后台任务。
    pub fn from_snapshot(snapshot: AgentOrchestratorSnapshot) -> Result<Self, AgentError> {
        if snapshot.version != 1 {
            return Err(AgentError::InvalidInput {
                reason: t_with_params(
                    "agent.unsupportedAgentSnapshotVersion",
                    &[("version", &snapshot.version.to_string())],
                ),
            });
        }
        let mut runs = BTreeMap::new();
        for run in snapshot.runs {
            if run.spec.id.as_str().trim().is_empty() {
                return Err(AgentError::InvalidInput {
                    reason: t_with_params("agent.snapshotContainsEmptyId", &[]),
                });
            }
            if runs.insert(run.spec.id.clone(), run).is_some() {
                return Err(AgentError::InvalidInput {
                    reason: t_with_params("agent.snapshotContainsDuplicateId", &[]),
                });
            }
        }
        for (topic, metadata) in &snapshot.channel_registry {
            if !valid_registered_channel(topic)
                || metadata
                    .member_ids
                    .iter()
                    .any(|id| id.as_str().trim().is_empty())
                || metadata
                    .description
                    .as_ref()
                    .is_some_and(|description| description.len() > 512)
                || metadata
                    .notification_subscriptions
                    .iter()
                    .any(|(id, settings)| {
                        !metadata.member_ids.contains(id)
                            || settings.thread_roots.len() > 128
                            || settings
                                .thread_roots
                                .iter()
                                .any(|root| !valid_post_id(root))
                    })
                || metadata.created_by.as_ref().is_some_and(|creator| {
                    metadata.created_at_ms.is_none() || !metadata.member_ids.contains(creator)
                })
            {
                return Err(AgentError::InvalidInput {
                    reason: "invalid durable channel metadata".into(),
                });
            }
        }
        let mut report_ids = BTreeSet::new();
        if snapshot.main_reports.len() > 256
            || snapshot.main_reports.iter().any(|report| {
                report.message_id.is_empty()
                    || report.content.trim().is_empty()
                    || report.content.len() > 32_768
                    || !report_ids.insert(report.message_id.clone())
                    || runs
                        .get(&report.sender)
                        .is_some_and(|run| run.control_parent.is_some())
            })
        {
            return Err(AgentError::InvalidInput {
                reason: "invalid durable main reports".into(),
            });
        }
        let mut post_ids = BTreeSet::new();
        for post in &snapshot.channel_archive_posts {
            post.validate()?;
            if post.member_ids.is_empty() && !snapshot.channel_registry.contains_key(&post.topic) {
                return Err(AgentError::InvalidInput {
                    reason: "empty-reader archive requires a registered channel".into(),
                });
            }
            if !post_ids.insert(post.post_id.clone()) {
                return Err(AgentError::InvalidInput {
                    reason: "duplicate archived channel post".into(),
                });
            }
        }
        Ok(Self {
            runs,
            events: snapshot.events,
            protocol: snapshot.protocol,
            message_count: snapshot.message_count,
            channel_archive_posts: snapshot.channel_archive_posts,
            channel_registry: snapshot.channel_registry,
            main_reports: snapshot.main_reports,
        })
    }

    /// 从团队快照恢复编排器和共享记忆。
    pub fn from_team_snapshot(
        snapshot: AgentTeamSnapshot,
    ) -> Result<(Self, AgentMemory), AgentError> {
        if snapshot.version != 1 {
            return Err(AgentError::InvalidInput {
                reason: t_with_params(
                    "agent.unsupportedAgentTeamSnapshotVersion",
                    &[("version", &snapshot.version.to_string())],
                ),
            });
        }
        let orchestrator = Self::from_snapshot(snapshot.orchestrator)?;
        let memory = AgentMemory::from_snapshot(snapshot.memory)?;
        Ok((orchestrator, memory))
    }

    /// 查找具有特定能力的 Agent。
    pub fn find_by_capability(&self, capability: &AgentCapability) -> Vec<&AgentRun> {
        self.runs
            .values()
            .filter(|r| r.spec.capabilities.contains(capability))
            .collect()
    }

    /// 获取空闲的 Agent 列表。
    pub fn idle(&self) -> Vec<&AgentRun> {
        self.runs
            .values()
            .filter(|r| r.status == AgentStatus::Idle)
            .collect()
    }

    /// 移除已完成的 Agent。
    pub fn cleanup_finished(&mut self) -> usize {
        let before = self.runs.len();
        self.runs.retain(|_, r| !r.is_terminal());
        before - self.runs.len()
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{AgentCapability, AgentId, AgentSpec, AgentStatus};
    use crate::memory::MemoryScope;
    use std::time::Duration;

    fn make_spec(id: &str, role: &str) -> AgentSpec {
        AgentSpec {
            id: AgentId::new(id).unwrap(),
            role: role.to_string(),
            prompt: "test".to_string(),
            background: false,
            capabilities: Vec::new(),
            subscriptions: Vec::new(),
            max_runtime_secs: None,
            max_message_rounds: None,
        }
    }

    /// 校验 Agent fork、run 和权限拒绝。
    #[test]
    fn agent_orchestration_lifecycle_works() {
        let mut orchestrator = AgentOrchestrator::new();
        let id = AgentId::new("agent-a").unwrap();
        orchestrator
            .fork(
                AgentSpec {
                    id: id.clone(),
                    role: "reviewer".to_string(),
                    prompt: "check".to_string(),
                    background: true,
                    capabilities: vec![AgentCapability::CodeReview],
                    subscriptions: Vec::new(),
                    max_runtime_secs: Some(60),
                    max_message_rounds: Some(10),
                },
                true,
            )
            .unwrap();
        orchestrator
            .run(&id, false, Duration::from_secs(1))
            .unwrap();
        orchestrator.mark_finished(&id).unwrap();
        assert_eq!(orchestrator.team()[0].status, AgentStatus::Finished);
        assert!(matches!(
            orchestrator.fork(make_spec("b", "x"), false),
            Err(AgentError::PermissionDenied)
        ));
    }

    #[test]
    fn agent_message_passing() {
        let mut orch = AgentOrchestrator::new();
        let a = AgentId::new("a").unwrap();
        let b = AgentId::new("b").unwrap();
        orch.fork(make_spec("a", "sender"), true).unwrap();
        orch.fork(make_spec("b", "receiver"), true).unwrap();

        orch.send_message(&a, &b, "hello", MessageType::TaskAssignment)
            .unwrap();
        assert_eq!(orch.unread_count(&b).unwrap(), 1);

        let msgs = orch.read_inbox(&b).unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].content, "hello");
    }

    #[test]
    fn agent_status_and_message_type_serialize_like_ts_and_read_legacy_rust_values() {
        assert_eq!(
            serde_json::to_string(&AgentStatus::Running).unwrap(),
            "\"running\""
        );
        assert_eq!(
            serde_json::to_string(&AgentStatus::Finished).unwrap(),
            "\"completed\""
        );
        assert_eq!(
            serde_json::from_str::<AgentStatus>("\"WaitingForMessage\"").unwrap(),
            AgentStatus::WaitingForMessage
        );
        assert_eq!(
            serde_json::from_str::<AgentStatus>("\"killed\"").unwrap(),
            AgentStatus::Cancelled
        );

        assert_eq!(
            serde_json::to_string(&MessageType::TaskAssignment).unwrap(),
            "\"task_assignment\""
        );
        assert_eq!(
            serde_json::from_str::<MessageType>("\"StatusUpdate\"").unwrap(),
            MessageType::StatusUpdate
        );
        assert_eq!(
            serde_json::from_str::<MessageType>("\"custom_notice\"").unwrap(),
            MessageType::Custom("custom_notice".to_string())
        );
    }

    #[test]
    fn agent_broadcast() {
        let mut orch = AgentOrchestrator::new();
        orch.fork(make_spec("a", "leader"), true).unwrap();
        orch.fork(make_spec("b", "worker1"), true).unwrap();
        orch.fork(make_spec("c", "worker2"), true).unwrap();

        let a = AgentId::new("a").unwrap();
        orch.broadcast(&a, "start work", MessageType::TaskAssignment)
            .unwrap();

        assert_eq!(orch.unread_count(&AgentId::new("b").unwrap()).unwrap(), 1);
        assert_eq!(orch.unread_count(&AgentId::new("c").unwrap()).unwrap(), 1);
    }

    #[test]
    fn agent_pubsub_only_delivers_to_subscribers() {
        let mut orch = AgentOrchestrator::new().with_protocol(CommunicationProtocol::PubSub {
            topic: "build".to_string(),
        });
        let a = AgentId::new("a").unwrap();
        let b = AgentId::new("b").unwrap();
        let c = AgentId::new("c").unwrap();
        orch.fork(make_spec("a", "leader"), true).unwrap();
        orch.fork(make_spec("b", "subscriber"), true).unwrap();
        orch.fork(make_spec("c", "bystander"), true).unwrap();

        orch.subscribe(&b, "build").unwrap();
        orch.send_message(&a, &c, "compile", MessageType::StatusUpdate)
            .unwrap();

        assert_eq!(orch.unread_count(&b).unwrap(), 1);
        assert_eq!(orch.unread_count(&c).unwrap(), 0);
        let msgs = orch.read_inbox(&b).unwrap();
        assert_eq!(msgs[0].to, c);
        assert_eq!(msgs[0].content, "[topic:build] compile");
    }

    #[test]
    fn agent_unsubscribe_stops_pubsub_delivery() {
        let mut orch = AgentOrchestrator::new().with_protocol(CommunicationProtocol::PubSub {
            topic: "review".to_string(),
        });
        let a = AgentId::new("a").unwrap();
        let b = AgentId::new("b").unwrap();
        orch.fork(make_spec("a", "leader"), true).unwrap();
        orch.fork(make_spec("b", "reviewer"), true).unwrap();
        orch.subscribe(&b, "review").unwrap();
        assert!(orch.unsubscribe(&b, "review").unwrap());

        orch.send_message(&a, &b, "please review", MessageType::HelpRequest)
            .unwrap();

        assert_eq!(orch.unread_count(&b).unwrap(), 0);
    }

    #[test]
    fn agent_cancel() {
        let mut orch = AgentOrchestrator::new();
        let id = AgentId::new("a").unwrap();
        orch.fork(make_spec("a", "worker"), true).unwrap();
        // 取消空闲代理（运行前）
        orch.cancel(&id).unwrap();
        assert_eq!(orch.get(&id).unwrap().status, AgentStatus::Cancelled);
    }

    #[test]
    fn agent_progress_tracking() {
        let mut orch = AgentOrchestrator::new();
        let id = AgentId::new("a").unwrap();
        orch.fork(make_spec("a", "worker"), true).unwrap();
        orch.update_progress(&id, 3, 10).unwrap();
        let run = orch.get(&id).unwrap();
        assert_eq!(run.progress_percent(), 30);
    }

    #[test]
    fn agent_backgrounding_matches_local_agent_task_runtime_state() {
        let mut orch = AgentOrchestrator::new();
        let foreground = AgentId::new("foreground").unwrap();
        let background = AgentId::new("background").unwrap();
        let mut background_spec = make_spec("background", "worker");
        background_spec.background = true;

        orch.fork(make_spec("foreground", "worker"), true).unwrap();
        orch.fork(background_spec, true).unwrap();

        assert!(!orch.is_backgrounded(&foreground).unwrap());
        assert!(orch.is_backgrounded(&background).unwrap());

        assert!(orch.background_agent(&foreground).unwrap());
        assert!(!orch.background_agent(&foreground).unwrap());
        assert!(orch.is_backgrounded(&foreground).unwrap());
        assert!(matches!(
            orch.events().last(),
            Some(AgentLifecycleEvent::Backgrounded { id }) if id == &foreground
        ));
    }

    #[test]
    fn agent_find_by_capability() {
        let mut orch = AgentOrchestrator::new();
        let mut spec = make_spec("a", "reviewer");
        spec.capabilities = vec![AgentCapability::CodeReview];
        orch.fork(spec, true).unwrap();
        orch.fork(make_spec("b", "writer"), true).unwrap();

        let reviewers = orch.find_by_capability(&AgentCapability::CodeReview);
        assert_eq!(reviewers.len(), 1);
    }

    #[test]
    fn agent_lifecycle_events() {
        let mut orch = AgentOrchestrator::new();
        let id = AgentId::new("a").unwrap();
        orch.fork(make_spec("a", "worker"), true).unwrap();
        orch.run(&id, false, Duration::from_secs(1)).unwrap();
        orch.mark_finished(&id).unwrap();
        assert!(orch.events().len() >= 3); // Created, Started, Finished
        let first_page = orch.events_after(0, 2).unwrap();
        assert_eq!(first_page.cursor, 0);
        assert_eq!(first_page.next_cursor, 2);
        assert_eq!(first_page.events.len(), 2);
        let second_page = orch.events_after(first_page.next_cursor, 2).unwrap();
        assert_eq!(second_page.next_cursor, second_page.total_events);
        assert!(orch.events_after(second_page.total_events + 1, 1).is_err());
    }

    #[test]
    fn scoped_agent_event_pages_hide_other_branches_and_keep_bounded_cursors() {
        let visible = AgentId::new("visible-agent").unwrap();
        let hidden = AgentId::new("hidden-agent").unwrap();
        let mut orch = AgentOrchestrator::new();
        orch.events = vec![
            AgentLifecycleEvent::Created {
                id: visible.clone(),
            },
            AgentLifecycleEvent::Created { id: hidden.clone() },
            AgentLifecycleEvent::MessageSent {
                id: visible.clone(),
                to: hidden,
            },
            AgentLifecycleEvent::Finished {
                id: visible.clone(),
            },
        ];
        let visible_agents = BTreeSet::from([visible.clone()]);

        let first = orch.events_after_for_agents(0, 1, &visible_agents).unwrap();
        assert_eq!(first.total_events, 3);
        assert_eq!(first.next_cursor, 1);
        assert_eq!(
            first.events,
            vec![AgentLifecycleEvent::Created {
                id: visible.clone()
            }]
        );

        let last = orch
            .events_after_for_agents(first.next_cursor, 10, &visible_agents)
            .unwrap();
        assert_eq!(last.cursor, 1);
        assert_eq!(last.next_cursor, 3);
        assert_eq!(last.total_events, 3);
        assert_eq!(last.events.len(), 2);
        assert!(last.events.iter().all(|event| match event {
            AgentLifecycleEvent::Created { id }
            | AgentLifecycleEvent::Started { id }
            | AgentLifecycleEvent::ProgressUpdated { id, .. }
            | AgentLifecycleEvent::Finished { id }
            | AgentLifecycleEvent::Failed { id, .. }
            | AgentLifecycleEvent::Cancelled { id }
            | AgentLifecycleEvent::Backgrounded { id }
            | AgentLifecycleEvent::MessageReceived { id, .. }
            | AgentLifecycleEvent::MessageSent { id, .. } => id == &visible,
        }));
        assert!(orch.events_after_for_agents(4, 1, &visible_agents).is_err());
    }

    #[test]
    fn agent_run_does_not_fabricate_runtime_success_or_output() {
        let mut orch = AgentOrchestrator::new();
        let id = AgentId::new("worker").unwrap();
        orch.fork(make_spec("worker", "reviewer"), true).unwrap();

        orch.run(&id, false, Duration::from_secs(1)).unwrap();

        let run = orch.get(&id).unwrap();
        assert_eq!(run.status, AgentStatus::Running);
        assert_eq!(run.output, "");
        assert!(run.finished_at_ms.is_none());
        assert!(!orch.all_finished());
        assert!(matches!(
            orch.events().last(),
            Some(AgentLifecycleEvent::Started { id: started }) if started == &id
        ));
    }

    #[test]
    fn agent_all_finished() {
        let mut orch = AgentOrchestrator::new();
        let a = AgentId::new("a").unwrap();
        let b = AgentId::new("b").unwrap();
        orch.fork(make_spec("a", "w1"), true).unwrap();
        orch.fork(make_spec("b", "w2"), true).unwrap();
        // 两者都空闲，但尚未完成
        assert!(!orch.all_finished());
        orch.mark_finished(&a).unwrap();
        assert!(!orch.all_finished());
        orch.mark_finished(&b).unwrap();
        assert!(orch.all_finished());
    }

    #[test]
    fn agent_cleanup() {
        let mut orch = AgentOrchestrator::new();
        orch.fork(make_spec("a", "w"), true).unwrap();
        orch.fork(make_spec("b", "w"), true).unwrap();
        let a = AgentId::new("a").unwrap();
        orch.mark_finished(&a).unwrap();
        let removed = orch.cleanup_finished();
        assert_eq!(removed, 1);
        assert_eq!(orch.count(), 1);
    }

    #[test]
    fn agent_snapshot_restores_team_messages_progress_and_events() {
        let mut orch = AgentOrchestrator::new();
        let lead = AgentId::new("lead").unwrap();
        let reviewer = AgentId::new("reviewer").unwrap();
        orch.fork(make_spec("lead", "lead"), true).unwrap();
        orch.fork(make_spec("reviewer", "reviewer"), true).unwrap();
        orch.send_message(
            &lead,
            &reviewer,
            "review migration",
            MessageType::TaskAssignment,
        )
        .unwrap();
        orch.update_progress(&reviewer, 2, 4).unwrap();
        orch.run(&lead, false, Duration::from_secs(1)).unwrap();
        orch.mark_finished(&lead).unwrap();

        let restored = AgentOrchestrator::from_snapshot(orch.snapshot()).unwrap();

        assert_eq!(restored.count(), 2);
        assert_eq!(restored.message_count(), 1);
        assert_eq!(restored.unread_count(&reviewer).unwrap(), 1);
        assert_eq!(restored.get(&reviewer).unwrap().progress_percent(), 50);
        assert_eq!(restored.get(&lead).unwrap().status, AgentStatus::Finished);
        assert_eq!(restored.get(&lead).unwrap().output, "");
        assert_eq!(restored.events().len(), orch.events().len());
    }

    #[test]
    fn agent_pending_messages_drain_once_and_survive_snapshot() {
        let mut orch = AgentOrchestrator::new();
        let lead = AgentId::new("lead").unwrap();
        let worker = AgentId::new("worker").unwrap();
        orch.fork(make_spec("lead", "lead"), true).unwrap();
        orch.fork(make_spec("worker", "worker"), true).unwrap();

        orch.send_message(&lead, &worker, "status?", MessageType::HelpRequest)
            .unwrap();
        orch.queue_pending_message(&worker, "continue with tests")
            .unwrap();
        orch.queue_pending_message(&worker, "then report").unwrap();

        let mut restored = AgentOrchestrator::from_snapshot(orch.snapshot()).unwrap();
        assert_eq!(restored.unread_count(&worker).unwrap(), 1);
        assert_eq!(restored.pending_message_count(&worker).unwrap(), 2);

        let drained = restored.drain_pending_messages(&worker).unwrap();
        assert_eq!(drained, vec!["continue with tests", "then report"]);
        assert_eq!(restored.pending_message_count(&worker).unwrap(), 0);
        assert!(restored.drain_pending_messages(&worker).unwrap().is_empty());
        assert_eq!(restored.unread_count(&worker).unwrap(), 1);
        let mailbox = restored
            .mailbox_snapshots()
            .into_iter()
            .find(|mailbox| mailbox.agent_id == worker)
            .unwrap();
        assert!(mailbox.pending.is_empty());
        assert_eq!(mailbox.pending_history.len(), 2);
        assert!(
            mailbox
                .pending_history
                .iter()
                .all(|record| record.drained_at_ms.is_some())
        );
    }

    #[test]
    fn agent_backgrounded_state_survives_snapshot_and_legacy_json_defaults_false() {
        let mut orch = AgentOrchestrator::new();
        let worker = AgentId::new("worker").unwrap();
        orch.fork(make_spec("worker", "worker"), true).unwrap();
        orch.background_agent(&worker).unwrap();

        let restored = AgentOrchestrator::from_snapshot(orch.snapshot()).unwrap();
        assert!(restored.is_backgrounded(&worker).unwrap());

        let json = r#"{
          "version": 1,
          "runs": [{
            "spec": {
              "id": "legacy-worker",
              "role": "worker",
              "prompt": "test",
              "background": false,
              "capabilities": [],
              "subscriptions": [],
              "maxRuntimeSecs": null,
              "maxMessageRounds": null
            },
            "status": "Running",
            "output": "",
            "inbox": [],
            "outbox": [],
            "pendingMessages": [],
            "startedAtMs": null,
            "finishedAtMs": null,
            "error": null,
            "completedSubtasks": 0,
            "totalSubtasks": 0
          }],
          "events": [],
          "protocol": "Direct",
          "message_count": 0
        }"#;
        let snapshot: AgentOrchestratorSnapshot = serde_json::from_str(json).unwrap();
        let legacy_worker = AgentId::new("legacy-worker").unwrap();
        let legacy = AgentOrchestrator::from_snapshot(snapshot).unwrap();

        assert!(!legacy.is_backgrounded(&legacy_worker).unwrap());
    }

    #[test]
    fn agent_snapshot_json_roundtrip_preserves_team_state() {
        let mut orch = AgentOrchestrator::new().with_protocol(CommunicationProtocol::PubSub {
            topic: "audit".to_string(),
        });
        let lead = AgentId::new("lead").unwrap();
        let tester = AgentId::new("tester").unwrap();
        orch.fork(make_spec("lead", "lead"), true).unwrap();
        orch.fork(make_spec("tester", "tester"), true).unwrap();
        orch.subscribe(&tester, "audit").unwrap();
        orch.send_message(&lead, &tester, "run smoke", MessageType::StatusUpdate)
            .unwrap();
        orch.mark_failed(&tester, "missing e2e").unwrap();

        let json = serde_json::to_string_pretty(&orch.snapshot()).unwrap();
        let snapshot: AgentOrchestratorSnapshot = serde_json::from_str(&json).unwrap();
        let restored = AgentOrchestrator::from_snapshot(snapshot).unwrap();

        assert_eq!(restored.message_count(), 1);
        assert_eq!(restored.unread_count(&tester).unwrap(), 1);
        assert_eq!(restored.get(&tester).unwrap().status, AgentStatus::Failed);
        assert_eq!(
            restored.get(&tester).unwrap().error.as_deref(),
            Some("missing e2e")
        );
        assert!(json.contains(r#""version": 1"#));
        assert!(json.contains(r#""PubSub""#));
        assert!(json.contains(r#""topic": "audit""#));
    }

    #[test]
    fn agent_snapshot_json_without_pending_messages_defaults_to_empty_queue() {
        let json = r#"{
          "version": 1,
          "runs": [{
            "spec": {
              "id": "worker",
              "role": "worker",
              "prompt": "test",
              "background": true,
              "capabilities": [],
              "subscriptions": [],
              "maxRuntimeSecs": null,
              "maxMessageRounds": null
            },
            "status": "Running",
            "output": "",
            "inbox": [],
            "outbox": [],
            "startedAtMs": null,
            "finishedAtMs": null,
            "error": null,
            "completedSubtasks": 0,
            "totalSubtasks": 0
          }],
          "events": [],
          "protocol": "Direct",
          "message_count": 0
        }"#;
        let snapshot: AgentOrchestratorSnapshot = serde_json::from_str(json).unwrap();
        let worker = AgentId::new("worker").unwrap();
        let orch = AgentOrchestrator::from_snapshot(snapshot).unwrap();

        assert_eq!(orch.pending_message_count(&worker).unwrap(), 0);
    }

    #[test]
    fn agent_team_snapshot_roundtrip_preserves_memory_and_team_state() {
        let mut orch = AgentOrchestrator::new().with_protocol(CommunicationProtocol::Direct);
        let lead = AgentId::new("lead").unwrap();
        let worker = AgentId::new("worker").unwrap();
        orch.fork(make_spec("lead", "lead"), true).unwrap();
        orch.fork(make_spec("worker", "worker"), true).unwrap();
        orch.send_message(
            &lead,
            &worker,
            "implement task memory sync",
            MessageType::TaskAssignment,
        )
        .unwrap();
        orch.update_progress(&worker, 3, 5).unwrap();
        orch.mark_failed(&worker, "waiting for e2e").unwrap();

        let mut memory = AgentMemory::new();
        memory.write(
            MemoryScope::Project,
            "migration.plan",
            "sync team memory",
            100,
        );
        memory.add_tag(MemoryScope::Project, "migration.plan", "team");
        assert_eq!(
            memory.read(MemoryScope::Project, "migration.plan", 200),
            Some("sync team memory")
        );

        let json = serde_json::to_string_pretty(&orch.team_snapshot(&memory)).unwrap();
        let snapshot: AgentTeamSnapshot = serde_json::from_str(&json).unwrap();
        let (restored_orch, restored_memory) =
            AgentOrchestrator::from_team_snapshot(snapshot).unwrap();

        assert_eq!(restored_orch.count(), 2);
        assert_eq!(restored_orch.message_count(), 1);
        assert_eq!(restored_orch.unread_count(&worker).unwrap(), 1);
        assert_eq!(restored_orch.get(&worker).unwrap().progress_percent(), 60);
        assert_eq!(
            restored_orch.get(&worker).unwrap().status,
            AgentStatus::Failed
        );
        assert_eq!(
            restored_memory.project["migration.plan"].value,
            "sync team memory"
        );
        assert_eq!(restored_memory.project["migration.plan"].access_count, 1);
        assert!(json.contains(r#""memory""#));
        assert!(json.contains("migration.plan"));
    }

    #[test]
    fn agent_snapshot_rejects_unsupported_version_and_duplicate_ids() {
        let mut orch = AgentOrchestrator::new();
        orch.fork(make_spec("a", "worker"), true).unwrap();

        let mut unsupported = orch.snapshot();
        unsupported.version = 99;
        assert!(matches!(
            AgentOrchestrator::from_snapshot(unsupported),
            Err(AgentError::InvalidInput { .. })
        ));

        let mut duplicate = orch.snapshot();
        duplicate.runs.push(duplicate.runs[0].clone());
        assert!(matches!(
            AgentOrchestrator::from_snapshot(duplicate),
            Err(AgentError::InvalidInput { .. })
        ));
    }
}
