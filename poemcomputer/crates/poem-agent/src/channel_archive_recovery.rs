//! Derive canonical legacy posts only from their verified publication commit.
//! Reads never rewrite the journal; the next ordinary commit persists this view.
use crate::{
    AgentChannelArchivePost, AgentChannelMetadata, AgentChannelPostDelivery, AgentError, AgentId,
    AgentOrchestratorSnapshot, MessageType, channel_recipient_message_id,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(crate) struct LegacyChannelArchiveRecovery {
    posts: BTreeMap<String, AgentChannelArchivePost>,
}

fn invalid(reason: &str) -> AgentError {
    AgentError::InvalidInput {
        reason: reason.into(),
    }
}

impl LegacyChannelArchiveRecovery {
    pub(crate) fn observe(
        &mut self,
        sequence: u64,
        event_id: &str,
        event_kind: &str,
        snapshot: &AgentOrchestratorSnapshot,
        history: &BTreeMap<String, AgentChannelMetadata>,
    ) -> Result<(), AgentError> {
        // Persisted backfills are evidence-bearing claims, never standalone trust.
        for post in &snapshot.channel_archive_posts {
            if let Some(source) = post.legacy_source_sequence {
                if source >= sequence || self.posts.get(&post.post_id) != Some(post) {
                    return Err(invalid(
                        "legacy channel archive provenance does not match its original publication",
                    ));
                }
            }
        }
        if event_kind != "agent_control_pending_batch" {
            return Ok(());
        }
        let Some(id) = event_id.strip_prefix("agent-channel-post-event:") else {
            return Ok(());
        };
        if id.len() != 64
            || !id.bytes().all(|b| b.is_ascii_hexdigit())
            || snapshot
                .channel_archive_posts
                .iter()
                .any(|p| p.post_id == id)
        {
            return Ok(());
        }
        if let Some(post) = reconstruct(sequence, id, snapshot, history)? {
            self.posts.insert(id.into(), post);
        }
        Ok(())
    }

    pub(crate) fn extend_snapshot(
        &self,
        snapshot: &mut AgentOrchestratorSnapshot,
    ) -> Result<(), AgentError> {
        let archived = snapshot
            .channel_archive_posts
            .iter()
            .map(|post| post.post_id.as_str())
            .collect::<BTreeSet<_>>();
        let candidates = self
            .posts
            .iter()
            .filter(|(id, _)| !archived.contains(id.as_str()))
            .map(|(id, post)| (id.as_str(), post))
            .collect::<BTreeMap<_, _>>();
        // Scan retained copies once, rather than once for every old post.
        let retained = retained_posts(snapshot, &candidates)?;
        for id in retained {
            // Older clients could intentionally remove all copies. Do not revive
            // those posts merely because a historical journal record contains them.
            snapshot.channel_archive_posts.push(self.posts[&id].clone());
        }
        Ok(())
    }
}

fn reconstruct(
    sequence: u64,
    id: &str,
    snapshot: &AgentOrchestratorSnapshot,
    history: &BTreeMap<String, AgentChannelMetadata>,
) -> Result<Option<AgentChannelArchivePost>, AgentError> {
    let prefix = format!("agent-channel:{id}:");
    let outbox_id = format!("{prefix}outbox");
    let mut content: Option<String> = None;
    let mut created = u64::MAX;
    let mut recipients = BTreeMap::new();
    let mut outgoing: Option<(AgentId, String)> = None;
    let mut include = |body: &str, timestamp: u64| -> Result<(), AgentError> {
        if content.as_deref().is_some_and(|old| old != body) {
            return Err(invalid("conflicting original legacy channel post copies"));
        }
        content = Some(body.into());
        created = created.min(timestamp);
        Ok(())
    };
    for run in &snapshot.runs {
        for record in &run.pending_message_history {
            if !record.message_id.starts_with(&prefix) {
                continue;
            }
            if record.message_id != channel_recipient_message_id(id, &run.spec.id)
                || recipients
                    .insert(run.spec.id.clone(), record.message_id.clone())
                    .is_some()
            {
                return Ok(None);
            }
            include(&record.content, record.queued_at_ms)?;
        }
        for message in &run.outbox {
            if !matches!(&message.message_type, MessageType::Custom(value) if value == &outbox_id) {
                continue;
            }
            if message.from != run.spec.id || outgoing.is_some() {
                return Ok(None);
            }
            outgoing = Some((message.from.clone(), message.to.as_str().into()));
            include(&message.content, message.timestamp_ms)?;
        }
    }
    let Some(content) = content else {
        return Ok(None);
    };
    let Some((header, _)) = content.split_once('\n') else {
        return Ok(None);
    };
    let Some((topic, author)) = header
        .strip_prefix("[Agent channel #")
        .and_then(|v| v.strip_suffix(']'))
        .and_then(|v| v.split_once(" from "))
    else {
        return Ok(None);
    };
    let author = author
        .split_once(" reply_to=")
        .map_or(author, |(author, _)| author);
    let sender = match outgoing.as_ref() {
        Some((sender, target)) if sender.as_str() == author && target == topic => {
            Some(sender.clone())
        }
        Some(_) => return Ok(None),
        None if author == "main" => {
            // An Agent can itself be called main. A header cannot disambiguate it.
            if snapshot
                .runs
                .iter()
                .any(|run| run.spec.id.as_str() == "main")
            {
                return Ok(None);
            }
            None
        }
        None => {
            let Some(run) = snapshot.runs.iter().find(|run| {
                run.spec.id.as_str() == author
                    && !run.is_terminal()
                    && run.spec.subscriptions.iter().any(|sub| sub == topic)
            }) else {
                return Ok(None);
            };
            Some(run.spec.id.clone())
        }
    };
    if sender.as_ref().is_some_and(|sender| {
        !snapshot.runs.iter().any(|run| {
            &run.spec.id == sender
                && !run.is_terminal()
                && run.spec.subscriptions.iter().any(|sub| sub == topic)
        })
    }) {
        return Ok(None);
    }
    if recipients.keys().any(|recipient| {
        sender.as_ref() == Some(recipient)
            || !snapshot.runs.iter().any(|run| {
                &run.spec.id == recipient
                    && !run.is_terminal()
                    && run.spec.subscriptions.iter().any(|sub| sub == topic)
            })
    }) {
        return Ok(None);
    }
    let mut members = history
        .get(topic)
        .map(|m| m.member_ids.clone())
        .unwrap_or_default();
    members.extend(recipients.keys().cloned());
    members.extend(sender.iter().cloned());
    let post = AgentChannelArchivePost {
        post_id: id.into(),
        topic: topic.into(),
        sender,
        content: content.clone(),
        member_ids: members,
        created_at_ms: created,
        delivery: Some(AgentChannelPostDelivery {
            recipients,
            retained_outgoing_copy: outgoing.is_some(),
        }),
        legacy_source_sequence: Some(sequence),
    };
    if post.validate().is_err() {
        return Ok(None);
    }
    Ok(Some(post))
}

fn retained_posts(
    snapshot: &AgentOrchestratorSnapshot,
    candidates: &BTreeMap<&str, &AgentChannelArchivePost>,
) -> Result<BTreeSet<String>, AgentError> {
    let mut retained = BTreeSet::new();
    for run in &snapshot.runs {
        for record in &run.pending_message_history {
            let Some(id) = record
                .message_id
                .strip_prefix("agent-channel:")
                .and_then(|rest| rest.split(':').next())
            else {
                continue;
            };
            let Some(post) = candidates.get(id) else {
                continue;
            };
            let delivery = post.delivery.as_ref().expect("reconstructed ordinary post");
            if delivery.recipients.get(&run.spec.id) != Some(&record.message_id)
                || record.content != post.content
            {
                return Err(invalid(
                    "retained legacy channel receipt conflicts with original acceptance",
                ));
            }
            retained.insert(id.to_string());
        }
        for message in &run.outbox {
            let MessageType::Custom(message_id) = &message.message_type else {
                continue;
            };
            let Some(id) = message_id
                .strip_prefix("agent-channel:")
                .and_then(|rest| rest.strip_suffix(":outbox"))
            else {
                continue;
            };
            let Some(post) = candidates.get(id) else {
                continue;
            };
            let delivery = post.delivery.as_ref().expect("reconstructed ordinary post");
            if !delivery.retained_outgoing_copy
                || post.sender.as_ref() != Some(&run.spec.id)
                || message.from != run.spec.id
                || message.to.as_str() != post.topic
                || message.content != post.content
            {
                return Err(invalid(
                    "retained legacy channel outbox conflicts with original acceptance",
                ));
            }
            retained.insert(id.to_string());
        }
    }
    Ok(retained)
}
